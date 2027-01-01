//! Deleting a model, or files that belong to none: the question, what has become of it, and the way
//! back.
//!
//! The state belongs to the app: a deletion goes on when the user looks at another model or screen, or
//! closes the window, and quitting waits for its end.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::control::Cancel;
use llm_core::model::Model;
use llm_core::registry::{Edit, Entry};
use llm_core::removal::{
    Failure, Holder, Obstacle, Outcome, Plan, Removed, Remover, Running, Target, Timing, Trash,
    Undo, UndoError, Why, outline,
};
use llm_core::zsh_sync::{SyncError, Terminal};
use tokio::task::spawn_blocking;

use super::edit::carry_out;
use super::state::{ListState, ModelsState};
use crate::downloads::DownloadsState;
use crate::server::{Activity, Host, Place, ServerState, focus};
use crate::state::{AppState, Screen, signal, value};
use crate::tests_state::TestsState;

#[cfg(test)]
mod tests;
mod view;

pub use view::{Delete, EntriesWithoutFile, LastDeleted, RemovalNotice, Unassigned};

/// How long the end of the app waits for a deletion. It is hardly ever more than a moment.
const LAST_MOMENT: Duration = Duration::from_secs(8);

/// What a deletion needs from this Mac. Only `main` names the real one, so no test can reach the Trash.
#[derive(Clone)]
pub struct RemovalAccess {
    pub trash: Trash,
    pub running: Running,
    pub timing: Timing,
}

/// The conversation before a deletion
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    Checking,
    /// `is_changed`: the user has already agreed, but to another plan.
    Asks {
        plan: Plan,
        is_changed: bool,
    },
    Refused {
        plan: Plan,
        is_changed: bool,
    },
}

/// What is going on right now
#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    Deleting { target: Target, name: String },
    BringingBack(String),
    RemovingEntry,
}

/// How the last one has ended, until the user closes the message
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    Deleted(Box<Removed>),
    /// `None` if something has changed after the question, and nobody was there to see the new one
    NotDeleted {
        name: String,
        failure: Option<Failure>,
    },
    /// Somebody else was faster.
    NothingLeft(String),
    CameBack {
        name: String,
        terminal: Option<Terminal>,
    },
    NotBack {
        name: String,
        error: UndoError,
    },
    EntryRemoved {
        key: String,
        terminal: Terminal,
    },
    EntryStays {
        key: String,
        error: SyncError,
    },
}

/// The last deletion, as long as there is a way back
#[derive(Debug, Clone, PartialEq)]
struct Last {
    name: String,
    undo: Undo,
}

/// Work in another thread. The end of the app has to wait for it.
#[derive(Clone, Default)]
struct Job {
    cancel: Cancel,
    is_over: Arc<AtomicBool>,
}

/// Also says so after a crash
struct Over(Arc<AtomicBool>);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Clone, Copy)]
pub struct RemovalState {
    app: AppState,
    server: ServerState,
    models: ModelsState,
    tests: TestsState,
    remover: CopyValue<Remover>,
    /// The number belongs to the place on the screen that has asked.
    talk: Signal<Option<(u64, Stage)>>,
    count: CopyValue<u64>,
    /// The place that has asked, as long as it is on the screen
    asker: CopyValue<Option<u64>>,
    pub work: Signal<Option<Work>>,
    job: CopyValue<Option<Job>>,
    pub note: Signal<Option<Note>>,
    last: Signal<Option<Last>>,
    /// Where the message is
    place: Place,
}

impl RemovalState {
    pub fn new(
        app: AppState,
        server: ServerState,
        models: ModelsState,
        tests: TestsState,
        access: RemovalAccess,
    ) -> Self {
        let RemovalAccess {
            trash,
            running,
            timing,
        } = access;
        Self {
            app,
            server,
            models,
            tests,
            remover: value(Remover::new(server.control(), trash, running, timing)),
            talk: signal(None),
            count: value(0),
            asker: value(None),
            work: signal(None),
            job: value(None),
            note: signal(None),
            last: signal(None),
            place: signal(None),
        }
    }

    /// Whether something is being deleted or brought back right now.
    pub fn is_busy(self) -> bool {
        self.work.read().is_some()
    }

