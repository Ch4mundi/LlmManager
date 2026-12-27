//! Deletes a model that nobody needs any more, or files that belong to no model.
//!
//! First a [`Plan`], then the deletion. The plan says which files go, which stay because another
//! model needs them, and which entries of the model list go with them. The user agrees to exactly
//! this plan: it is made again right before the deletion, and if anything is different, nothing
//! happens.
//!
//! **Files of LM Studio only ever go into the Trash**, so there is a way back, see [`Undo`]. The app
//! never empties it. Ollama deletes its files itself and for good, because several of its models can
//! share a file and only Ollama knows its own rules.
//!
//! Everything here reads files, asks servers or waits, so call it in `spawn_blocking`.

use std::fmt;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::control::{Cancel, Control, Lock};
use crate::mac;
use crate::ollama as ollama_files;
use crate::paths::Paths;
use crate::registry::{Edit, FormerText, Place, Registry};
use crate::scan::{Scan, scan};
use crate::zsh_sync::{self, SyncError, Terminal};

mod files;
mod ollama;
mod plan;
#[cfg(test)]
mod tests;

pub use ollama::OllamaProblem;
pub use plan::{Holder, Obstacle, Plan, PlannedFile, Staying, Target, outline};

use files::Taken;

/// Moves a file or a whole folder into the Trash and says where it is now.
///
/// There is no default, so a test cannot reach the real Trash by accident.
#[derive(Clone)]
pub struct Trash(Arc<Take>);

type Take = dyn Fn(&Path) -> io::Result<PathBuf> + Send + Sync;

impl Trash {
    pub fn new(take: impl Fn(&Path) -> io::Result<PathBuf> + Send + Sync + 'static) -> Self {
        Self(Arc::new(take))
    }

    /// The one that the Finder shows
    pub fn of_macos() -> Self {
        Self::new(mac::move_to_trash)
    }

    fn take(&self, path: &Path) -> io::Result<PathBuf> {
        (self.0)(path)
    }
}

/// The programs that run on this Mac, by their paths. A closed port alone does not mean that a program
/// has no model loaded. As with the Trash, a test has to say what runs.
#[derive(Clone)]
pub struct Running(Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>);

impl Running {
    pub fn new(list: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static) -> Self {
        Self(Arc::new(list))
    }

    pub fn on_this_mac() -> Self {
        Self::new(|| mac::programs().into_iter().map(|(_, path)| path).collect())
    }

    fn any(&self, is_it: impl Fn(&Path) -> bool) -> bool {
        (self.0)().iter().any(|path| is_it(path))
    }
}

/// Only what is worth knowing in a log
impl fmt::Debug for Remover {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Remover")
    }
}

#[derive(Clone)]
pub struct Remover {
    control: Control,
    trash: Trash,
    running: Running,
    timing: Timing,
}

pub use ollama::Timing;

/// How a deletion has ended, if nothing went wrong
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(Box<Removed>),
    /// Nothing was changed: this is not the plan any more that the user has agreed to. `None` if
    /// there is nothing left to delete.
    Changed(Option<Plan>),
    /// Nothing was changed.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub plan: Plan,
    pub space: Space,
    /// What has become of the list of the terminal commands. `None` if there were no entries
    pub terminal: Option<Terminal>,
    /// The files are gone for good, but their entries are still in the list. Only with Ollama:
    /// otherwise, the files come back.
    pub list_problem: Option<SyncError>,
    /// `None` if there is no way back.
    pub undo: Option<Undo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    /// So many bytes are in the Trash. They are only free after it is emptied.
    InTrash(u64),
    /// So many bytes less are in the folder of Ollama.
    Freed(u64),
}

/// Everything that is needed to take a deletion back
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undo {
    taken: Taken,
    list: Option<FormerList>,
}

