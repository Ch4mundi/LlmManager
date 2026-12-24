//! Signals of the Find screen. They belong to the app, so the results, the model that is looked at
//! and a check that takes seconds are still there after a visit to another screen.
//!
//! Hugging Face is only asked after a click or the Return key. The log says that it was asked, but
//! never for what.

use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::control::Cancel;
use llm_core::hugging_face::{
    Checked, Cursor, Hit, HuggingFace, HuggingFaceError, Order, Page, Query, RepoId, Search,
    Version,
};
use llm_core::llama_library::{LlamaLibrary, Support};
use llm_core::model::{Format, Model};
use llm_core::paths::Paths;
use tokio::task::spawn_blocking;

use crate::server::focus;

/// Hugging Face can give a whole page that nothing on this Mac can run. Then the next ones are asked
/// for too, but not without an end.
const EMPTY_PAGES: usize = 3;

/// A question to Hugging Face
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Work {
    Running(Instant),
    Done,
    Failed(HuggingFaceError),
}

impl Work {
    fn start() -> Self {
        Self::Running(Instant::now())
    }

    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running(_))
    }
}

/// The last search
#[derive(Debug, Clone)]
pub struct Results {
    pub number: u64,
    cancel: Cancel,
    pub search: Search,
    pub hits: Vec<Hit>,
    pub next: Option<Cursor>,
    /// The search itself, or loading more
    pub work: Work,
}

/// A version of the model that is looked at
#[derive(Debug, Clone)]
pub struct Candidate {
    pub version: Version,
    pub checked: Option<Checked>,
    /// The check of only this version
    pub work: Work,
}

/// The model that is looked at. Everything about it is in here, so an answer can never appear under
/// the name of another model.
#[derive(Debug, Clone)]
pub struct Opened {
    pub number: u64,
    cancel: Cancel,
    pub hit: Hit,
    /// The list of versions
    pub list: Work,
    /// The check of all versions together
    pub check: Work,
    /// The largest first
    pub versions: Vec<Candidate>,
}

/// Why nothing was searched for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    Empty,
    /// The address of something else
    OtherAddress,
}

#[derive(Clone, Copy)]
pub struct FindState {
    hugging_face: CopyValue<HuggingFace>,
    paths: CopyValue<Paths>,
    /// Read before the first verdict, once for each run of the app
    library: CopyValue<Arc<OnceLock<LlamaLibrary>>>,
    /// Counts the questions. An answer with an older number comes too late.
    count: CopyValue<u64>,
    pub text: Signal<String>,
    pub unusable: Signal<Option<Unusable>>,
    pub format: Signal<Format>,
    pub order: Signal<Order>,
    pub results: Signal<Option<Results>>,
    pub opened: Signal<Option<Opened>>,
    /// The row that the arrow keys have reached
    pub active: Signal<Option<usize>>,
    pub list_element: Signal<Option<Rc<MountedData>>>,
}

impl FindState {
    /// Call inside a component.
    pub fn new(hugging_face: HuggingFace, paths: Paths) -> Self {
        Self {
            hugging_face: value(hugging_face),
            paths: value(paths),
            library: value(Arc::default()),
            count: value(0),
            text: signal(String::new()),
            unusable: signal(None),
            format: signal(Format::Gguf),
            order: signal(Order::default()),
            results: signal(None),
            opened: signal(None),
            active: signal(None),
            list_element: signal(None),
        }
    }

    fn next_number(mut self) -> u64 {
        *self.count.write() += 1;
        *self.count.peek()
    }

    /// Searches for what is in the field.
    pub fn submit(mut self) {
        let text = self.text.peek().clone();
        let query = Query::parse(&text);
        self.unusable.set(match query {
            Some(_) => None,
            None if text.trim().is_empty() => Some(Unusable::Empty),
            None => Some(Unusable::OtherAddress),
        });
        if let Some(query) = query {
            self.search(query);
        }
    }

    pub fn choose_format(mut self, format: Format) {
        self.format.set(format);
        self.search_again();
    }

    pub fn choose_order(mut self, order: Order) {
        self.order.set(order);
        self.search_again();
    }

    /// Repeats the last search with another choice. If there is something new in the field, the user
    /// is not done yet, and nothing is sent.
    fn search_again(self) {
        let last = self
            .results
            .peek()
            .as_ref()
            .map(|results| results.search.query.clone());
        // The choices do not matter for the address of a model.
        let is_words = matches!(last, Some(Query::Words(_)));
        if let Some(query) = last.filter(|_| is_words)
            && Query::parse(&self.text.peek()).as_ref() == Some(&query)
        {
            self.search(query);
        }
    }

