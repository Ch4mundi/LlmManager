//! Signals of the Models screen. They belong to the app, so the list, the filters and the
//! selection are still there after a visit to another screen.

use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use dioxus::prelude::*;
use llm_core::control::Control;
use llm_core::import_zsh::{ImportError, Notice};
use llm_core::lm_studio;
use llm_core::memory::{context_choices, default_context};
use llm_core::model::{Format, Model, Status};
use llm_core::overview::{Filter, Overview, Sort, StartList, rows};
use llm_core::paths::Paths;
use llm_core::registry::{Entry, RegistryError, Runner};
use llm_core::removal::Target;
use llm_core::zsh_sync::{self, Fingerprint, Look, SyncError};
use tokio::task::{JoinError, spawn_blocking};

use super::edit::{Editing, Leave};
use super::sync::SyncState;
use crate::server::{ServerState, focus_on};
use crate::state::{signal, value};

/// Why the app's own list cannot be used, as far as it matters to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListProblem {
    Damaged,
    Newer,
    NotRead,
    NotSaved,
    NotImported,
}

impl ListProblem {
    /// `exists` tells whether there is a `models.toml`: an invalid value is then in this file,
    /// else in the list of the terminal commands.
    fn new(error: &ImportError, exists: bool) -> Self {
        match error {
            ImportError::Registry(RegistryError::Damaged { .. }) => Self::Damaged,
            ImportError::Registry(RegistryError::Invalid(_)) if exists => Self::Damaged,
            ImportError::Registry(RegistryError::NewerVersion { .. }) => Self::Newer,
            ImportError::Registry(RegistryError::Read { .. }) => Self::NotRead,
            ImportError::Registry(RegistryError::Write { .. } | RegistryError::Convert(_)) => {
                Self::NotSaved
            }
            _ => Self::NotImported,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ListState {
    Reading,
    Open(StartList),
    Failed {
        problem: ListProblem,
        detail: String,
    },
}

impl ListState {
    /// All entries of the model list. Empty as long as it is not open.
    pub fn entries(&self) -> Vec<&Entry> {
        match self {
            Self::Open(list) => list.entries.iter().map(|c| &c.entry).collect(),
            Self::Reading | Self::Failed { .. } => Vec::new(),
        }
    }

    /// The context with which the model was started in LM Studio the last time. For llama-server,
    /// the entry decides and not the details.
    fn lm_studio_context(&self, model: &Model) -> Option<u64> {
        let Self::Open(list) = self else {
            return None;
        };
        let entry = &list.main_entry(model)?.entry;
        let is_lm_studio = matches!(entry.runner, Runner::LmStudio { .. });
        (is_lm_studio && is_possible(model, entry.context)).then_some(entry.context)
    }
}

/// The form for an entry takes every number up to the maximum, not only the usual ones.
fn is_possible(model: &Model, context: u64) -> bool {
    let choices = context_choices(model);
    choices.last().is_some_and(|&max| context <= max)
}

struct OpenedList {
    list: Result<StartList, (ListProblem, String)>,
    /// How it compares to the list of the terminal commands
    look: Result<Look, SyncError>,
    fingerprint: Fingerprint,
}

/// The model in the details and what is chosen there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub id: String,
    pub context: u64,
    /// Entry of the model list whose flags count. `None` for the usual one
    pub key: Option<String>,
}

#[derive(Clone, Copy)]
pub struct ModelsState {
    pub overview: Signal<Option<Overview>>,
    pub list: Signal<ListState>,
    /// The scan itself crashed. Unreadable folders are part of the overview instead.
    pub scan_failed: Signal<bool>,
    pub refreshing: Signal<bool>,
    /// Number of the newest scan. Results of older ones are ignored.
    pub(super) newest: Signal<u64>,
    /// Number of entries and notices of an import that just happened
    pub import_report: Signal<Option<(usize, Vec<Notice>)>>,
    pub filter: Signal<Filter>,
    pub sort: Signal<Sort>,
    pub selection: Signal<Option<Selection>>,
    /// Where the arrow keys go on after the details were closed
    last_selected: Signal<Option<String>>,
    pub list_element: Signal<Option<Rc<MountedData>>>,
    pub sync: SyncState,
    pub editing: Editing,
    /// Names of all models in LM Studio at the last look, if it was running
    lm_studio_names: CopyValue<Option<Option<Vec<String>>>>,
}

impl ModelsState {
    pub fn new() -> Self {
        Self {
            overview: signal(None),
            list: signal(ListState::Reading),
            scan_failed: signal(false),
            refreshing: signal(true),
            newest: signal(0),
            import_report: signal(None),
            filter: signal(Filter::default()),
            sort: signal(Sort::default()),
            selection: signal(None),
            last_selected: signal(None),
            list_element: signal(None),
            sync: SyncState::new(),
            editing: Editing::new(),
            lm_studio_names: value(None),
        }
    }

    /// Scans at the start and after every [`Self::refresh`]. Belongs in the component that owns
    /// the signals, so a scan goes on when the user looks at another screen.
    pub fn use_scanner(self, control: Control) {
        use_effect(move || {
            let number = (self.newest)();
            spawn(self.scan(number, control.clone()));
        });
    }

    /// Looks for the names of MLX models again as soon as LM Studio runs or knows other models.
    pub fn use_names(self, server: ServerState) {
        use_effect(move || {
            let names = match server
                .others
                .read()
                .as_ref()
                .map(|others| &others.lm_studio)
            {
                None => return,
                Some(lm_studio::State::Running { keys, .. }) => Some(keys.clone()),
                Some(_) => None,
            };
            self.follow_lm_studio(names);
        });
    }

    fn follow_lm_studio(mut self, names: Option<Vec<String>>) {
        let before = self.lm_studio_names.replace(Some(names.clone()));
        let is_nameless = |model: &Model| {
            model.format == Format::Mlx && model.status == Status::Ready && model.lms_key.is_none()
        };
        // The scan at the start has asked LM Studio itself.
        let is_new = names.is_some() && before.is_some_and(|before| before != names);
        let overview = self.overview.peek();
        let mut models = overview.iter().flat_map(|overview| &overview.scan.models);
        if is_new && models.any(is_nameless) {
            info!("LM Studio may know more names now");
            self.refresh();
        }
    }

    /// The old list stays visible until the new one is there.
    pub fn refresh(mut self) {
        self.refreshing.set(true);
        *self.newest.write() += 1;
    }

    /// The models appear as soon as they are known, because opening the list can take seconds.
    async fn scan(mut self, number: u64, control: Control) {
        let paths = control.paths().clone();
        let for_list = paths.clone();
        let list = spawn_blocking(move || open_list(&for_list));
        let overview = spawn_blocking(move || Overview::read(&paths)).await;
        self.show_overview(number, overview);
        let list = list.await;
        self.show_list(number, list);
        self.name_models(number, control).await;
        if self.is_newest(number) {
            self.refreshing.set(false);
        }
    }

    /// Last, because LM Studio can take some time to answer.
    async fn name_models(mut self, number: u64, control: Control) {
        let overview = self.overview.peek();
        let Some(mut models) = overview.as_ref().map(|o| o.scan.models.clone()) else {
            return;
        };
        drop(overview);
        let named = spawn_blocking(move || {
            control.name_models(&mut models);
            models
        });
        let Ok(named) = named.await else {
            return error!("asking LM Studio for names crashed");
        };
        let is_known = |overview: &Overview| overview.scan.models == named;
        let is_new = !self.overview.peek().as_ref().is_none_or(is_known);
        if is_new
            && self.is_newest(number)
            && let Some(overview) = self.overview.write().as_mut()
        {
            overview.scan.models = named;
        }
    }

    /// After the list was changed by the app itself.
    pub async fn reload_list(self, paths: Paths) {
        if *self.refreshing.peek() {
            // This scan may have read the old list already.
            return self.refresh();
        }
        let number = *self.newest.peek();
        let list = spawn_blocking(move || open_list(&paths)).await;
        self.show_list(number, list);
    }

    /// Reads the list again if one of its files was changed outside this window.
    pub async fn notice_changes(self, paths: Paths) {
        let Some(known) = self.sync.fingerprint.peek().clone() else {
            return;
        };
        if *self.refreshing.peek() {
            return;
        }
        let work = paths.clone();
        let now = spawn_blocking(move || zsh_sync::fingerprint(&work)).await;
        let is_known = |now: &Fingerprint| {
            let last = self.sync.fingerprint.peek();
            // The app itself may have changed them while this look was going on.
            *now == known || last.as_ref() != Some(&known)
        };
        if now.is_ok_and(|now| !is_known(&now)) {
            info!("the model list was changed");
            self.reload_list(paths).await;
        }
    }

    fn is_newest(self, number: u64) -> bool {
        *self.newest.peek() == number
    }

    pub(super) fn show_overview(mut self, number: u64, result: Result<Overview, JoinError>) {
        if !self.is_newest(number) {
            return;
        }
        let overview = match result {
            Ok(overview) => overview,
            Err(error) => {
                error!("the scan crashed: {error}");
                self.scan_failed.set(true);
                return;
            }
        };
        log(&overview);

        let selection = self.selection.peek().clone();
        if let Some(mut selection) = selection {
            let kept = overview.model(&selection.id).map(|model| {
                // The model may be another one now, with another maximum.
                if !is_possible(model, selection.context) {
                    selection.context = default_context(model);
                }
                selection
            });
            if kept.is_none() {
                self.editing.forget();
            }
            self.selection.set(kept);
        }
        self.scan_failed.set(false);
        self.overview.set(Some(overview));
    }

    fn show_list(mut self, number: u64, result: Result<OpenedList, JoinError>) {
        if !self.is_newest(number) {
            return;
        }
        let result = result.map(|opened| {
            self.sync.show(opened.look);
            self.sync.fingerprint.set(Some(opened.fingerprint));
            opened.list
        });
        let list = match result {
            Ok(Ok(mut list)) => {
                info!("model list: {} entries", list.entries.len());
                if let Some(notices) = list.imported.take() {
                    info!("model list imported, {} notices", notices.len());
                    self.import_report.set(Some((list.entries.len(), notices)));
                }
                ListState::Open(list)
            }
            Ok(Err((problem, detail))) => {
                error!("model list: {detail}");
                ListState::Failed { problem, detail }
            }
            Err(error) => {
                error!("opening the model list crashed: {error}");
                ListState::Failed {
                    problem: ListProblem::NotRead,
                    detail: error.to_string(),
                }
            }
        };
        self.list.set(list);
    }

    pub fn selected_id(self) -> Option<String> {
        let selection = self.selection.read();
        selection.as_ref().map(|selection| selection.id.clone())
    }

    /// The model that was selected before the details were closed.
    pub fn last_selected(self) -> Option<String> {
        self.last_selected.peek().clone()
    }

    /// Asks first if the form has changes that are not saved.
    pub fn select(mut self, id: &str) {
        let is_selected = |selection: &Selection| selection.id == id;
        if self.selection.peek().as_ref().is_some_and(is_selected)
            || !self.editing.may_leave(Leave::Select(id.to_owned()))
        {
            return;
        }
        let list = self.list.peek();
        let selection = self.overview.peek().as_ref().and_then(|overview| {
            overview.model(id).map(|model| Selection {
                id: id.to_owned(),
                context: list
                    .lm_studio_context(model)
                    .unwrap_or_else(|| default_context(model)),
                key: None,
            })
        });
        self.last_selected.set(Some(id.to_owned()));
        self.selection.set(selection);
    }

    /// Asks first if the form has changes that are not saved.
    pub fn close_details(mut self) {
        if !self.editing.may_leave(Leave::Details) {
            return;
        }
        self.selection.set(None);
        self.focus_list();
    }

    /// The keyboard focus would be lost with the closed details.
    pub fn focus_list(self) {
        let element = self.list_element.peek().clone();
        if let Some(element) = element {
            focus_on(element);
        }
    }

    /// Takes something out of the list that was just deleted, and opens the next model in its place.
    /// What else has changed is only known after the next scan, which begins here.
    ///
    /// `is_seen`: the list is on the screen. Returns whether it has got the keyboard focus.
    pub(super) fn drop_deleted(mut self, target: &Target, is_seen: bool) -> bool {
        let next = match target {
            Target::Model(id) if self.selected_id().as_ref() == Some(id) => Some(self.next_to(id)),
            Target::Model(_) => None,
            // The button was below the list, and it is gone.
            Target::Files(_) => is_seen.then_some(None),
        };
        if let Some(overview) = self.overview.write().as_mut() {
            let scan = &mut overview.scan;
            match target {
                Target::Model(id) => scan.models.retain(|model| model.id != *id),
                Target::Files(files) => scan.unassigned.retain(|file| !files.contains(&file.path)),
            }
        }
        if let Target::Model(_) = target
            && let Some(next) = &next
        {
            self.editing.forget();
            self.selection.set(None);
            if let Some(id) = next {
                self.select(id);
            }
        }
        self.refresh();
        let is_empty = |overview: &Overview| overview.scan.models.is_empty();
        let has_list = !self.overview.peek().as_ref().is_none_or(is_empty);
        let has_focus = next.is_some() && is_seen && has_list;
        if has_focus {
            self.focus_list();
        }
        has_focus
    }

    /// The model below this one, or the one above the last one
    fn next_to(self, id: &str) -> Option<String> {
        let overview = self.overview.peek();
        let list = self.list.peek();
        let no_list = StartList::default();
        let list = match &*list {
            ListState::Open(list) => list,
            ListState::Reading | ListState::Failed { .. } => &no_list,
        };
        let rows = rows(
            overview.as_ref()?,
            list,
            &self.filter.peek(),
            *self.sort.peek(),
        );
        let ids = rows.ready.iter().chain(&rows.unusable);
        let ids: Vec<&str> = ids.map(|row| row.model.id.as_str()).collect();
        let index = ids.iter().position(|other| *other == id)?;
        let next = ids.get(index + 1);
        let next = next.or_else(|| ids.get(index.checked_sub(1)?));
        next.map(|id| (*id).to_owned())
    }

    pub fn change_selection(mut self, change: impl FnOnce(&mut Selection)) {
        if let Some(selection) = self.selection.write().as_mut() {
            change(selection);
        }
    }
}

/// One at a time: two imports at once would both write the new list.
fn open_list(paths: &Paths) -> OpenedList {
    static OPENING: Mutex<()> = Mutex::new(());
    let _only_one = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
    let list = StartList::open(paths).map_err(|error| {
        let exists = paths.models_file().exists();
        (ListProblem::new(&error, exists), error.to_string())
    });
    OpenedList {
        list,
        // Before the look, so a change during the look is noticed the next time.
        fingerprint: zsh_sync::fingerprint(paths),
        look: zsh_sync::look(paths),
    }
}

fn log(overview: &Overview) {
    let scan = &overview.scan;
    info!(
        "scan: {} models with {} bytes, {} other files, {} problems",
        scan.models.len(),
        overview.model_bytes(),
        scan.unassigned.len(),
        scan.problems.len(),
    );
    if let Err(error) = &overview.limit {
        error!("memory limit: {error}");
    }
    if let Err(error) = &overview.free_bytes {
        error!("free disk space: {error}");
    }
}