impl Undo {
    /// Where the files are in the Trash
    pub fn places(&self) -> impl Iterator<Item = &Path> {
        self.taken.places()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FormerList {
    places: Vec<Place>,
    text: FormerText,
    selection: Option<Selection>,
}

/// The last used model, if the deletion has chosen another one
#[derive(Debug, Clone, PartialEq, Eq)]
struct Selection {
    before: Vec<u8>,
    after: Written,
}

/// A file as it was after the deletion. Different if somebody has written it since, also with the same
/// content: `llm-start` does that.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Written {
    content: Vec<u8>,
    changed: Option<SystemTime>,
}

impl Written {
    fn read(path: &Path) -> Option<Self> {
        let changed = fs::metadata(path).and_then(|file: Metadata| file.modified());
        Some(Self {
            content: fs::read(path).ok()?,
            changed: changed.ok(),
        })
    }
}

/// Why a deletion has not happened
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{why}")]
pub struct Failure {
    pub why: Why,
    /// Places in the Trash of files that could not be put back. Usually empty
    pub stuck: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Why {
    /// Another start, stop or change is not finished yet.
    #[error("another start, stop or change is not finished yet")]
    Busy,
    /// Below the model folder, no links are followed.
    #[error("{} is a symbolic link", .0.display())]
    SymbolicLink(PathBuf),
    #[error("cannot move the files into the Trash: {0}")]
    Trash(String),
    #[error("the model list was not changed: {0}")]
    List(SyncError),
    #[error("{0}")]
    Ollama(#[from] OllamaProblem),
    #[error("{0}")]
    System(String),
}

impl<W: Into<Why>> From<W> for Failure {
    fn from(why: W) -> Self {
        Self {
            why: why.into(),
            stuck: Vec::new(),
        }
    }
}

impl From<SyncError> for Why {
    fn from(error: SyncError) -> Self {
        match error {
            SyncError::Busy => Self::Busy,
            error => Self::List(error),
        }
    }
}

/// Why a deletion was not taken back
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UndoError {
    #[error("another start, stop or change is not finished yet")]
    Busy,
    /// Nothing was changed: the Trash was emptied, or somebody has taken something out of it.
    #[error("the files are not in the Trash any more")]
    Gone,
    /// Nothing was changed.
    #[error("there is something at {} again", .0.display())]
    Taken(PathBuf),
    /// Nothing was changed.
    #[error("there is another entry with the key \"{0}\"")]
    KeyTaken(String),
    /// The files are back, their entries are not.
    #[error("the files are back, but not their entries: {0}")]
    List(SyncError),
    /// `stuck` are the places of files that are neither here nor there. Usually empty: everything is in
    /// the Trash again.
    #[error("cannot move the files back: {message}")]
    Files {
        message: String,
        stuck: Vec<PathBuf>,
    },
}

/// What came back
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undone {
    pub terminal: Option<Terminal>,
}

impl Remover {
    pub fn new(control: Control, trash: Trash, running: Running, timing: Timing) -> Self {
        Self {
            control,
            trash,
            running,
            timing,
        }
    }

    pub fn paths(&self) -> &Paths {
        self.control.paths()
    }

    /// What a deletion would do at this moment, with everything that speaks against it. `None` if
    /// there is nothing to delete. Changes nothing.
    pub fn plan(&self, target: &Target) -> Option<Plan> {
        let mut scan = scan(self.paths());
        self.control.name_models(&mut scan.models);
        // A model that LM Studio is just loading is in no list, but whoever loads it has the lock.
        let lock = zsh_sync::lock(self.paths());
        let mut plan = self.check(target, &scan)?;
        if lock.is_err() {
            plan.obstacles.push(Obstacle::Busy);
        }
        // Only asked, not held: until the user has answered, a test may start.
        if self.control.lock_trial().is_err() {
            plan.obstacles.push(Obstacle::Test);
        }
        Some(plan)
    }

    /// Without the two locks
    fn check(&self, target: &Target, scan: &Scan) -> Option<Plan> {
        let list = Registry::load(self.paths());
        let empty = Registry::default();
        let registry = match &list {
            Ok(Some(registry)) => registry,
            _ => &empty,
        };
        let entries: Vec<_> = registry.entries.iter().collect();
        let mut plan = outline(
            target,
            self.paths(),
            scan,
            &entries,
            registry.default_key.as_deref(),
        )?;
        match &list {
            // Nobody knows which entries need the files.
            Err(error) => plan.obstacles.push(Obstacle::NoList(error.to_string())),
            Ok(None) if self.paths().zsh_list().exists() => {
                let error = io::Error::from(io::ErrorKind::NotFound).to_string();
                plan.obstacles.push(Obstacle::NoList(error));
            }
            Ok(_) => {}
        }
        let found = plan::Look {
            control: &self.control,
            running: &self.running,
            scan,
            entries: &entries,
        }
        .obstacles(&plan);
        plan.obstacles.extend(found);
        Some(plan)
    }

    /// Deletes what the user has agreed to. The files go first and the entries last, so nothing in the
    /// list ever names a file that is gone. If something goes wrong in between, the files come back.
    ///
    /// `cancel` only has an effect until the first file is touched.
    pub fn remove(&self, agreed: &Plan, cancel: &Cancel) -> Result<Outcome, Failure> {
        // Held until the end, so no test starts meanwhile.
        let trial = self.control.lock_trial();
        let lock = zsh_sync::lock(self.paths()).map_err(Why::from)?;
        let mut scan = scan(self.paths());
        self.control.name_models(&mut scan.models);
        let mut plan = self.check(&agreed.target, &scan);
        if let (Some(plan), Err(_)) = (&mut plan, &trial) {
            plan.obstacles.push(Obstacle::Test);
        }
        let plan = match plan {
            Some(plan) if plan.is_possible() && plan == *agreed => plan,
            plan => return Ok(Outcome::Changed(plan)),
        };
        if cancel.is_cancelled() {
            return Ok(Outcome::Cancelled);
        }
        match plan.is_final() {
            true => self.delete_in_ollama(plan, &scan, &lock, cancel),
            false => {
                let removed = self.move_to_trash(plan, &lock)?;
                Ok(Outcome::Done(Box::new(removed)))
            }
        }
    }

    fn move_to_trash(&self, plan: Plan, lock: &Lock) -> Result<Removed, Failure> {
        let root = files::open(self.paths())?;
        let occupied = crate::download::occupied(self.paths()).unwrap_or_default();
        let taken = files::take(&root, &self.trash, &plan, &occupied.folders)?;
        let (terminal, list) = match self.remove_entries(&plan, lock) {
            Ok(Some((terminal, list))) => (Some(terminal), Some(list)),
            Ok(None) => (None, None),
            Err(error) => {
                return Err(Failure {
                    why: error.into(),
                    stuck: taken.put_back(&root),
                });
            }
        };
        Ok(Removed {
            space: Space::InTrash(plan.size_bytes()),
            plan,
            terminal,
            list_problem: None,
            undo: Some(Undo { taken, list }),
        })
    }

    fn delete_in_ollama(
        &self,
        plan: Plan,
        scan: &Scan,
        lock: &Lock,
        cancel: &Cancel,
    ) -> Result<Outcome, Failure> {
        let root = &self.paths().ollama_models;
        let size = || {
            let mut scan = Scan::default();
            ollama_files::scan(root, &mut scan);
            scan.total_bytes
        };
        let before = size();
        let model = scan.models.iter().find(|model| plan.is_of(model));
        // The plan was made from the same scan, so there is one.
        let Some(model) = model else {
            return Ok(Outcome::Changed(None));
        };
        let port = self.control.ollama_port();
        if !ollama::delete(self.paths(), port, model, self.timing, cancel)? {
            return Ok(Outcome::Cancelled);
        }
        let (terminal, list_problem) = match self.remove_entries(&plan, lock) {
            Ok(done) => (done.map(|(terminal, _)| terminal), None),
            Err(error) => (None, Some(error)),
        };
        Ok(Outcome::Done(Box::new(Removed {
            // Measured, because files that another model needs are still there.
            space: Space::Freed(before.saturating_sub(size())),
            plan,
            terminal,
            list_problem,
            undo: None,
        })))
    }

    /// All in one change, so the list of the terminal commands is only written once.
    fn remove_entries(
        &self,
        plan: &Plan,
        lock: &Lock,
    ) -> Result<Option<(Terminal, FormerList)>, SyncError> {
        if plan.entries.is_empty() {
            return Ok(None);
        }
        let paths = self.paths();
        let unreadable = |error: io::Error| SyncError::List(error.to_string());
        let text = || fs::read(paths.models_file()).map_err(unreadable);
        let list = Registry::load(paths).map_err(SyncError::from)?;
        let list = list.unwrap_or_default().entries;
        let places = plan.entries.iter().filter_map(|entry| {
            let index = list.iter().position(|other| other == entry)?;
            Some(Place {
                entry: entry.clone(),
                index,
                behind: (index.checked_sub(1)).map(|index| list[index].key.clone()),
            })
        });
        let places: Vec<Place> = places.collect();
        let before = text()?;
        let selected = fs::read(paths.selected_file()).ok();

        let saved = zsh_sync::edit(lock, paths, &Edit::RemoveAll(plan.entries.clone()))?;

        let after = Written::read(&paths.selected_file());
        let selection = selected.zip(after);
        let selection = selection.filter(|(before, after)| *before != after.content);
        let list = FormerList {
            places,
            text: FormerText {
                before,
                // If it cannot be read, the entries come back without the comments around them.
                after: text().unwrap_or_default(),
            },
            selection: selection.map(|(before, after)| Selection { before, after }),
        };
        Ok(Some((saved.terminal, list)))
    }

    /// Takes a deletion back: first the files, then their entries. Everything that could speak against
    /// it is checked before, so usually either everything comes back or nothing changes.
    pub fn undo(&self, undo: &Undo) -> Result<Undone, UndoError> {
        let paths = self.paths();
        let lock = match zsh_sync::lock(paths) {
            Ok(lock) => lock,
            Err(SyncError::Busy) => return Err(UndoError::Busy),
            Err(error) => return Err(failed(error.to_string())),
        };
        if let Some(list) = &undo.list {
            let present = Registry::load(paths).map_err(|error| failed(error.to_string()))?;
            let present = present.unwrap_or_default();
            let mut keys = list.places.iter().map(|place| &place.entry.key);
            if let Some(key) = keys.find(|key| present.get(key).is_some()) {
                return Err(UndoError::KeyTaken(key.clone()));
            }
        }
        let root = files::open(paths).map_err(|failure| failed(failure.to_string()))?;
        undo.taken.check(&root)?;
        undo.taken.bring_back(&root)?;
        let Some(list) = &undo.list else {
            return Ok(Undone { terminal: None });
        };
        let edit = Edit::Restore {
            places: list.places.clone(),
            text: list.text.clone(),
        };
        let saved = zsh_sync::edit(&lock, paths, &edit).map_err(UndoError::List)?;
        self.select_again(list);
        Ok(Undone {
            terminal: Some(saved.terminal),
        })
    }

    /// Only if nobody has chosen another model since
    fn select_again(&self, list: &FormerList) {
        let path = self.paths().selected_file();
        if let Some(selection) = &list.selection
            && Written::read(&path).as_ref() == Some(&selection.after)
        {
            // Without it, only the terminal commands start with another model.
            let _ = crate::atomic_file::write(&path, &selection.before);
        }
    }
}

fn failed(message: String) -> UndoError {
    UndoError::Files {
        message,
        stuck: Vec::new(),
    }
}
