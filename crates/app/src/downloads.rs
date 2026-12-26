//! Downloads: the one place that talks to the engine in `llm-core`, and what follows a finished
//! download.
//!
//! Nothing here belongs to a component. A download goes on while another screen is open, while the
//! window is closed and while the screen is locked. The page only draws what is in the signals.
//!
//! The log only has numbers and phases of the downloads, never their names.

mod entry;
#[cfg(test)]
pub mod tests;
mod view;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::download::{
    Download, Downloads, Id, OpenError, Options, Order, Phase, Problem, State,
};
use llm_core::hugging_face::{HuggingFace, RepoId};
use llm_core::i18n::Texts;
use llm_core::paths::Paths;
use tokio::sync::watch::Receiver;
use tokio::task::spawn_blocking;
use tokio::time::{sleep, timeout_at};

use self::entry::NotAdded;
pub use self::view::{DownloadList, DownloadStatus, Get, OwnDownload};
use crate::models::{ListState, ModelsState};
use crate::server::ServerState;
use crate::state::{AppState, signal, value};

/// How the downloads work. Tests have less time.
#[derive(Debug, Clone, Copy)]
pub struct DownloadAccess {
    pub options: Options,
    /// How often the percentage in the menu bar changes at most, so an open menu stays calm. While
    /// nobody can see the window, the same goes for everything else.
    pub calm: Duration,
    /// Until the next try to change the model list while a model is loading
    pub retry: Duration,
}

impl Default for DownloadAccess {
    fn default() -> Self {
        Self {
            options: Options::default(),
            calm: Duration::from_secs(10),
            retry: Duration::from_secs(5),
        }
    }
}

/// A [`Phase`] without its details
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Waiting,
    Loading,
    Offline,
    Checking,
    Paused,
    /// Paused too, but not by the user
    Stopped,
    Failed,
    Done,
}

impl Kind {
    pub fn of(download: &Download) -> Self {
        match download.phase {
            Phase::Waiting => Self::Waiting,
            Phase::Loading => Self::Loading,
            Phase::NoConnection(_) => Self::Offline,
            Phase::Checking { .. } => Self::Checking,
            Phase::Paused(None) => Self::Paused,
            Phase::Paused(Some(_)) => Self::Stopped,
            Phase::Failed(_) => Self::Failed,
            Phase::Done => Self::Done,
        }
    }

    pub fn word(self, texts: &Texts) -> &'static str {
        match self {
            Self::Waiting => texts.download_waiting,
            Self::Loading => texts.download_loading,
            Self::Offline => texts.download_offline,
            Self::Checking => texts.download_checking,
            Self::Paused | Self::Stopped => texts.download_paused,
            Self::Failed => texts.download_failed,
            Self::Done => texts.download_done,
        }
    }

    /// It goes on by itself.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Waiting | Self::Loading | Self::Offline | Self::Checking
        )
    }

    /// The first one is shown outside the list. Lower numbers come first.
    fn rank(self) -> u8 {
        match self {
            Self::Loading | Self::Offline | Self::Checking => 0,
            Self::Failed | Self::Stopped => 1,
            Self::Done => 2,
            Self::Waiting => 3,
            Self::Paused => 4,
        }
    }
}

/// How much is loaded, or how much is checked. Rounded down, so 100 is really everything.
pub fn percent(download: &Download) -> u64 {
    let bytes = match download.phase {
        Phase::Checking { checked_bytes } => checked_bytes,
        _ => download.loaded_bytes,
    };
    let percent = u128::from(bytes) * 100 / u128::from(download.size_bytes.max(1));
    u64::try_from(percent).unwrap_or(100).min(100)
}

/// The one download that the menu bar shows
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    id: Id,
    name: String,
    kind: Kind,
    /// Only where it means something
    percent: Option<u64>,
}

impl Line {
    fn new(download: &Download) -> Self {
        let kind = Kind::of(download);
        let has_percent = !matches!(kind, Kind::Waiting | Kind::Checking | Kind::Done);
        Self {
            id: download.id,
            name: download.name.clone(),
            kind,
            percent: has_percent.then(|| percent(download)),
        }
    }

    /// `Lädt herunter: Qwen3.6-35B-A3B-UD-Q4_K_XL (45 %)`
    pub fn text(&self, texts: &Texts) -> String {
        let text = format!("{}: {}", self.kind.word(texts), self.name);
        match self.percent {
            Some(percent) => format!("{text} ({percent} %)"),
            None => text,
        }
    }
}

/// What the user has asked for
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    Version { repo: RepoId, name: String },
    Download(Id),
}

type Engine = Result<Arc<Downloads>, OpenError>;