    fn search(mut self, query: Query) {
        self.end();
        let number = self.next_number();
        let search = Search {
            query,
            format: *self.format.peek(),
            order: *self.order.peek(),
        };
        self.active.set(None);
        self.results.set(Some(Results {
            number,
            cancel: Cancel::default(),
            search,
            hits: Vec::new(),
            next: None,
            work: Work::start(),
        }));
        self.load_page();
    }

    /// Nobody waits for the answers to earlier questions any more.
    fn end(mut self) {
        if let Some(results) = self.results.peek().as_ref() {
            results.cancel.cancel();
        }
        self.end_check();
        if self.opened.peek().is_some() {
            self.opened.set(None);
        }
    }

    fn end_check(self) {
        if let Some(opened) = self.opened.peek().as_ref() {
            opened.cancel.cancel();
        }
    }

    /// Goes on with the last search, also after an error.
    pub fn load_more(mut self) {
        {
            let mut results = self.results.write();
            let Some(results) = results
                .as_mut()
                .filter(|results| !results.work.is_running())
            else {
                return;
            };
            results.work = Work::start();
        }
        self.load_page();
    }

    fn load_page(self) {
        let Some(results) = self.results.peek().clone() else {
            return;
        };
        info!("Hugging Face: search");
        let client = self.hugging_face.peek().until(&results.cancel);
        spawn_forever(async move {
            let Results { search, next, .. } = results;
            let page = ask(move || usable_page(&client, &search, next)).await;
            self.show_page(results.number, page);
        });
    }

    fn show_page(mut self, number: u64, page: Result<Page, HuggingFaceError>) {
        let is_newest = |results: &Results| results.number == number;
        if !self.results.peek().as_ref().is_some_and(is_newest) {
            return;
        }
        let mut results = self.results.write();
        let Some(results) = results.as_mut() else {
            return;
        };
        match page {
            Ok(page) => {
                info!("Hugging Face: {} models", page.hits.len());
                // A model can move to the next page while the user reads the first one.
                for hit in page.hits {
                    if results.hits.iter().all(|other| other.repo != hit.repo) {
                        results.hits.push(hit);
                    }
                }
                results.next = page.next;
                results.work = Work::Done;
            }
            Err(error) => {
                warn!("Hugging Face: {error}");
                results.work = Work::Failed(error);
            }
        }
    }

    /// Shows the versions of one of the hits.
    pub fn open(mut self, repo: &RepoId) {
        let is_open = |opened: &Opened| opened.hit.repo == *repo;
        if self.opened.peek().as_ref().is_some_and(is_open) {
            return;
        }
        let hit = self.results.peek().as_ref().and_then(|results| {
            let hit = results.hits.iter().find(|hit| hit.repo == *repo);
            hit.cloned()
        });
        let Some(hit) = hit else {
            return;
        };
        self.end_check();
        let number = self.next_number();
        self.opened.set(Some(Opened {
            number,
            cancel: Cancel::default(),
            hit,
            list: Work::start(),
            check: Work::start(),
            versions: Vec::new(),
        }));
        self.load_versions();
    }

    pub fn close(mut self) {
        self.end_check();
        self.opened.set(None);
        // The keyboard focus would be lost with the closed details.
        focus(self.list_element);
    }

    /// Asks for whatever is still missing, also after an error.
    pub fn try_again(mut self) {
        if let Some(opened) = self.opened.write().as_mut() {
            if opened.list != Work::Done {
                opened.list = Work::start();
            }
            opened.check = Work::start();
        }
        self.load_versions();
    }

    /// The sizes appear as soon as the list is there, because the check takes much longer.
    fn load_versions(self) {
        let Some(Opened {
            number,
            cancel,
            hit,
            list,
            versions,
            ..
        }) = self.opened.peek().clone()
        else {
            return;
        };
        let client = self.hugging_face.peek().until(&cancel);
        spawn_forever(async move {
            let versions = if list == Work::Done {
                versions
                    .into_iter()
                    .map(|candidate| candidate.version)
                    .collect()
            } else {
                info!("Hugging Face: list of versions");
                let (client, hit) = (client.clone(), hit.clone());
                let versions = ask(move || client.versions(&hit)).await;
                match self.show_versions(number, versions) {
                    Some(versions) => versions,
                    None => return,
                }
            };
            // The files of such a model are listed, but nobody gets them without an account.
            let checked = if hit.gated {
                Err(HuggingFaceError::Gated)
            } else {
                info!("Hugging Face: check of all versions");
                let library = self.library();
                ask(move || {
                    library();
                    client.check(&hit, &versions)
                })
                .await
            };
            self.show_checked(number, checked);
        });
    }

    /// Reads the names in the library of llama.cpp if that has not happened yet. For another thread
    fn library(self) -> impl FnOnce() + Send {
        let library = Arc::clone(&self.library.peek());
        let paths = self.paths.peek().clone();
        move || {
            library.get_or_init(|| LlamaLibrary::read(&paths));
        }
    }