    /// Whether [`RemovalNotice`] has something to say.
    pub fn has_note(self) -> bool {
        self.note.read().is_some()
    }

    fn stage(self, number: Option<u64>) -> Option<Stage> {
        let talk = self.talk.read();
        let (asked, stage) = talk.as_ref()?;
        (Some(*asked) == number).then(|| stage.clone())
    }

    /// Finds out what a deletion would do. Returns the number under which the answer appears.
    fn ask(mut self, target: Target, name: String) -> u64 {
        let number = *self.count.peek() + 1;
        self.count.set(number);
        self.asker.set(Some(number));
        self.talk.set(Some((number, Stage::Checking)));
        let remover = self.remover.peek().clone();
        spawn_forever(async move {
            let plan = spawn_blocking(move || remover.plan(&target)).await;
            // Nobody waits for it any more.
            if !matches!(&*self.talk.peek(), Some((asked, _)) if *asked == number) {
                return;
            }
            match plan {
                Ok(Some(plan)) => self.answer(number, plan, false),
                Ok(None) => self.nothing_left(name),
                Err(error) => self.failed(name, Why::System(error.to_string()).into()),
            }
        });
        number
    }

    fn answer(mut self, number: u64, plan: Plan, is_changed: bool) {
        let stage = if plan.is_possible() {
            Stage::Asks { plan, is_changed }
        } else {
            info!("{} cannot be deleted: {:?}", plan.name, plan.obstacles);
            Stage::Refused { plan, is_changed }
        };
        self.talk.set(Some((number, stage)));
    }

    fn nothing_left(mut self, name: String) {
        info!("{name} is gone already");
        self.talk.set(None);
        self.note.set(Some(Note::NothingLeft(name)));
        self.models.refresh();
    }

    fn failed(mut self, name: String, failure: Failure) {
        error!(
            "{name} was not deleted: {failure}, stuck: {:?}",
            failure.stuck
        );
        self.talk.set(None);
        let failure = Some(failure);
        self.note.set(Some(Note::NotDeleted { name, failure }));
    }

    fn say_no(mut self) {
        self.talk.set(None);
    }

    /// The place that has asked is not on the screen any more. Nobody could answer there.
    fn leave(mut self, number: u64) {
        if *self.asker.peek() != Some(number) {
            return;
        }
        self.asker.set(None);
        let talk = self.talk.peek().clone();
        let Some((asked, stage)) = talk.filter(|(asked, _)| *asked == number) else {
            return;
        };
        // Not now: the place is just being taken off the screen.
        spawn_forever(async move {
            if matches!(&*self.talk.peek(), Some((other, _)) if *other == asked) {
                self.say_no();
            }
            // Whoever has said yes has to know that it did not happen, also if they have left in the
            // moment when the new question came.
            if let Stage::Asks { plan, is_changed } | Stage::Refused { plan, is_changed } = stage
                && is_changed
            {
                self.not_deleted_yet(plan.name);
            }
        });
    }

    fn not_deleted_yet(mut self, name: String) {
        let failure = None;
        self.note.set(Some(Note::NotDeleted { name, failure }));
    }

