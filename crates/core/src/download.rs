//! Downloads models so that no break costs much: a lost connection, a link that has expired, the end
//! of the app or a Mac without power.
//!
//! Every file is loaded as `<name>.part` in blocks. A block counts as soon as its content is on the
//! disk and noted in `downloads.toml`, so at most one block for each connection is loaded again. A
//! pause also notes the unfinished blocks and costs nothing.
//! **A file only gets its final name when all files of the model are complete and have the checksum
//! that Hugging Face has announced, and never in place of something that is there already.**
//!
//! Everything runs on one thread of its own, which does not need the window. It only starts what
//! the user has asked for since the start of the app: whatever was not finished before is paused.
//!
//! Nothing here writes a log. The texts of the errors do not name the model, their fields do.

use std::any::Any;
use std::collections::HashSet;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;

use crate::control;
use crate::disk;
use crate::hugging_face::{Hit, HuggingFace, HuggingFaceError, RepoId, Version};
use crate::mac;
use crate::model::Format;
use crate::paths::Paths;

mod check;
mod job;
mod journal;
pub(crate) mod place;
mod queue;
#[cfg(test)]
mod tests;
mod transfer;

pub use journal::JournalError;

use journal::{Journal, Stage};
use queue::{Engine, Message};

/// How long the app waits for the last write when it quits. The list on the disk is right at every
/// moment, so nothing happens if this is not enough.
const END_TIMEOUT: Duration = Duration::from_secs(3);
/// A timer that stands still while the Mac sleeps must not run for long.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// The number of a download in the list. It is not used again while the app runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub u64);

/// Where a download that is not finished puts something, below the model folder and in lower case
#[derive(Debug, Default)]
pub(crate) struct Occupied {
    /// With the names that the files have until the end
    pub files: HashSet<String>,
    pub folders: HashSet<String>,
}

/// Of all downloads in the list, also of those that are paused or that another copy of the app runs
pub(crate) fn occupied(paths: &Paths) -> Result<Occupied, JournalError> {
    let mut occupied = Occupied::default();
    for entry in Journal::load(&paths.downloads_file())?.entries {
        if entry.stage == Stage::Done {
            continue;
        }
        let folders = entry.all_folders().into_iter();
        occupied
            .folders
            .extend(folders.map(|folder| folder.to_lowercase()));
        for file in &entry.files {
            let path = entry.place(file).path().to_lowercase();
            occupied.files.insert(place::part_name(&path));
            occupied.files.insert(path);
        }
    }
    Ok(occupied)
}

/// What is to be downloaded
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    pub repo: RepoId,
    /// The state of the repository. It stays the same, also if there is a new one in the meantime.
    pub sha: String,
    pub format: Format,
    pub version: Version,
}

impl Order {
    pub fn new(hit: &Hit, version: &Version) -> Self {
        Self {
            repo: hit.repo.clone(),
            sha: hit.sha.clone(),
            format: hit.format,
            version: version.clone(),
        }
    }
}