#[derive(Clone, Copy)]
pub struct DownloadsState {
    app: AppState,
    server: ServerState,
    models: ModelsState,
    paths: CopyValue<Paths>,
    hugging_face: CopyValue<HuggingFace>,
    access: CopyValue<DownloadAccess>,
    engine: Signal<Engine>,
    /// In the order of the queue
    pub list: Signal<Vec<Download>>,
    /// Changes less often than the list, see [`DownloadAccess::calm`].
    pub in_menu: Signal<Option<Line>>,
    menu_changed: CopyValue<Instant>,
    /// Whether anybody can see the window
    is_seen: CopyValue<bool>,
    /// Between a click and the answer of the engine
    pub asking: Signal<Option<Wanted>>,
    /// Why the last click did not start anything
    pub refused: Signal<Option<(Wanted, Problem)>>,
    /// Downloads that were not finished at some moment since the start of the app
    unfinished: CopyValue<HashSet<Id>>,
    /// Downloads whose files the Models screen has been told about
    announced: CopyValue<HashSet<Id>>,

    /// What follows a finished download is going on.
    is_following: CopyValue<bool>,
    /// The model list is being written right now.
    is_writing: Signal<bool>,
    /// Nothing is left to do, but the engine may not have said so yet.
    settled: Signal<HashSet<Id>>,
    /// The user wants the entry, whatever happened before.
    wanted: CopyValue<HashSet<Id>>,
    /// Waits until a model has started or stopped.
    delayed: Signal<Option<Id>>,
    not_added: Signal<HashMap<Id, NotAdded>>,
}

impl DownloadsState {
    /// Opens the list of downloads, but loads nothing.
    pub fn new(
        app: AppState,
        server: ServerState,
        models: ModelsState,
        hugging_face: HuggingFace,
        access: DownloadAccess,
    ) -> Self {
        let paths = server.paths();
        let engine = open(&paths, &hugging_face, access);
        let state = Self {
            app,
            server,
            models,
            paths: value(paths),
            hugging_face: value(hugging_face),
            access: value(access),
            engine: signal(engine),
            list: signal(Vec::new()),
            in_menu: signal(None),
            menu_changed: value(Instant::now()),
            is_seen: value(true),
            asking: signal(None),
            refused: signal(None),
            unfinished: value(HashSet::new()),
            announced: value(HashSet::new()),
            is_following: value(false),
            is_writing: signal(false),
            settled: signal(HashSet::new()),
            wanted: value(HashSet::new()),
            delayed: signal(None),
            not_added: signal(HashMap::new()),
        };
        state.watch();
        state
    }

    /// Another copy of the app had the downloads, and the user has closed it.
    pub fn open_again(mut self) {
        if self.engine.peek().is_err() {
            let engine = open(
                &self.paths.peek(),
                &self.hugging_face.peek(),
                *self.access.peek(),
            );
            self.engine.set(engine);
            self.watch();
        }
    }

    /// Why nothing can be downloaded
    pub fn open_error(self) -> Option<OpenError> {
        self.engine.read().as_ref().err().cloned()
    }

    fn engine(self) -> Option<Arc<Downloads>> {
        self.engine.peek().as_ref().ok().cloned()
    }

    /// Notes how far everything is. Call it before the app ends, because nothing else does.
    pub fn end(self) {
        if let Some(engine) = self.engine() {
            engine.end();
            info!("downloads ended");
        }
    }

    pub fn use_followers(mut self, visible: ReadSignal<bool>) {
        use_effect(move || self.is_seen.set(visible()));
        use_effect(move || {
            let _ = self.list.read();
            // Until the list is open, nothing can be added to it.
            if !matches!(*self.models.list.read(), ListState::Reading) {
                self.follow();
            }
        });
    }

    fn watch(self) {
        let Some(mut news) = self.engine().map(|engine| engine.watch()) else {
            return;
        };
        spawn_forever(async move {
            loop {
                let state = news.borrow_and_update().clone();
                self.show(state);
                if news.changed().await.is_err() {
                    return;
                }
                self.stay_calm(&mut news).await;
            }
        });
    }

    /// While nobody can see the window, only the phases matter at once. Drawing the percentage would
    /// wake up the page for nothing.
    async fn stay_calm(self, news: &mut Receiver<State>) {
        let until = tokio::time::Instant::now() + self.access.peek().calm;
        while !*self.is_seen.peek() && has_same_kinds(&self.list.peek(), &news.borrow().downloads) {
            match timeout_at(until, news.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => return,
            }
        }
    }