    /// Changes the model that is looked at, unless it is another one by now.
    fn update(mut self, number: u64, change: impl FnOnce(&mut Opened)) {
        let is_newest = |opened: &Opened| opened.number == number;
        if self.opened.peek().as_ref().is_some_and(is_newest)
            && let Some(opened) = self.opened.write().as_mut()
        {
            change(opened);
        }
    }

    /// Returns the versions that can be checked now.
    fn show_versions(
        self,
        number: u64,
        versions: Result<Vec<Version>, HuggingFaceError>,
    ) -> Option<Vec<Version>> {
        let mut found = None;
        self.update(number, |opened| match versions {
            Ok(versions) => {
                let candidate = |version: &Version| Candidate {
                    version: version.clone(),
                    checked: None,
                    work: Work::Done,
                };
                opened.versions = versions.iter().map(candidate).collect();
                opened.list = Work::Done;
                if versions.is_empty() {
                    opened.check = Work::Done;
                } else {
                    found = Some(versions);
                }
            }
            Err(error) => {
                warn!("Hugging Face: {error}");
                opened.list = Work::Failed(error);
            }
        });
        found
    }

    fn show_checked(self, number: u64, checked: Result<Vec<Option<Checked>>, HuggingFaceError>) {
        self.update(number, |opened| match checked {
            Ok(checked) => {
                info!("Hugging Face: check done");
                for (candidate, checked) in opened.versions.iter_mut().zip(checked) {
                    candidate.checked = checked;
                }
                opened.check = Work::Done;
            }
            Err(error) => {
                warn!("Hugging Face: {error}");
                opened.check = Work::Failed(error);
            }
        });
    }

    /// Reads what the version itself says, in place of an estimate from another one.
    pub fn check_version(self, index: usize) {
        let Some(opened) = self.opened.peek().clone() else {
            return;
        };
        let Some(candidate) = opened.versions.get(index) else {
            return;
        };
        if candidate.work.is_running() {
            return;
        }
        let version = candidate.version.clone();
        let show = move |work: Work, checked: Option<Checked>| {
            self.update(opened.number, |opened| {
                if let Work::Failed(error) = &work {
                    warn!("Hugging Face: {error}");
                }
                let candidate = &mut opened.versions[index];
                candidate.work = work;
                // An older estimate is better than none.
                candidate.checked = checked.or(candidate.checked.take());
            });
        };
        show(Work::start(), None);
        info!("Hugging Face: check of one version");
        let client = self.hugging_face.peek().until(&opened.cancel);
        let (hit, library) = (opened.hit, self.library());
        spawn_forever(async move {
            let checked = ask(move || {
                library();
                client.check_version(&hit, &version)
            });
            match checked.await {
                Ok(checked) => show(Work::Done, Some(checked)),
                Err(error) => show(Work::Failed(error), None),
            }
        });
    }

    /// The type of a model that the installed llama.cpp probably does not know. MLX models run in LM
    /// Studio, about which nothing is known.
    pub fn unknown_type(self, model: &Model) -> Option<String> {
        let library = self.library.peek();
        let architecture = model.architecture.as_ref()?;
        let is_unknown = library.get()?.supports(architecture) == Support::ProbablyNot;
        (model.format == Format::Gguf && is_unknown).then(|| architecture.clone())
    }
}

/// Belongs to the root, because the answers arrive in tasks of the root. Dioxus writes a long warning
/// into the log each time such a task uses a signal of a component.
fn signal<T: 'static>(value: T) -> Signal<T> {
    Signal::new_in_scope(value, ScopeId::ROOT)
}

fn value<T: 'static>(value: T) -> CopyValue<T> {
    CopyValue::new_in_scope(value, ScopeId::ROOT)
}

/// The next page with something on it
fn usable_page(
    client: &HuggingFace,
    search: &Search,
    start: Option<Cursor>,
) -> Result<Page, HuggingFaceError> {
    let mut page = client.search(search, start.as_ref())?;
    for _ in 0..EMPTY_PAGES {
        if !page.hits.is_empty() || page.next.is_none() {
            break;
        }
        page = client.search(search, page.next.as_ref())?;
    }
    Ok(page)
}

/// Waits for the network in another thread.
async fn ask<T: Send + 'static>(
    question: impl FnOnce() -> Result<T, HuggingFaceError> + Send + 'static,
) -> Result<T, HuggingFaceError> {
    spawn_blocking(question).await.unwrap_or_else(|error| {
        error!("a question to Hugging Face crashed: {error}");
        Err(HuggingFaceError::Unexpected(
            "the question crashed".to_owned(),
        ))
    })
}