/// Why something is not downloaded. The texts do not name the model, so they can be in a log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// Only what waiting does not help against: the files are gone, need an account, or the answer
    /// makes no sense.
    #[error(transparent)]
    HuggingFace(#[from] HuggingFaceError),
    /// Path in the repository
    #[error("a file has another size than announced")]
    OtherSize(String),
    /// Path in the repository. What was loaded of this file is deleted; the next try loads it again
    /// and keeps the other files.
    #[error("a file has the wrong checksum")]
    WrongChecksum(String),
    /// There is a file with the name of a new one, but with another content. Usually it is an older
    /// or newer state of the same version ([`crate::hugging_face::Installed::OtherState`]).
    #[error("another file with the same name is there already")]
    OtherContent(PathBuf),
    /// The `.part` file of another program, or one that the app does not know any more
    #[error("an unfinished file that does not belong to this download is there already")]
    ForeignPart(PathBuf),
    /// Below the model folder, no links are followed.
    #[error("a folder is a symbolic link")]
    SymbolicLink(PathBuf),
    /// Perhaps its disk is not connected.
    #[error("the model folder does not exist")]
    NoFolder(PathBuf),
    /// macOS cannot rename a file on this disk without the danger of replacing another one.
    #[error("this kind of disk is not supported")]
    UnsuitableDisk,
    #[error("not enough space on the disk: {free} bytes free, {needed} bytes needed")]
    DiskFull {
        /// For all downloads that run or wait, and with some room for macOS
        needed: u64,
        free: u64,
    },
    #[error("the files are part of another download in the list")]
    AlreadyListed(Id),
    /// Cannot be downloaded, for example because a file has no checksum
    #[error("the download is not possible: {0}")]
    NotPossible(String),
    #[error("{0}")]
    System(String),
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            // The queue adds the numbers.
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
                Self::DiskFull { needed: 0, free: 0 }
            }
            _ => Self::System(error.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// For its turn
    Waiting,
    Loading,
    /// It goes on by itself. Says what the last try has shown: offline, too many requests, or a
    /// problem of Hugging Face
    NoConnection(HuggingFaceError),
    Checking {
        /// Of [`Download::size_bytes`]
        checked_bytes: u64,
    },
    /// By the user, by the end of the app, or because the disk is full ([`Problem::DiskFull`])
    Paused(Option<Problem>),
    Done,
    /// Nothing was deleted, except after a wrong checksum. It can be continued like a pause.
    Failed(Problem),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub id: Id,
    pub repo: RepoId,
    pub format: Format,
    /// Like [`Version::name`]
    pub name: String,
    pub quantization: Option<String>,
    /// [`crate::model::Model::id`] of the model, which the scanner also gives to an unfinished one.
    /// Compare it without upper and lower case: a folder can exist in another spelling.
    pub model_id: String,
    pub size_bytes: u64,
    /// Becomes less if the app or the Mac ends without warning, because unfinished blocks are loaded
    /// again: up to 64 MB. A pause keeps everything.
    pub loaded_bytes: u64,
    pub phase: Phase,
    /// The average of the last 30 seconds, 0 without a connection. `None` if nothing is loaded, or
    /// until enough is known
    pub bytes_per_second: Option<u64>,
    /// `None` if nobody can tell
    pub time_left: Option<Duration>,
    /// See [`Downloads::settle`]
    pub is_settled: bool,
}

/// Everything that the window shows, in the order of the queue
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub downloads: Vec<Download>,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// If nothing arrives for this long, the connection counts as broken.
    pub silence: Duration,
    /// Before the second try. The wait doubles each time, up to `longest_wait`.
    pub first_wait: Duration,
    pub longest_wait: Duration,
    /// Links are valid for one hour. A new one is taken some time before.
    pub link_age: Duration,
    pub connections: usize,
    /// Of a new download
    pub block_bytes: u64,
    /// Has to be free in addition to the size of the downloads, because macOS needs room for swap.
    pub reserve_bytes: u64,
    /// How often the state changes at most while something is loaded
    pub tell_every: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            silence: Duration::from_secs(30),
            first_wait: Duration::from_secs(1),
            longest_wait: Duration::from_secs(60),
            link_age: Duration::from_secs(50 * 60),
            connections: 4,
            block_bytes: 16 << 20,
            reserve_bytes: 10_000_000_000,
            tell_every: Duration::from_millis(300),
        }
    }
}

type FreeBytes = dyn Fn(&Path) -> io::Result<u64> + Send;
type Write = dyn Fn(&File, &[u8], u64) -> io::Result<()> + Send;

/// What the downloads need from this Mac. Tests use something else.
struct Mac {
    now: Box<dyn Fn() -> SystemTime + Send>,
    free_bytes: Box<FreeBytes>,
    write: Box<Write>,
    /// Until the result is dropped
    stay_awake: Box<dyn Fn() -> Box<dyn Any> + Send>,
}

impl Mac {
    fn real() -> Self {
        Self {
            now: Box::new(SystemTime::now),
            free_bytes: Box::new(disk::free_at),
            write: Box::new(|file, bytes, position| file.write_all_at(bytes, position)),
            stay_awake: Box::new(|| mac::stay_awake("a download is running")),
        }
    }

    fn start_clock(&self) -> Since {
        Since {
            wall: (self.now)(),
            awake: Instant::now(),
        }
    }

    /// Also counts the time in which the Mac was asleep, which [`Instant`] does not do.
    fn passed(&self, since: &Since) -> Duration {
        let wall = (self.now)().duration_since(since.wall);
        wall.unwrap_or_default().max(since.awake.elapsed())
    }

    /// Somebody has put the clock back, so nobody knows how long the Mac was asleep.
    fn was_put_back(&self, since: &Since) -> bool {
        // Small corrections are normal.
        let tolerance = Duration::from_secs(5);
        let wall = (self.now)().duration_since(since.wall);
        wall.map_or(true, |wall| wall + tolerance < since.awake.elapsed())
    }
}

#[derive(Debug, Clone, Copy)]
struct Since {
    wall: SystemTime,
    awake: Instant,
}