    pub(crate) fn show(mut self, state: State) {
        let State { downloads } = state;
        let mut is_new_on_disk = false;
        {
            let before = self.list.peek();
            for download in &downloads {
                let (id, kind) = (download.id, Kind::of(download));
                let known = before.iter().find(|known| known.id == id);
                if known.map(Kind::of) != Some(kind) {
                    info!("download {}: {kind:?}, {} %", id.0, percent(download));
                    if let Phase::Paused(Some(problem)) | Phase::Failed(problem) = &download.phase {
                        warn!("download {}: {problem}", id.0);
                    }
                }
                if kind != Kind::Done {
                    self.unfinished.write().insert(id);
                }
                // From now on, there are files that the Models screen can show.
                if download.loaded_bytes > 0 && self.announced.write().insert(id) {
                    is_new_on_disk |= kind == Kind::Loading;
                }
            }
            // The files of a cancelled download are gone.
            is_new_on_disk |= before.iter().any(|known| {
                let is_gone = downloads.iter().all(|download| download.id != known.id);
                is_gone && Kind::of(known) != Kind::Done
            });
        }
        if *self.list.peek() != downloads {
            self.list.set(downloads);
        }
        self.show_in_menu();
        if is_new_on_disk {
            self.models.refresh();
        }
    }

    fn show_in_menu(mut self) {
        let line = self.current().as_ref().map(Line::new);
        let is_due = {
            let shown = self.in_menu.peek();
            let is_same =
                |(shown, line): (&Line, &Line)| (shown.id, shown.kind) == (line.id, line.kind);
            let only_percent = shown.as_ref().zip(line.as_ref()).is_some_and(is_same);
            let is_old = self.menu_changed.peek().elapsed() >= self.access.peek().calm;
            *shown != line && (is_old || !only_percent)
        };
        if is_due {
            if let Some(line) = &line {
                debug!("download {} in the menu: {:?}", line.id.0, line.percent);
            }
            self.menu_changed.set(Instant::now());
            self.in_menu.set(line);
        }
    }

    /// The most important download. A finished one counts until the app ends or the user hides it.
    pub fn current(self) -> Option<Download> {
        let list = self.list.read();
        let unfinished = self.unfinished.peek();
        let counts = |download: &&Download| {
            Kind::of(download) != Kind::Done || unfinished.contains(&download.id)
        };
        let first = list
            .iter()
            .filter(counts)
            .min_by_key(|download| Kind::of(download).rank());
        first.cloned()
    }

    /// What would be interrupted by the end of the app
    pub fn active_name(self) -> Option<String> {
        let list = self.list.read();
        let mut active: Vec<&Download> = list
            .iter()
            .filter(|download| Kind::of(download).is_active())
            .collect();
        active.sort_by_key(|download| Kind::of(download).rank());
        active.first().map(|download| download.name.clone())
    }

