//! Signals of the Models screen. They belong to the app, so the list, the filters and the
//! selection are still there after a visit to another screen.

use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::import_zsh::{ImportError, Notice};
use llm_core::memory::{context_choices, default_context};
use llm_core::model::Model;
use llm_core::overview::{Filter, Overview, Sort, StartList};
use llm_core::paths::Paths;
use llm_core::registry::{Entry, RegistryError, Runner};
use tokio::task::{JoinError, spawn_blocking};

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
        let is_possible = context_choices(model).contains(&entry.context);
        (is_possible && matches!(entry.runner, Runner::LmStudio { .. })).then_some(entry.context)
    }
}

type OpenedList = Result<StartList, (ListProblem, String)>;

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
}

impl ModelsState {
    /// Call inside a component, because the signals belong to the component that creates them.
    pub fn new() -> Self {
        Self {
            overview: Signal::new(None),
            list: Signal::new(ListState::Reading),
            scan_failed: Signal::new(false),
            refreshing: Signal::new(true),
            newest: Signal::new(0),
            import_report: Signal::new(None),
            filter: Signal::new(Filter::default()),
            sort: Signal::new(Sort::default()),
            selection: Signal::new(None),
            last_selected: Signal::new(None),
            list_element: Signal::new(None),
        }
    }

    /// Scans at the start and after every [`Self::refresh`]. Belongs in the component that owns
    /// the signals, so a scan goes on when the user looks at another screen.
    pub fn use_scanner(self, paths: Paths) {
        use_effect(move || {
            let number = (self.newest)();
            spawn(self.scan(number, paths.clone()));
        });
    }

    /// The old list stays visible until the new one is there.
    pub fn refresh(mut self) {
        self.refreshing.set(true);
        *self.newest.write() += 1;
    }

    /// The models appear as soon as they are known, because opening the list can take seconds.
    async fn scan(mut self, number: u64, paths: Paths) {
        let for_list = paths.clone();
        let list = spawn_blocking(move || open_list(&for_list));
        let overview = spawn_blocking(move || Overview::read(&paths)).await;
        self.show_overview(number, overview);
        let list = list.await;
        self.show_list(number, list);
        if self.is_newest(number) {
            self.refreshing.set(false);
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
                if !context_choices(model).contains(&selection.context) {
                    selection.context = default_context(model);
                }
                selection
            });
            self.selection.set(kept);
        }
        self.scan_failed.set(false);
        self.overview.set(Some(overview));
    }

    fn show_list(mut self, number: u64, result: Result<OpenedList, JoinError>) {
        if !self.is_newest(number) {
            return;
        }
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

    pub fn select(mut self, id: &str) {
        let is_selected = |selection: &Selection| selection.id == id;
        if self.selection.peek().as_ref().is_some_and(is_selected) {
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

    /// Gives the keyboard focus back to the list. It would be lost with the closed details.
    pub fn close_details(mut self) {
        self.selection.set(None);
        let element = self.list_element.peek().clone();
        if let Some(element) = element {
            // Not `spawn`: the task would end together with the details.
            spawn_forever(async move {
                if let Err(error) = element.set_focus(true).await {
                    warn!("cannot focus the list: {error}");
                }
            });
        }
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
    StartList::open(paths).map_err(|error| {
        let exists = paths.models_file().exists();
        (ListProblem::new(&error, exists), error.to_string())
    })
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