struct Setup {
    models: PathBuf,
    hugging_face: HuggingFace,
    options: Options,
    mac: Mac,
    /// Used before any other link, for the test with a real one that has expired
    #[cfg(test)]
    first_link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    /// Its downloads go on there. This copy can try again later.
    #[error("another copy of the app takes care of the downloads")]
    Busy,
    /// Nothing was changed or deleted, and nothing can be downloaded until somebody has looked at
    /// the file.
    #[error(transparent)]
    Journal(#[from] JournalError),
    #[error("{0}")]
    System(String),
}

/// The queue. When it is dropped, everything ends within about a second and can be continued.
pub struct Downloads {
    messages: UnboundedSender<Message>,
    state: watch::Receiver<State>,
    /// Closed as soon as the thread has ended
    end: Mutex<Receiver<()>>,
}

impl Downloads {
    /// Reads the list and starts the thread, but loads nothing. `hugging_face` and `options` are only
    /// different in tests.
    pub fn open(
        paths: &Paths,
        hugging_face: HuggingFace,
        options: Options,
    ) -> Result<Self, OpenError> {
        let setup = Setup {
            models: paths.lmstudio_models.clone(),
            hugging_face,
            options,
            mac: Mac::real(),
            #[cfg(test)]
            first_link: None,
        };
        Self::start(paths, setup)
    }

    fn start(paths: &Paths, setup: Setup) -> Result<Self, OpenError> {
        let system = |error: io::Error| OpenError::System(error.to_string());
        let lock = control::lock_file(&paths.downloads_lock()).map_err(system)?;
        let lock = lock.ok_or(OpenError::Busy)?;
        let journal = journal::Journal::load(&paths.downloads_file())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(system)?;
        let (messages, inbox) = tokio::sync::mpsc::unbounded_channel();
        let (sender, state) = watch::channel(queue::first_state(&journal));
        let (running, end) = channel();
        let own = messages.clone();
        let engine = move || {
            let engine = Engine::new(setup, journal, own, inbox, sender);
            tokio::task::LocalSet::new().block_on(&runtime, engine.run());
            // Looking up a name can take long without a network and cannot be interrupted.
            runtime.shutdown_background();
            drop(lock);
            drop(running);
        };
        let thread = thread::Builder::new().name("downloads".to_owned());
        thread.spawn(engine).map_err(system)?;
        Ok(Self {
            messages,
            state,
            end: Mutex::new(end),
        })
    }

    /// The state now and each time it changes, a few times per second at most
    pub fn watch(&self) -> watch::Receiver<State> {
        self.state.clone()
    }

    /// Puts it at the end of the queue. It starts as soon as nothing else is loading.
    ///
    /// Compares sizes and names, so an older state of the same version is an error at once
    /// ([`Problem::OtherContent`]). Reads the disk, so call it in `spawn_blocking`.
    pub fn add(&self, order: Order) -> Result<Id, Problem> {
        self.ask(|reply| Message::Add(Box::new(order), reply))
    }

    /// Continues a download that is paused or has failed, when it is its turn. Reads the disk too.
    pub fn resume(&self, id: Id) -> Result<(), Problem> {
        self.ask(|reply| Message::Resume(id, reply))
    }

    /// Keeps what is loaded.
    pub fn pause(&self, id: Id) {
        let _ = self.messages.send(Message::Pause(id));
    }

    /// Deletes what was loaded and removes the download from the list. If something cannot be
    /// deleted, it stays there as failed. A finished one only disappears from the list.
    pub fn cancel(&self, id: Id) {
        let _ = self.messages.send(Message::Cancel(id));
    }

    /// Notes that everything that follows a finished download is done, such as its entry in the
    /// model list. This stays noted, so it happens once: also if the app has ended in between, and
    /// also if the user deletes the entry later.
    pub fn settle(&self, id: Id) {
        let _ = self.messages.send(Message::Settle(id));
    }

    /// Notes how far everything is and ends it. For the end of the app, which may not drop this:
    /// macOS can end the process before. Never takes longer than [`END_TIMEOUT`].
    pub fn end(&self) {
        let _ = self.messages.send(Message::Quit);
        let end = self.end.lock().unwrap_or_else(PoisonError::into_inner);
        // Nothing is ever sent. It ends when the thread does.
        let _ = end.recv_timeout(END_TIMEOUT);
    }

    fn ask<T>(
        &self,
        message: impl FnOnce(std::sync::mpsc::Sender<Result<T, Problem>>) -> Message,
    ) -> Result<T, Problem> {
        let (reply, answer) = channel();
        let ended = || Problem::System("the downloads have ended".to_owned());
        self.messages.send(message(reply)).map_err(|_| ended())?;
        answer.recv().map_err(|_| ended())?
    }
}

impl Drop for Downloads {
    fn drop(&mut self) {
        self.end();
    }
}