    /// Tells on any thread whether something is being loaded or checked at this moment. `None` if a
    /// second copy of the app has the downloads.
    pub fn activity(self) -> impl Fn() -> Option<bool> + Send + Sync + 'static {
        let news = self.engine().map(|engine| engine.watch());
        move || {
            let state = news.as_ref()?.borrow();
            let is_busy =
                |download: &Download| matches!(Kind::of(download), Kind::Loading | Kind::Checking);
            Some(state.downloads.iter().any(is_busy))
        }
    }

    /// Whether the end of the app would interrupt a change of the model list
    pub fn is_writing(self) -> bool {
        (self.is_writing)()
    }

    /// The download of this version, if it is not finished
    pub fn of_version(self, repo: &RepoId, name: &str) -> Option<Download> {
        let list = self.list.read();
        let mut downloads = list.iter();
        let is_it = |download: &&Download| {
            let same_repo = download
                .repo
                .to_string()
                .eq_ignore_ascii_case(&repo.to_string());
            same_repo && download.name == name && !self.is_over(download)
        };
        downloads.find(is_it).cloned()
    }

    /// Finished, and everything after it too
    fn is_over(self, download: &Download) -> bool {
        Kind::of(download) == Kind::Done && self.is_settled(download)
    }

    fn is_settled(self, download: &Download) -> bool {
        download.is_settled || self.settled.read().contains(&download.id)
    }

    /// The unfinished download whose files the scan has found as this model
    pub fn of_model(self, model_id: &str) -> Option<Download> {
        let list = self.list.read();
        let is_it = |download: &&Download| {
            download.model_id.eq_ignore_ascii_case(model_id) && Kind::of(download) != Kind::Done
        };
        list.iter().find(is_it).cloned()
    }

    /// All unfinished ones: the id of the model in lower case, and the phase
    pub fn unfinished(self) -> HashMap<String, Kind> {
        let list = self.list.read();
        let all = list.iter().map(|download| {
            let id = download.model_id.to_lowercase();
            (id, Kind::of(download))
        });
        all.filter(|(_, kind)| *kind != Kind::Done).collect()
    }

    /// Does nothing while the last click has no answer yet, so a double click starts it only once.
    pub fn start(self, order: Order) {
        let wanted = Wanted::Version {
            repo: order.repo.clone(),
            name: order.version.name.clone(),
        };
        self.ask(wanted, move |engine| engine.add(order).map(drop));
    }

    pub fn resume(self, id: Id) {
        self.ask(Wanted::Download(id), move |engine| engine.resume(id));
    }

    fn ask(
        mut self,
        wanted: Wanted,
        question: impl FnOnce(&Downloads) -> Result<(), Problem> + Send + 'static,
    ) {
        let Some(engine) = self.engine() else {
            return;
        };
        if self.asking.peek().is_some() {
            return;
        }
        self.asking.set(Some(wanted.clone()));
        self.refused.set(None);
        spawn_forever(async move {
            let answer = spawn_blocking(move || question(&engine)).await;
            let answer = answer.unwrap_or_else(|error| Err(Problem::System(error.to_string())));
            if let Err(problem) = answer {
                warn!("a download was refused: {problem}");
                self.refused.set(Some((wanted, problem)));
            }
            self.asking.set(None);
        });
    }

    pub fn pause(self, id: Id) {
        if let Some(engine) = self.engine() {
            engine.pause(id);
        }
    }

    /// Deletes what is loaded. A finished one only disappears from the list.
    pub fn cancel(mut self, id: Id) {
        if let Some(engine) = self.engine() {
            engine.cancel(id);
        }
        let is_about = |(wanted, _): &(Wanted, Problem)| *wanted == Wanted::Download(id);
        if self.refused.peek().as_ref().is_some_and(is_about) {
            self.refused.set(None);
        }
    }

    /// Takes care of one finished download after the other.
    fn follow(mut self) {
        if *self.is_following.peek() || self.next_to_follow().is_none() {
            return;
        }
        self.is_following.set(true);
        spawn_forever(async move {
            while let Some(download) = self.next_to_follow() {
                self.settle(download).await;
            }
            self.is_following.set(false);
        });
    }

    fn next_to_follow(self) -> Option<Download> {
        let list = self.list.peek();
        let is_next = |download: &&Download| {
            let id = download.id;
            let is_open = !download.is_settled
                && !self.settled.peek().contains(&id)
                && !self.not_added.peek().contains_key(&id);
            Kind::of(download) == Kind::Done && (is_open || self.wanted.peek().contains(&id))
        };
        list.iter().find(is_next).cloned()
    }

    async fn settle(mut self, download: Download) {
        let id = download.id;
        loop {
            self.is_writing.set(true);
            let result = entry::add(self.server, &download, self.app.language()).await;
            self.is_writing.set(false);
            if result.as_ref().is_err_and(NotAdded::is_busy) {
                if *self.delayed.peek() != Some(id) {
                    self.delayed.set(Some(id));
                }
                let retry = self.access.peek().retry;
                sleep(retry).await;
                continue;
            }
            if self.delayed.peek().is_some() {
                self.delayed.set(None);
            }
            self.wanted.write().remove(&id);
            match result {
                Ok(()) => {
                    info!("download {}: settled", id.0);
                    self.not_added.write().remove(&id);
                    self.settled.write().insert(id);
                    if let Some(engine) = self.engine() {
                        engine.settle(id);
                    }
                }
                Err(error) => {
                    // Whatever has changed the list has logged the reason.
                    let is_gone = error == NotAdded::FilesGone;
                    warn!("download {}: no entry, files gone: {is_gone}", id.0);
                    self.not_added.write().insert(id, error);
                }
            }
            return self.models.refresh();
        }
    }

    /// The user wants an entry that could not be added before, or that was removed.
    pub fn add_entry(mut self, id: Id) {
        self.not_added.write().remove(&id);
        self.wanted.write().insert(id);
        self.follow();
    }
}

fn open(paths: &Paths, hugging_face: &HuggingFace, access: DownloadAccess) -> Engine {
    let engine = Downloads::open(paths, hugging_face.clone(), access.options);
    engine.map(Arc::new).inspect_err(|error| {
        // The other errors name the home folder.
        match error {
            OpenError::Busy => warn!("downloads: {error}"),
            OpenError::Journal(_) => error!("the list of downloads cannot be read"),
            OpenError::System(_) => error!("downloads: macOS reports an error"),
        }
    })
}

fn has_same_kinds(shown: &[Download], new: &[Download]) -> bool {
    let kinds = |list: &[Download]| -> Vec<(Id, Kind)> {
        list.iter().map(|d| (d.id, Kind::of(d))).collect()
    };
    kinds(shown) == kinds(new)
}