    /// Does the work in another thread, and lets the end of the app wait for it.
    async fn run<T: Send + 'static>(
        mut self,
        work: impl FnOnce(&Remover, &Cancel) -> T + Send + 'static,
    ) -> Result<T, String> {
        let job = Job::default();
        self.job.set(Some(job.clone()));
        let remover = self.remover.peek().clone();
        let done = spawn_blocking(move || {
            let _over = Over(job.is_over);
            work(&remover, &job.cancel)
        });
        let done = done.await;
        self.job.set(None);
        done.map_err(|error| error.to_string())
    }

    /// Does what the open question says.
    fn agree(mut self) {
        if self.work.peek().is_some() {
            return;
        }
        let talk = self.talk.write().take();
        let Some((number, Stage::Asks { plan, .. })) = talk else {
            return;
        };
        let name = plan.name.clone();
        info!("delete {name}: {} files", plan.files.len());
        self.note.set(None);
        self.work.set(Some(Work::Deleting {
            target: plan.target.clone(),
            name: name.clone(),
        }));
        // Not `spawn`: the task would end together with the details.
        spawn_forever(async move {
            let outcome = self
                .run(move |remover, cancel| remover.remove(&plan, cancel))
                .await;
            self.work.set(None);
            match outcome {
                Ok(Ok(Outcome::Done(removed))) => self.deleted(removed),
                Ok(Ok(Outcome::Changed(Some(plan)))) => {
                    info!("{name} has changed since the question");
                    self.models.refresh();
                    if *self.asker.peek() == Some(number) {
                        self.answer(number, plan, true);
                    } else {
                        self.not_deleted_yet(name);
                    }
                }
                Ok(Ok(Outcome::Changed(None))) => self.nothing_left(name),
                Ok(Ok(Outcome::Cancelled)) => info!("{name} was not deleted"),
                Ok(Err(failure)) => {
                    self.failed(name, failure);
                    // Some of the files may still be in the Trash.
                    self.models.refresh();
                }
                Err(crash) => {
                    self.failed(name, Why::System(crash).into());
                    self.models.refresh();
                }
            }
        });
    }

    fn deleted(mut self, removed: Box<Removed>) {
        let plan = &removed.plan;
        info!("{} is deleted: {:?}", plan.name, removed.space);
        if let Some(problem) = &removed.list_problem {
            error!("its entries are still there: {problem}");
        }
        let last = removed.undo.clone().map(|undo| Last {
            name: plan.name.clone(),
            undo,
        });
        // Only one way back: whatever was deleted before stays in the Trash.
        self.last.set(last);
        if let Some(model) = self.model(&plan.target) {
            self.tests.forget(&model, &plan.entries);
        }
        let is_seen = *self.app.screen.peek() == Screen::Models;
        let has_focus = self.models.drop_deleted(&plan.target, is_seen);
        self.note.set(Some(Note::Deleted(removed)));
        if !has_focus && is_seen {
            focus(self.place);
        }
    }

    fn model(self, target: &Target) -> Option<Model> {
        let Target::Model(id) = target else {
            return None;
        };
        let overview = self.models.overview.peek();
        overview.as_ref()?.model(id).cloned()
    }

    /// Takes the last deletion back.
    fn undo(mut self) {
        let last = self.last.peek().clone();
        let Some(Last { name, undo }) = last.filter(|_| self.work.peek().is_none()) else {
            return;
        };
        info!("bring {name} back");
        self.note.set(None);
        self.work.set(Some(Work::BringingBack(name.clone())));
        spawn_forever(async move {
            let undone = self.run(move |remover, _| remover.undo(&undo)).await;
            self.work.set(None);
            let undone = undone.unwrap_or_else(|crash| {
                Err(UndoError::Files {
                    message: crash,
                    stuck: Vec::new(),
                })
            });
            self.note.set(Some(match undone {
                Ok(undone) => {
                    info!("{name} is back");
                    self.last.set(None);
                    let terminal = undone.terminal;
                    Note::CameBack { name, terminal }
                }
                Err(error) => {
                    error!("{name} is not back: {error}");
                    if error == UndoError::Gone {
                        self.last.set(None);
                    }
                    Note::NotBack { name, error }
                }
            }));
            // Also after an error: the files can be there without their entries.
            self.models.refresh();
        });
    }

    /// An entry whose file is gone. There is nothing else to delete.
    fn remove_entry(mut self, entry: Entry) {
        if self.work.peek().is_some() {
            return;
        }
        self.note.set(None);
        self.work.set(Some(Work::RemovingEntry));
        spawn_forever(async move {
            let key = entry.key.clone();
            let saved = carry_out(self.server, Edit::Remove(entry)).await;
            self.models.reload_list(self.server.paths()).await;
            self.work.set(None);
            self.note.set(Some(match saved {
                Ok(saved) => Note::EntryRemoved {
                    key,
                    terminal: saved.terminal,
                },
                Err(error) => Note::EntryStays { key, error },
            }));
        });
    }

    /// Only for the moment when macOS ends the app without asking it: no task runs any more, so this
    /// waits by itself. An Ollama that the app has started must not stay, and files must not be left on
    /// half of the way.
    pub fn end(self) {
        let Some(job) = self.job.peek().clone() else {
            return;
        };
        job.cancel.cancel();
        let start = Instant::now();
        while !job.is_over.load(Ordering::Acquire) && start.elapsed() < LAST_MOMENT {
            thread::sleep(Duration::from_millis(20));
        }
        info!("deletion ended together with the app");
    }

    /// What the window knows about a deletion without asking anybody. `None` if there is nothing to
    /// delete.
    fn outline(self, target: &Target) -> Option<Plan> {
        let overview = self.models.overview.read();
        let list = self.models.list.read();
        let default = match &*list {
            ListState::Open(list) => {
                let mut entries = list.entries.iter();
                entries.find(|configured| configured.is_default)
            }
            ListState::Reading | ListState::Failed { .. } => None,
        };
        let default = default.map(|configured| configured.entry.key.as_str());
        let paths = self.server.paths();
        let scan = &overview.as_ref()?.scan;
        let mut plan = outline(target, &paths, scan, &list.entries(), default)?;
        if let ListState::Failed { detail, .. } = &*list {
            plan.obstacles.push(Obstacle::NoList(detail.clone()));
        }
        Some(plan)
    }

    /// The reasons that can come and go every second, as far as the window knows them. The rest comes
    /// with the plan.
    fn obstacles_now(self, id: &str, downloads: DownloadsState) -> Vec<Obstacle> {
        if downloads.of_model(id).is_some() {
            return vec![Obstacle::Download];
        }
        if self.server.test.read().is_some() {
            return vec![Obstacle::Test];
        }
        let overview = self.models.overview.read();
        let Some(model) = overview.as_ref().and_then(|overview| overview.model(id)) else {
            return Vec::new();
        };
        let list = self.models.list.read();
        let views = self.server.views(&list.entries());
        let views = views.of(model);
        let obstacle = views.iter().find_map(|view| {
            let holder = match view.host {
                Host::LlamaServer => Holder::LlamaServer,
                Host::LmStudio(_) => Holder::LmStudio,
                Host::Ollama(_) => Holder::Ollama,
                Host::Splash(_) => Holder::Splash,
            };
            match view.activity {
                Activity::Running | Activity::Released => Some(Obstacle::Runs(holder)),
                Activity::Silent => Some(Obstacle::Unclear(holder)),
                Activity::Stopping | Activity::Cancelling => Some(Obstacle::Busy),
                Activity::OpeningLmStudio
                | Activity::Loading
                | Activity::WarmingUp
                | Activity::Switching
                | Activity::Waiting
                | Activity::LateLoad
                | Activity::Crashed
                | Activity::Recovering => Some(Obstacle::Loads(holder)),
                Activity::Checking
                | Activity::Unknown
                | Activity::Stopped
                | Activity::Failed
                | Activity::Ended
                | Activity::Other => None,
            }
        });
        Vec::from_iter(obstacle)
    }

    /// Entries of the list whose file does not exist, and whether they have to stay: as long as there
    /// are others, one of them has to be the default.
    fn without_file(self) -> Vec<(Entry, bool)> {
        match &*self.models.list.read() {
            ListState::Open(list) => {
                let entries = list.entries.iter();
                let missing = entries.filter(|configured| configured.is_file_missing);
                let has_others = list.entries.len() > 1;
                missing
                    .map(|found| (found.entry.clone(), found.is_default && has_others))
                    .collect()
            }
            ListState::Reading | ListState::Failed { .. } => Vec::new(),
        }
    }
}

/// The files that belong to no model, one group for each folder. Files directly in the folder with all
/// models have nothing to do with each other.
fn groups(files: &[(PathBuf, u64)], root: &Path) -> Vec<Vec<(PathBuf, u64)>> {
    let mut groups: Vec<Vec<(PathBuf, u64)>> = Vec::new();
    for file in files {
        let folder = file.0.parent();
        let same = groups.iter_mut().find(|group| {
            folder != Some(root)
                && group
                    .first()
                    .is_some_and(|(path, _)| path.parent() == folder)
        });
        match same {
            Some(group) => group.push(file.clone()),
            None => groups.push(vec![file.clone()]),
        }
    }
    groups
}
