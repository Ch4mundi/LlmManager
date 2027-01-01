//! The one place that knows every program that can hold a model: llama-server, LM Studio, Splash and
//! Ollama.
//!
//! Two large models do not fit into the memory of this Mac, so every start and stop goes through
//! [`Control`]. Whatever the app or `llm-start` has loaded is replaced by the next start. Everything
//! else belongs to somebody else and is only unloaded after the user has agreed, see [`Occupant`].
//!
//! Everything here starts programs or waits, so call it in `spawn_blocking`.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::http::{self, Answer};
use crate::llama_server::{self, LlamaServer, Running, Stopped};
use crate::lm_studio::{self, Instance, LmStudio, Wanted};
use crate::lm_studio_names;
use crate::memory::Estimate;
use crate::model::Model;
use crate::paths::Paths;
use crate::registry::{Edit, Entry, Registry, Runner};
use crate::splash::{self, Holder, Splash};
use crate::system::{self, Leaving, Memory, Shortage};
use crate::zsh_sync::{self, Saved, SyncError};

/// Embedding models below this size fit next to a large model.
const MINOR_BYTES: u64 = 2_000_000_000;

/// Why a model does not run. Has no text for the user, because that depends on the language.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Reason {
    #[error("no LaunchAgent for llama-serve was found")]
    NoAgent,
    #[error("launchd has not loaded the LaunchAgent for llama-serve")]
    AgentNotLoaded,
    /// A program or a file of macOS did not work as expected.
    #[error("{0}")]
    System(String),
    #[error("another start or stop is not finished yet")]
    Busy,
    #[error("this entry does not run in llama.cpp")]
    NotLlamaCpp,

    #[error("{} does not exist", .0.display())]
    FileMissing(PathBuf),
    #[error("the model file is damaged")]
    FileDamaged,
    #[error("the terminal commands cannot use their list: {0}")]
    ListUnreadable(String),
    #[error("the model is not in llm-models.zsh")]
    NotInZshList,
    #[error("llm-models.zsh has other values: {}", .0.join(", "))]
    ListDiffers(Vec<&'static str>),
    #[error("the terminal commands store the selected model in {}", .0.display())]
    OtherStateFile(PathBuf),
    #[error("cannot write the selected model: {0}")]
    NotSelected(String),

    #[error("another program uses the port")]
    PortInUse,
    #[error("not enough memory")]
    OutOfMemory,
    #[error("llama-server does not know the flag {0}")]
    UnknownFlag(String),
    #[error("llama-server does not accept the flag {flag}: {message}")]
    BadFlag { flag: String, message: String },
    #[error("this version of llama.cpp does not know the architecture {0}")]
    UnknownArchitecture(String),
    #[error("llama-server could not load the model")]
    NotLoaded,
    #[error("llama-server crashed")]
    Crashed,
    #[error("llama-server ended for an unknown reason")]
    Ended,
    #[error("the model was not ready in time")]
    TimedOut,
    #[error("llama-server has loaded {0} instead")]
    WrongModel(String),
    #[error("the server does not stop")]
    NotStopped,

    /// The command line tool of LM Studio
    #[error("{} does not exist", .0.display())]
    LmsMissing(PathBuf),
    #[error("LM Studio or its server could not be started")]
    LmStudioNotStarted,
    /// It does not answer, or not in a way that says what is loaded.
    #[error("LM Studio does not say what is loaded")]
    LmStudioUnclear,
    #[error("LM Studio does not know the model {0}")]
    UnknownToLmStudio(String),
    #[error("LM Studio could not load the model")]
    LmStudioFailed,
    /// Every program that uses the model would get less than the user has chosen.
    #[error("LM Studio has loaded the model with a context of {found} instead of {wanted}")]
    SmallerContext { wanted: u64, found: u64 },
    #[error("LM Studio does not unload the model")]
    NotUnloaded,

    #[error(transparent)]
    Splash(#[from] splash::Problem),
}

/// A reason with what the program has written before it ended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct Failure {
    pub reason: Reason,
    /// The last lines of the log. Empty if the program did not even start
    pub log: Vec<String>,
}

impl<R: Into<Reason>> From<R> for Failure {
    fn from(reason: R) -> Self {
        Self {
            reason: reason.into(),
            log: Vec::new(),
        }
    }
}

/// What a start is doing. Nothing here is an estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The model that was running before gives its memory back.
    StoppingOther,
    /// launchd refuses to start the server again until then.
    Waiting {
        until: Instant,
    },
    /// LM Studio or its server was not running.
    StartingLmStudio,
    /// LM Studio may still finish a load that was cancelled. Until then, another model could end
    /// up in memory together with it.
    LateLoad {
        until: Instant,
    },
    Loading,
    /// The model is loaded, and the server computes something with it before it takes questions. Only
    /// Splash does that.
    WarmingUp {
        done: u64,
        steps: u64,
    },
    /// After an error or a cancellation: nothing may be left running.
    CleaningUp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ready,
    Stopped,
    Cancelled,
    /// Somebody else started or stopped the server in the meantime, so it was left alone.
    TakenOver,
    /// Nothing was changed: all of this needs the user's yes first.
    Asks(Vec<Occupant>),
}

/// Stops a start that is still running.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Only one start or stop at a time, also if a second copy of the app is open. macOS frees
/// the lock when the program ends, however it ends.
pub(crate) fn lock(paths: &Paths) -> Result<Lock, Failure> {
    let path = paths.control_lock();
    match lock_file(&path) {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => Err(Reason::Busy.into()),
        Err(error) => Err(Reason::System(format!("{}: {error}", path.display())).into()),
    }
}

/// `None` if somebody else has it. Creates the file and its folder if they are missing.
pub(crate) fn lock_file(path: &Path) -> io::Result<Option<Lock>> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Lock(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

pub(crate) struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        // Closing the file is not enough: a program that another thread starts at this moment
        // has a copy of it for some milliseconds, and the next start would be refused. If this
        // fails, closing still frees the lock a little later.
        let _ = self.0.unlock();
    }
}

impl Lock {
    /// For a program that has to finish before the next start, even if this app ends before it:
    /// as long as it has the file open, the lock is taken.
    fn for_child(&self) -> io::Result<Stdio> {
        self.0.try_clone().map(Stdio::from)
    }

    fn set_late(&mut self, late: Option<&Late>) -> io::Result<()> {
        self.0.set_len(0)?;
        self.0.rewind()?;
        match late {
            Some(late) => write!(self.0, "{} {}", late.until, late.identifier),
            None => Ok(()),
        }
    }
}

/// A load that was cancelled, but that LM Studio may finish nevertheless.
///
/// It is stored in the lock file, so it also counts for a second copy of the app and after a
/// restart. Without the lock it may only be read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Late {
    /// Milliseconds since 1970
    until: u64,
    identifier: String,
}

impl Late {
    fn read(paths: &Paths) -> Option<Self> {
        let text = fs::read_to_string(paths.control_lock()).ok()?;
        let (until, identifier) = text.split_once(' ')?;
        Some(Self {
            until: until.parse().ok()?,
            identifier: identifier.to_owned(),
        })
    }

    fn time_left(&self) -> Duration {
        Duration::from_millis(self.until.saturating_sub(now()))
    }
}

/// Milliseconds since 1970
fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_millis() as u64)
}

/// A model in the memory of Ollama
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InOllama {
    pub name: String,
    pub size_bytes: Option<u64>,
    pub is_embedding: bool,
}

impl InOllama {
    /// Fits next to a large model.
    pub fn is_minor(&self) -> bool {
        is_minor(self.is_embedding, self.size_bytes)
    }
}

/// Something that takes memory and that neither the app nor `llm-start` has started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Occupant {
    /// Loaded by the user or by a request to LM Studio. A start unloads it after a yes.
    LmStudio(Instance),
    /// Never stopped by the app. A yes means to start in spite of it.
    Ollama(InOllama),
    /// Started in the terminal, on whatever port. A start ends it after a yes.
    Splash(Holder),
    /// Another program on the port of llama-server, maybe with a model. Never stopped either.
    OtherProgram,
    /// The program runs, but it does not say what is loaded.
    Unclear(Program),
    /// All open apps together: they use so much that the model has no room right now. A yes means
    /// to start in spite of it.
    OtherApps(Shortage),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    LmStudio,
    Ollama,
    Splash,
}

impl Program {
    /// The same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Self::LmStudio => "LM Studio",
            Self::Ollama => "Ollama",
            Self::Splash => "Splash",
        }
    }
}

impl Occupant {
    /// A yes counts for this occupant, also if a detail such as the size has changed.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::LmStudio(one), Self::LmStudio(other)) => {
                one.identifier == other.identifier && one.key == other.key
            }
            (Self::Ollama(one), Self::Ollama(other)) => one.name == other.name,
            // Is a little different at every look.
            (Self::OtherApps(_), Self::OtherApps(_)) => true,
            _ => self == other,
        }
    }
}

/// What LM Studio and Ollama have loaded
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Others {
    pub lm_studio: lm_studio::State,
    /// `None` if Ollama runs but does not say it. Empty if it does not run.
    pub ollama: Option<Vec<InOllama>>,
}

impl Others {
    fn occupants(&self) -> Vec<Occupant> {
        let mut occupants = Vec::new();
        match &self.lm_studio {
            lm_studio::State::Closed => {}
            lm_studio::State::Silent | lm_studio::State::Unclear => {
                occupants.push(Occupant::Unclear(Program::LmStudio));
            }
            lm_studio::State::Running { loaded, .. } => {
                let is_foreign = |instance: &&Instance| !instance.is_own() && !instance.is_minor();
                // Without a name, nobody but LM Studio itself can unload it.
                let (known, nameless): (Vec<_>, Vec<_>) = loaded
                    .iter()
                    .filter(is_foreign)
                    .partition(|instance| instance.identifier.is_some());
                occupants.extend(known.into_iter().cloned().map(Occupant::LmStudio));
                if !nameless.is_empty() {
                    occupants.push(Occupant::Unclear(Program::LmStudio));
                }
            }
        }
        match &self.ollama {
            None => occupants.push(Occupant::Unclear(Program::Ollama)),
            Some(loaded) => occupants.extend(
                loaded
                    .iter()
                    .filter(|model| !model.is_minor())
                    .cloned()
                    .map(Occupant::Ollama),
            ),
        }
        occupants
    }
}

/// A small embedding model does not get in the way of a large one. Without a size, nobody knows.
pub(crate) fn is_minor(is_embedding: bool, size_bytes: Option<u64>) -> bool {
    is_embedding && size_bytes.is_some_and(|bytes| bytes < MINOR_BYTES)
}

/// Everything that can hold a model, at one moment
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub llama: Result<llama_server::Status, Failure>,
    pub splash: Result<splash::Status, Failure>,
    pub others: Others,
}

/// Every Splash that the app has not started. One that does not say who it is cannot be ended.
fn foreign_splash(status: &splash::Status) -> Vec<Occupant> {
    let others = status.others.iter().cloned();
    let occupants = others.map(|other| match other.pid {
        Some(_) => Occupant::Splash(other),
        None => Occupant::Unclear(Program::Splash),
    });
    occupants.collect()
}

impl Status {
    /// What a start with this runner must neither touch nor ignore without the user's yes.
    pub fn occupants(&self, runner: &Runner) -> Vec<Occupant> {
        let mut occupants = self.others.occupants();
        if let Ok(splash) = &self.splash {
            occupants.extend(foreign_splash(splash));
        }
        if matches!(runner, Runner::LmStudio { .. })
            && !matches!(self.others.lm_studio, lm_studio::State::Running { .. })
        {
            // No question: the start itself fails and says why.
            occupants.retain(|occupant| *occupant != Occupant::Unclear(Program::LmStudio));
        }
        // llama-server could not start at all on a port that is taken.
        if !matches!(runner, Runner::LlamaCpp { .. }) {
            let is_other =
                |status: &llama_server::Status| status.state == llama_server::State::Other;
            if self.llama.as_ref().is_ok_and(is_other) {
                occupants.push(Occupant::OtherProgram);
            }
        }
        occupants
    }

    /// What a start ends before it loads the new model, after a yes to all [`Self::occupants`].
    pub fn leaving(&self) -> Leaving {
        let is_ended = |status: &llama_server::Status| {
            status.pid.is_some() && status.state != llama_server::State::Other
        };
        // Also right if Splash has put its model aside: then nothing of it is wired.
        let is_splash_ended = |status: &splash::Status| {
            status.pid.is_some() || status.others.iter().any(|other| other.pid.is_some())
        };
        let mut leaving = Leaving {
            server: self.llama.as_ref().is_ok_and(is_ended)
                || self.splash.as_ref().is_ok_and(is_splash_ended),
            ..Leaving::default()
        };
        if let lm_studio::State::Running { loaded, .. } = &self.others.lm_studio {
            for instance in loaded {
                let bytes = instance.size_bytes.unwrap_or(0);
                // The same choice as in `unload_all`
                if instance.is_minor() || instance.identifier.is_none() {
                    leaving.staying += bytes;
                } else {
                    leaving.lm_studio += bytes;
                }
            }
        }
        let in_ollama = self.others.ollama.iter().flatten();
        leaving.staying += in_ollama.filter_map(|model| model.size_bytes).sum::<u64>();
        leaving
    }
}

/// What to start, and what the caller knows about it.
#[derive(Debug, Clone, Copy)]
pub struct Plan<'a> {
    pub entry: &'a Entry,
    /// With the context of the entry. If it is unknown, nobody asks because of the memory.
    pub need: Estimate,
    /// Something else speaks against the model, so the user has to say yes in any case. The result
    /// names everything else that is in the way too, so one question is enough.
    pub asks_first: bool,
}

impl<'a> From<&'a Entry> for Plan<'a> {
    fn from(entry: &'a Entry) -> Self {
        Self {
            entry,
            need: Estimate::UNKNOWN,
            asks_first: false,
        }
    }
}

/// What to stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    LlamaServer,
    /// `agreed`: the user wants to unload it although the app has not loaded it.
    LmStudio {
        instance: Instance,
        agreed: bool,
    },
    /// The one of the app
    Splash,
    /// Started in the terminal. `agreed`: the user wants to end it.
    OtherSplash {
        holder: Holder,
        agreed: bool,
    },
}

/// What [`Control::make_room`] has done in LM Studio and Splash.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Room {
    /// Nothing had to go.
    WasThere,
    Made,
    /// Something has appeared that the user has not agreed to unload.
    Asks(Vec<Occupant>),
}

/// A start, and what is needed to take it back
pub(crate) struct Started {
    pub outcome: Outcome,
    /// `None` if nothing was started, also because the model was there already
    pub undo: Option<Undo>,
}

pub(crate) enum Undo {
    LlamaServer(Running),
    LmStudio { identifier: String, key: String },
    Splash { pid: u32 },
}

impl From<Outcome> for Started {
    fn from(outcome: Outcome) -> Self {
        Self {
            outcome,
            undo: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Control {
    paths: Paths,
    llama: LlamaServer,
    lm_studio: LmStudio,
    splash: Splash,
    ollama_port: u16,
    memory: Memory,
}

impl Control {
    /// Like the programs and ports of the runners, the port of Ollama has no default, so a test
    /// cannot reach the real one. The same with the memory: a test must not depend on open apps.
    pub fn new(
        paths: Paths,
        llama: LlamaServer,
        lm_studio: LmStudio,
        splash: Splash,
        ollama_port: u16,
        memory: Memory,
    ) -> Self {
        #[cfg(test)]
        assert_ne!(ollama_port, 11434, "tests need a port of their own");
        Self {
            paths,
            llama,
            lm_studio,
            splash,
            ollama_port,
            memory,
        }
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn llama_port(&self) -> u16 {
        self.llama.port()
    }

    pub fn lm_studio_port(&self) -> u16 {
        self.lm_studio.port()
    }

    pub(crate) fn ollama_port(&self) -> u16 {
        self.ollama_port
    }

    pub(crate) fn llama(&self) -> &LlamaServer {
        &self.llama
    }

    pub(crate) fn lm_studio(&self) -> &LmStudio {
        &self.lm_studio
    }

    pub(crate) fn splash(&self) -> &Splash {
        &self.splash
    }

    /// Fills in the names of MLX models that only LM Studio knows. Asks LM Studio if it runs, and
    /// never opens it. Without it, the names from the last time count.
    pub fn name_models(&self, models: &mut [Model]) {
        lm_studio_names::give(&self.paths, &self.lm_studio, models);
    }

    /// Changes nothing.
    pub fn status(&self) -> Status {
        Status {
            llama: self.llama_status(),
            splash: self.splash_status(),
            others: self.others(),
        }
    }

    /// Only llama-server. LM Studio and Ollama write every question into their logs, so they
    /// should not be asked every other second.
    pub fn llama_status(&self) -> Result<llama_server::Status, Failure> {
        self.llama.status()
    }

    /// Can be asked as often as llama-server: it reads two small files, and Splash does not log the
    /// question whether it is ready.
    pub fn splash_status(&self) -> Result<splash::Status, Failure> {
        self.splash.status()
    }

    pub fn others(&self) -> Others {
        Others {
            lm_studio: self.lm_studio.status(),
            ollama: self.ollama(),
        }
    }

    /// Never starts Ollama: a closed port means that it does not run.
    pub(crate) fn ollama(&self) -> Option<Vec<InOllama>> {
        match http::get(self.ollama_port, "/api/ps") {
            Ok(Answer::Closed) => Some(Vec::new()),
            Ok(Answer::Status { code: 200, body }) => {
                let models = body["models"].as_array()?;
                models
                    .iter()
                    .map(|model| {
                        let family = model["details"]["family"].as_str().unwrap_or_default();
                        Some(InOllama {
                            name: model["name"].as_str()?.to_owned(),
                            size_bytes: model["size"].as_u64(),
                            // `bert`, `nomic-bert` and so on: the usual embedding models
                            is_embedding: family.contains("bert"),
                        })
                    })
                    .collect()
            }
            _ => None,
        }
    }

    /// Starts the model of the entry and waits until it is ready. Whatever the app or `llm-start`
    /// has loaded before is stopped first, in every program.
    ///
    /// `agreed` is what the user has said yes to. If there is anything else, nothing happens and
    /// the result is [`Outcome::Asks`]. After an error or a cancellation nothing is left loaded.
    pub fn start<'a>(
        &self,
        plan: impl Into<Plan<'a>>,
        agreed: &[Occupant],
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Outcome, Failure> {
        self.start_to_undo(plan.into(), agreed, cancel, progress)
            .map(|started| started.outcome)
    }

    /// The same for a start that will be taken back.
    pub(crate) fn start_to_undo(
        &self,
        plan: Plan,
        agreed: &[Occupant],
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Started, Failure> {
        self.start_or_restart(plan, false, agreed, cancel, progress)
    }

    /// Stops the model of a start, and selects the one that was selected before. What somebody else
    /// has started or stopped in the meantime stays as it is, and nothing is started again.
    pub(crate) fn take_back(&self, undo: &Undo) -> Result<(), Failure> {
        let _lock = loop {
            match self.lock() {
                // Most likely a second copy of the app. When it is done, the model may be gone.
                Err(failure) if failure.reason == Reason::Busy => {
                    thread::sleep(self.lm_studio.timing().poll);
                }
                result => break result?,
            }
        };
        match undo {
            Undo::LlamaServer(running) => self.llama.take_back(running),
            Undo::LmStudio { identifier, key } => match self.lm_studio.find(identifier) {
                Some(instance) if instance.key.as_ref() == Some(key) => {
                    self.lm_studio.unload(&instance)
                }
                _ => Ok(()),
            },
            Undo::Splash { pid } => self.splash.take_back(*pid),
        }
    }

    /// The same, but also if the model already runs: after a change of its settings.
    pub fn restart<'a>(
        &self,
        plan: impl Into<Plan<'a>>,
        agreed: &[Occupant],
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Outcome, Failure> {
        self.start_or_restart(plan.into(), true, agreed, cancel, progress)
            .map(|started| started.outcome)
    }

    fn start_or_restart(
        &self,
        plan: Plan,
        again: bool,
        agreed: &[Occupant],
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Started, Failure> {
        let mut lock = self.lock()?;
        let entry = plan.entry;
        match &entry.runner {
            Runner::LlamaCpp { .. } => {
                self.start_llama(&mut lock, plan, again, agreed, cancel, progress)
            }
            // LM Studio says with which settings a model is loaded, so there is nothing to force.
            Runner::LmStudio { lms_key } => {
                let identifier = entry.model_name();
                let wanted = Wanted {
                    key: lms_key,
                    identifier: &identifier,
                    context: entry.context,
                };
                self.start_lm_studio(&mut lock, plan, wanted, agreed, cancel, progress)
            }
            Runner::Splash { .. } => {
                self.start_splash(&mut lock, plan, again, agreed, cancel, progress)
            }
        }
    }

    fn start_llama(
        &self,
        lock: &mut Lock,
        plan: Plan,
        again: bool,
        agreed: &[Occupant],
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Started, Failure> {
        // Everything that can be checked comes first, while the old model is still running.
        let entry = plan.entry;
        let Some(llama) = self.llama.check(entry, again)? else {
            return Ok(Outcome::Ready.into());
        };
        let status = Status {
            llama: Ok(llama),
            splash: Ok(self.splash.status()?),
            others: self.others(),
        };
        if let Some(outcome) = self.not_agreed(&status, plan, agreed) {
            return Ok(outcome.into());
        }
        if self.wait_for_late_load(lock, cancel, progress)? {
            return Ok(Outcome::Cancelled.into());
        }
        match self.make_room(agreed, progress)? {
            Room::Asks(occupants) => return Ok(Outcome::Asks(occupants).into()),
            Room::Made => self.wait_for_memory(),
            Room::WasThere => {}
        }
        if cancel.is_cancelled() {
            return Ok(Outcome::Cancelled.into());
        }
        let (outcome, running) = self.llama.start_checked(entry, cancel, progress)?;
        Ok(Started {
            outcome,
            undo: running.map(Undo::LlamaServer),
        })
    }

    fn start_lm_studio(
        &self,
        lock: &mut Lock,
        plan: Plan,
        wanted: Wanted,
        agreed: &[Occupant],
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Started, Failure> {
        self.lm_studio.check()?;
        let status = || {
            Ok::<_, Failure>(Status {
                llama: Ok(self.llama.status_or_stopped()?),
                splash: Ok(self.splash.status()?),
                others: self.others(),
            })
        };
        // Asked before LM Studio opens, which takes a while, and again when it says what is loaded.
        let before = status()?;
        if let Some(outcome) = self.not_agreed(&before, plan, agreed) {
            return Ok(outcome.into());
        }
        let has_just_started = before.others.lm_studio == lm_studio::State::Closed;
        if has_just_started {
            progress(Phase::StartingLmStudio);
            if !self.lm_studio.start_server(cancel)? {
                return Ok(Outcome::Cancelled.into());
            }
            // Not the memory again: LM Studio itself needs some of it, and a question that only
            // appears after LM Studio has opened would come too late.
            if let Some(outcome) = self.not_agreed(&status()?, plan.entry.into(), agreed) {
                return Ok(outcome.into());
            }
        }
        let loaded = self.lm_studio.look_up(&wanted, has_just_started, cancel)?;
        let Some(loaded) = loaded else {
            return Ok(Outcome::Cancelled.into());
        };
        if loaded.iter().any(|instance| wanted.is(instance)) {
            return Ok(Outcome::Ready.into());
        }
        if self.wait_for_late_load(lock, cancel, progress)? {
            return Ok(Outcome::Cancelled.into());
        }

        if let Some(outcome) = self.end_everything(agreed, cancel, progress)? {
            return Ok(outcome.into());
        }

        let keeps_lock = lock.for_child().map_err(system)?;
        let loading = self.lm_studio.load(&wanted, keeps_lock, cancel, progress)?;
        if loading.may_appear {
            self.watch_for_late_load(lock, wanted.identifier)?;
        }
        let outcome = loading.result?;
        let undo = (outcome == Outcome::Ready).then(|| Undo::LmStudio {
            identifier: wanted.identifier.to_owned(),
            key: wanted.key.to_owned(),
        });
        Ok(Started { outcome, undo })
    }

    fn start_splash(
        &self,
        lock: &mut Lock,
        plan: Plan,
        again: bool,
        agreed: &[Occupant],
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Started, Failure> {
        // Everything that can be checked comes first, while the old model is still running.
        let entry = plan.entry;
        let Some(splash) = self.splash.check(entry, again)? else {
            return Ok(Outcome::Ready.into());
        };
        let status = Status {
            llama: Ok(self.llama.status_or_stopped()?),
            splash: Ok(splash),
            others: self.others(),
        };
        if let Some(outcome) = self.not_agreed(&status, plan, agreed) {
            return Ok(outcome.into());
        }
        if self.wait_for_late_load(lock, cancel, progress)? {
            return Ok(Outcome::Cancelled.into());
        }
        if let Some(outcome) = self.end_everything(agreed, cancel, progress)? {
            return Ok(outcome.into());
        }
        let (outcome, pid) = self.splash.start_checked(entry, cancel, progress)?;
        Ok(Started {
            outcome,
            undo: pid.map(|pid| Undo::Splash { pid }),
        })
    }

    /// Ends every large model, also in llama-server, for a start in another program. Says why the
    /// start must not go on.
    fn end_everything(
        &self,
        agreed: &[Occupant],
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Option<Outcome>, Failure> {
        let room = self.make_room(agreed, progress)?;
        if let Room::Asks(occupants) = room {
            return Ok(Some(Outcome::Asks(occupants)));
        }
        // Not the state from before: `llm-start` may have been used in the meantime.
        let llama = self.llama.status_or_stopped()?;
        let llama_runs = llama.pid.is_some() || llama.state == llama_server::State::Crashed;
        if llama_runs {
            progress(Phase::StoppingOther);
            if self.llama.end()? == Stopped::Replaced {
                return Ok(Some(Outcome::TakenOver));
            }
        }
        if llama_runs || room == Room::Made {
            self.wait_for_memory();
        }
        Ok(cancel.is_cancelled().then_some(Outcome::Cancelled))
    }

    /// Stops what the window shows. Never stops another program, and nothing in LM Studio or Splash
    /// that the app has not loaded without a yes.
    pub fn stop(&self, target: &Target) -> Result<Outcome, Failure> {
        let _lock = self.lock()?;
        match target {
            Target::LlamaServer => {
                self.llama.end()?;
            }
            Target::LmStudio { instance, agreed } => {
                if !instance.is_own() && !agreed {
                    return Ok(Outcome::Asks(vec![Occupant::LmStudio(instance.clone())]));
                }
                self.lm_studio.unload(instance)?;
            }
            Target::Splash => self.splash.end()?,
            Target::OtherSplash { holder, agreed } => {
                if !agreed {
                    return Ok(Outcome::Asks(vec![Occupant::Splash(holder.clone())]));
                }
                self.splash.end_other(holder)?;
            }
        }
        Ok(Outcome::Stopped)
    }

    /// How long LM Studio may still finish a load that was cancelled. It is only unloaded then if
    /// the app is still there.
    pub fn late_load_left(&self) -> Option<Duration> {
        let left = Late::read(&self.paths)?.time_left();
        // Never longer than usual, also if somebody has changed the clock.
        (!left.is_zero()).then(|| left.min(self.lm_studio.timing().late))
    }

    /// The name in LM Studio of the model that may still appear, see [`Self::late_load_left`].
    pub(crate) fn late_load(&self) -> Option<String> {
        let late = Late::read(&self.paths)?;
        (!late.time_left().is_zero()).then_some(late.identifier)
    }

    /// Changes the model list. A model that runs cannot be removed from it, because then nobody
    /// could say what is running. Everything else changes nothing for a running model until its
    /// next start.
    pub fn edit(&self, edit: &Edit) -> Result<Saved, SyncError> {
        // Not at the same time as a start, which has just compared the lists.
        let lock = zsh_sync::lock(&self.paths)?;
        if let Edit::Remove(entry) = edit
            && self.runs(entry)
        {
            return Err(SyncError::Runs(entry.key.clone()));
        }
        zsh_sync::edit(&lock, &self.paths, edit)
    }

    fn runs(&self, entry: &Entry) -> bool {
        match &entry.runner {
            Runner::LlamaCpp { .. } => {
                let Ok(status) = self.llama.status() else {
                    return false;
                };
                let entries = Registry::load(&self.paths).ok().flatten();
                let entries = entries.map(|registry| registry.entries).unwrap_or_default();
                let may_run = status.pid.is_some() || status.state == llama_server::State::Crashed;
                may_run
                    && status
                        .entry(&entries)
                        .is_some_and(|other| other.key == entry.key)
            }
            Runner::LmStudio { lms_key } => match self.lm_studio.status() {
                lm_studio::State::Running { loaded, .. } => {
                    let name = entry.model_name();
                    // Its name is the former one if the alias was changed since.
                    let is_file =
                        |own: &Instance| own.is_own() && own.key.as_ref() == Some(lms_key);
                    let is_it =
                        |own: &Instance| own.identifier.as_ref() == Some(&name) || is_file(own);
                    loaded.iter().any(is_it)
                }
                _ => false,
            },
            Runner::Splash { .. } => splash::runs(&self.paths, entry),
        }
    }

    /// Ends everything in LM Studio and Splash, but of the models of others only what the user has
    /// agreed to. If there is a new one, nothing is ended.
    fn make_room(&self, agreed: &[Occupant], progress: &dyn Fn(Phase)) -> Result<Room, Failure> {
        let is_agreed = |occupant: &Occupant| agreed.iter().any(|other| other.is_same(occupant));
        let foreign = foreign_splash(&self.splash.status()?);
        if !foreign.iter().all(is_agreed) {
            return Ok(Room::Asks(foreign));
        }
        let mut room = self.unload_all(agreed, progress)?;
        if matches!(room, Room::Asks(_)) {
            return Ok(room);
        }
        // Again, because LM Studio can take a while.
        let status = self.splash.status()?;
        let foreign = foreign_splash(&status);
        if !foreign.iter().all(is_agreed) {
            return Ok(Room::Asks(foreign));
        }
        if status.pid.is_some() || !foreign.is_empty() {
            progress(Phase::StoppingOther);
            room = Room::Made;
        }
        for other in &status.others {
            self.splash.end_other(other)?;
        }
        // Also if it has crashed: launchd still knows it then.
        self.splash.end()?;
        // Something in the terminal can start it again at once. That one would be next to the new model.
        let foreign = foreign_splash(&self.splash.status()?);
        if !foreign.iter().all(is_agreed) {
            return Ok(Room::Asks(foreign));
        }
        Ok(room)
    }

    /// Unloads everything large in LM Studio, but of the models of others only what the user has
    /// agreed to. If there is a new one, nothing is unloaded.
    fn unload_all(&self, agreed: &[Occupant], progress: &dyn Fn(Phase)) -> Result<Room, Failure> {
        let is_agreed = |occupant: &Occupant| agreed.iter().any(|other| other.is_same(occupant));
        let loaded = match self.lm_studio.status() {
            lm_studio::State::Running { loaded, .. } => loaded,
            lm_studio::State::Closed => return Ok(Room::WasThere),
            lm_studio::State::Silent | lm_studio::State::Unclear => {
                let unclear = Occupant::Unclear(Program::LmStudio);
                return Ok(if is_agreed(&unclear) {
                    Room::WasThere
                } else {
                    Room::Asks(vec![unclear])
                });
            }
        };
        // One without a name cannot be unloaded. If the user has agreed, it stays.
        let mut large = loaded;
        large.retain(|instance| !instance.is_minor() && instance.identifier.is_some());
        let foreign = large.iter().filter(|instance| !instance.is_own());
        let foreign: Vec<Occupant> = foreign.cloned().map(Occupant::LmStudio).collect();
        if !foreign.iter().all(is_agreed) {
            return Ok(Room::Asks(foreign));
        }
        if large.is_empty() {
            return Ok(Room::WasThere);
        }
        progress(Phase::StoppingOther);
        for instance in &large {
            self.lm_studio.unload(instance)?;
        }
        Ok(Room::Made)
    }

    /// Everything in the way, if there is something that the user has not agreed to.
    pub(crate) fn not_agreed(
        &self,
        status: &Status,
        plan: Plan,
        agreed: &[Occupant],
    ) -> Option<Outcome> {
        let is_loaded = match &plan.entry.runner {
            Runner::LlamaCpp { .. } | Runner::Splash { .. } => false,
            Runner::LmStudio { lms_key } => {
                let wanted = Wanted {
                    key: lms_key,
                    identifier: &plan.entry.model_name(),
                    context: plan.entry.context,
                };
                match &status.others.lm_studio {
                    lm_studio::State::Running { loaded, .. } => {
                        loaded.iter().any(|instance| wanted.is(instance))
                    }
                    _ => false,
                }
            }
        };
        let mut occupants = status.occupants(&plan.entry.runner);
        // A model that is there already needs no room.
        if !is_loaded {
            let sample = self.memory.sample();
            let room = sample.room_for(plan.need, status.leaving());
            if let system::Room::Short(shortage) = room {
                occupants.push(Occupant::OtherApps(shortage));
            }
        }
        let is_agreed = |occupant: &Occupant| agreed.iter().any(|other| other.is_same(occupant));
        let asks = plan.asks_first && !is_loaded || !occupants.iter().all(is_agreed);
        asks.then_some(Outcome::Asks(occupants))
    }

    /// A program that is gone gives its memory back at once, but LM Studio goes on running. So
    /// this waits as long as the free memory still grows.
    pub(crate) fn wait_for_memory(&self) {
        let timing = self.lm_studio.timing();
        let start = Instant::now();
        let mut before = self.memory.sample().free_percent;
        while start.elapsed() < timing.memory {
            thread::sleep(timing.poll);
            let now = self.memory.sample().free_percent;
            if now <= before {
                return;
            }
            before = now;
        }
    }

    /// Ending `lms` cancels a load, but LM Studio does not confirm it. So this looks for the model
    /// a little longer in the background, and unloads it if it appears.
    fn watch_for_late_load(&self, lock: &mut Lock, identifier: &str) -> Result<(), Failure> {
        let late = Late {
            until: now() + self.lm_studio.timing().late.as_millis() as u64,
            identifier: identifier.to_owned(),
        };
        lock.set_late(Some(&late)).map_err(system)?;
        let control = self.clone();
        thread::spawn(move || {
            while control.is_late(&late) && !late.time_left().is_zero() {
                if control.lm_studio.find(&late.identifier).is_some() {
                    control.unload_in_background(&late);
                }
                thread::sleep(control.lm_studio.timing().poll);
            }
        });
        Ok(())
    }

    fn is_late(&self, late: &Late) -> bool {
        Late::read(&self.paths).as_ref() == Some(late)
    }

    fn unload_in_background(&self, late: &Late) {
        // If it is busy, a start is running, and that takes care of the model itself.
        let Ok(mut lock) = lock(&self.paths) else {
            return;
        };
        // If this fails, or if LM Studio has not answered just now, the next look tries it again.
        // After the last one, the window shows the model with its stop button.
        if self.is_late(late) && matches!(self.unload_late(late), Ok(true)) {
            let _ = lock.set_late(None);
        }
    }

    /// Waits while the app itself unloads a late model in the background. Nobody has clicked for
    /// that, so "busy" would be hard to understand.
    fn lock(&self) -> Result<Lock, Failure> {
        let start = Instant::now();
        loop {
            let late = Late::read(&self.paths);
            let has_late = late.is_some_and(|late| !late.time_left().is_zero());
            match lock(&self.paths) {
                Err(failure)
                    if failure.reason == Reason::Busy
                        && has_late
                        && start.elapsed() < self.lm_studio.timing().late =>
                {
                    thread::sleep(self.lm_studio.timing().poll);
                }
                result => return result,
            }
        }
    }

    /// Whether the model is gone for sure. `false` if it may still appear.
    fn unload_late(&self, late: &Late) -> Result<bool, Failure> {
        match self.lm_studio.find(&late.identifier) {
            Some(instance) => self.lm_studio.unload(&instance).map(|()| true),
            // Nothing can appear any more if LM Studio has quit.
            None => Ok(self.lm_studio.status() == lm_studio::State::Closed),
        }
    }

    /// Without this, a model that appears late would be in memory together with the next one.
    /// Says whether the user has cancelled the wait.
    fn wait_for_late_load(
        &self,
        lock: &mut Lock,
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<bool, Failure> {
        let Some(late) = Late::read(&self.paths) else {
            return Ok(false);
        };
        // Never longer than usual, also if somebody has changed the clock.
        let until = Instant::now() + late.time_left().min(self.lm_studio.timing().late);
        if Instant::now() < until {
            progress(Phase::LateLoad { until });
        }
        while Instant::now() < until {
            if cancel.is_cancelled() {
                return Ok(true);
            }
            if self.unload_late(&late)? {
                break;
            }
            thread::sleep(self.lm_studio.timing().poll);
        }
        lock.set_late(None).map_err(system)?;
        Ok(false)
    }
}

fn system(error: io::Error) -> Reason {
    Reason::System(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Mutex;

    use super::*;
    use crate::fake_launchd::{Journal, Run};
    use crate::fake_lm_studio::{Cancelled, FakeLmStudio, FakeModel, Load, World};
    use crate::fake_splash::FakeSplash;
    use crate::llama_server::tests::Mac;
    use crate::llama_server::{State as Llama, Status as LlamaStatus};
    use crate::lm_studio::Timing;
    use crate::system::{Sample, Usage};

    const GB: u64 = 1_000_000_000;
    const FAST: Timing = Timing {
        poll: Duration::from_millis(5),
        appear: Duration::from_millis(300),
        ready: Duration::from_secs(20),
        server: Duration::from_secs(20),
        unload: Duration::from_secs(20),
        interrupt: Duration::from_secs(5),
        late: Duration::from_secs(1),
        memory: Duration::from_millis(20),
    };
    /// For a load that goes on. On a busy Mac, LM Studio may need more than a second for it.
    const LONG: Timing = Timing {
        late: Duration::from_secs(60),
        ..FAST
    };

    /// A Mac with llama-server and LM Studio. `gemma` and `gpt` are large MLX models, `gguf` can
    /// be used by both runners, and `nomic` is a small embedding model.
    struct Desk {
        mac: Mac,
        studio: FakeLmStudio,
        splash: FakeSplash,
        control: Control,
        /// Of all programs together
        journal: Journal,
        /// Says nothing unless a test wants it to.
        memory: Arc<Mutex<Sample>>,
    }

    fn model(key: &str, format: &'static str, size_bytes: u64, is_embedding: bool) -> FakeModel {
        FakeModel {
            key: key.to_owned(),
            publisher: "maker".to_owned(),
            name: format!("Name of {key}"),
            format,
            size_bytes,
            is_embedding,
            path: String::new(),
            instances: Vec::new(),
        }
    }

    impl Desk {
        fn new() -> Self {
            Self::with_timing(FAST)
        }

        fn with_timing(timing: Timing) -> Self {
            let mac = Mac::new();
            let models = vec![
                model("maker/gemma", "mlx", 15_000_000_000, false),
                model("maker/gpt", "mlx", 12_000_000_000, false),
                model("gguf", "gguf", 9_000_000_000, false),
                model("nomic", "gguf", 84_000_000, true),
            ];
            let studio = FakeLmStudio::install(&mac.paths.home, models);
            let journal = studio.world().journal.clone();
            mac.fake.world().journal = journal.clone();
            let lm_studio = LmStudio::new(studio.lms.clone(), studio.port, timing);
            let server = mac.server.clone();
            let memory: Arc<Mutex<Sample>> = Arc::default();
            let source = Memory::new({
                let memory = memory.clone();
                move || *memory.lock().unwrap()
            });
            let paths = mac.paths.clone();
            let splash =
                FakeSplash::install(&paths.home, &paths.splash_runtime(), &paths.splash_log());
            splash.world().set_journal(journal.clone());
            fs::create_dir_all(paths.splash.parent().unwrap()).unwrap();
            fs::write(&paths.splash, "#!/bin/sh\n").unwrap();
            let server_of_app = Splash::new(
                paths.clone(),
                splash.launchctl.clone(),
                splash.port,
                splash::Timing {
                    poll: Duration::from_millis(5),
                    stop_poll: Duration::from_millis(5),
                    ..splash::Timing::default()
                },
            );
            let control = Control::new(
                paths,
                server,
                lm_studio,
                server_of_app,
                studio.ollama_port,
                source,
            );
            Self {
                splash,
                mac,
                studio,
                control,
                journal,
                memory,
            }
        }

        fn start(&self, entry: &Entry) -> Result<Outcome, Failure> {
            self.start_after(entry, &[])
        }

        fn start_after(&self, entry: &Entry, agreed: &[Occupant]) -> Result<Outcome, Failure> {
            let cancel = Cancel::default();
            self.control.start(entry, agreed, &cancel, &|_| {})
        }

        fn gguf(&self, key: &str) -> Entry {
            self.mac.entry(key).clone()
        }

        /// The file of `big`, but for Splash
        fn in_splash(&self) -> Entry {
            let big = self.gguf("big");
            Entry {
                key: "in-splash".to_owned(),
                runner: Runner::Splash {
                    file: big.runner.file().unwrap().to_owned(),
                },
                alias: "in-splash".to_owned(),
                extra_flags: Vec::new(),
                ..big
            }
        }

        /// What runs, in whatever program
        fn running(&self) -> Vec<String> {
            let llama = self.mac.running();
            let in_splash = self.splash.world().running.is_some();
            let splash = in_splash.then(|| "in-splash".to_owned());
            let all = llama.into_iter().chain(self.loaded()).chain(splash);
            all.collect()
        }

        fn journal(&self) -> Vec<String> {
            self.journal.lock().unwrap().clone()
        }

        fn calls(&self) -> Vec<String> {
            std::mem::take(&mut self.studio.world().calls)
        }

        fn loaded(&self) -> Vec<String> {
            let world = self.studio.world();
            world.loaded().into_iter().map(str::to_owned).collect()
        }

        fn by_user(&self, key: &str, name: &str) {
            self.studio.world().load(key, name, Some(8192));
        }

        /// What a start asks for, if nothing has happened yet.
        fn asks(&self, entry: &Entry) -> Vec<Occupant> {
            let before = (self.loaded(), self.mac.fake.world().pid);
            let outcome = self.start(entry).unwrap();
            assert_eq!(before, (self.loaded(), self.mac.fake.world().pid));
            assert_eq!(self.calls(), [""; 0]);
            match outcome {
                Outcome::Asks(occupants) => occupants,
                other => panic!("{other:?}"),
            }
        }

        fn wait_until(&self, what: impl Fn(&World) -> bool) {
            let start = Instant::now();
            while !what(&self.studio.world()) {
                assert!(start.elapsed() < Duration::from_secs(20));
                thread::sleep(Duration::from_millis(2));
            }
        }

        /// Never two large models at the same time, not even for a moment
        fn assert_one_at_a_time(&self) {
            let mut loaded: Vec<String> = Vec::new();
            for line in self.journal() {
                match line.split_at(2) {
                    ("+ ", name) => loaded.push(name.to_owned()),
                    (_, name) => loaded.retain(|other| other != name),
                }
                assert!(loaded.len() < 2, "{loaded:?} in {:?}", self.journal());
            }
        }
    }

    fn mlx(name: &str, context: u64) -> Entry {
        Entry {
            runner: Runner::LmStudio {
                lms_key: format!("maker/{name}"),
            },
            alias: name.to_owned(),
            context,
            ..crate::registry::tests::entry(name)
        }
    }

    fn names(occupants: &[Occupant]) -> Vec<&str> {
        let names = occupants.iter().map(|occupant| match occupant {
            Occupant::LmStudio(instance) => instance.identifier.as_deref().unwrap(),
            Occupant::Ollama(model) => &model.name,
            Occupant::Splash(_) => "Splash",
            Occupant::OtherProgram => "other",
            Occupant::Unclear(program) => program.name(),
            Occupant::OtherApps(_) => "apps",
        });
        names.collect()
    }

    fn ready() -> Result<Outcome, Failure> {
        Ok(Outcome::Ready)
    }

    /// Needs 9 GB
    fn planned(entry: &Entry) -> Plan<'_> {
        Plan {
            need: Estimate::about(9 * GB),
            ..entry.into()
        }
    }

    fn start_planned(desk: &Desk, plan: Plan, agreed: &[Occupant]) -> Result<Outcome, Failure> {
        desk.control
            .start(plan, agreed, &Cancel::default(), &|_| {})
    }

    /// 24 GB, of which apps use `apps` and everything that is wired `wired`
    fn in_use(desk: &Desk, apps: u64, wired: u64) {
        *desk.memory.lock().unwrap() = Sample {
            usage: Some(Usage {
                free: 24 * GB - apps - wired,
                cached: 0,
                apps,
                wired,
                compressed: 0,
            }),
            ..Sample::default()
        };
    }

    fn apps(missing: u64, apps: u64) -> Occupant {
        Occupant::OtherApps(Shortage { missing, apps })
    }

    #[test]
    fn short_memory_needs_a_yes_before_anything_is_stopped() {
        let desk = Desk::new();
        let (small, big) = (desk.gguf("small"), desk.gguf("big"));
        assert_eq!(desk.start(&small), ready());
        // 2 GB free, 5 GB in apps, and the 5 GB of `small`, which the start gives back: 12 GB
        in_use(&desk, 10 * GB, 8 * GB + GB / 2);
        let need = |need| Plan {
            need: Estimate::about(need * GB),
            ..planned(&big)
        };
        let short = Ok(Outcome::Asks(vec![apps(4 * GB + GB / 2, 10 * GB)]));
        assert_eq!(start_planned(&desk, need(20), &[]), short);
        assert_eq!(desk.journal(), ["+ small"]);
        assert_eq!(desk.mac.running().as_deref(), Some("small"));

        // The amount is another one at every look, but the question is the same.
        let agreed = [apps(GB, GB)];
        assert_eq!(start_planned(&desk, need(20), &agreed), ready());
        assert_eq!(desk.journal(), ["+ small", "- small", "+ big"]);
        // Enough, with some swapping
        assert_eq!(desk.start(&small), ready());
        assert_eq!(start_planned(&desk, need(17), &[]), ready());
    }

    #[test]
    fn one_question_names_everything_in_the_way() {
        let desk = Desk::new();
        desk.by_user("maker/gpt", "mine");
        in_use(&desk, 20 * GB, 3 * GB);
        let gemma = mlx("gemma", 65_536);
        // 1 GB is free, 10 GB can be had from apps, and 6 GB more when the other model is gone.
        let plan = Plan {
            need: Estimate::about(21 * GB),
            asks_first: true,
            ..planned(&gemma)
        };
        let Ok(Outcome::Asks(occupants)) = start_planned(&desk, plan, &[]) else {
            panic!();
        };
        assert_eq!(names(&occupants), ["mine", "apps"]);
        assert_eq!(occupants[1], apps(4 * GB, 20 * GB));
        // A yes to only one of both is not enough.
        let asked = Ok(Outcome::Asks(occupants.clone()));
        let plan = Plan {
            asks_first: false,
            ..plan
        };
        assert_eq!(start_planned(&desk, plan, &occupants[..1]), asked);
        assert_eq!(start_planned(&desk, plan, &occupants[1..]), asked);
        assert_eq!(desk.loaded(), ["mine"]);
        assert_eq!(start_planned(&desk, plan, &occupants), ready());
        assert_eq!(desk.loaded(), ["llm-manager/gemma"]);

        // It is there already, so it needs no room.
        in_use(&desk, 20 * GB, 4 * GB);
        assert_eq!(start_planned(&desk, planned(&gemma), &[]), ready());
        let plan = Plan {
            asks_first: true,
            ..planned(&gemma)
        };
        assert_eq!(start_planned(&desk, plan, &[]), ready());
    }

    #[test]
    fn asks_first_although_nothing_is_in_the_way() {
        let desk = Desk::new();
        let big = desk.gguf("big");
        let plan = Plan {
            asks_first: true,
            ..planned(&big)
        };
        let nothing = Ok(Outcome::Asks(Vec::new()));
        assert_eq!(start_planned(&desk, plan, &[]), nothing);
        assert_eq!(desk.journal(), [""; 0]);
        assert_eq!(start_planned(&desk, planned(&big), &[]), ready());
    }

    #[test]
    fn only_what_a_start_really_ends_gives_memory_back() {
        let desk = Desk::new();
        assert_eq!(desk.control.status().leaving(), Leaving::default());
        assert_eq!(desk.start(&desk.gguf("small")), ready());
        desk.by_user("maker/gpt", "mine");
        desk.by_user("nomic", "nomic");
        let expected = Leaving {
            server: true,
            lm_studio: 12 * GB,
            staying: 84_000_000,
        };
        assert_eq!(desk.control.status().leaving(), expected);
    }

    #[test]
    fn an_mlx_model_starts_with_the_chosen_context() {
        let desk = Desk::new();
        let phases = RefCell::new(Vec::new());
        let progress = |phase| phases.borrow_mut().push(phase);
        let entry = mlx("gemma", 65_536);
        let outcome = desk
            .control
            .start(&entry, &[], &Cancel::default(), &progress);
        assert_eq!(outcome, ready());
        assert_eq!(phases.take(), [Phase::Loading]);
        let load = "load maker/gemma -c 65536 --identifier llm-manager/gemma -y";
        assert_eq!(desk.calls(), [load]);

        let lm_studio::State::Running { loaded, keys } = desk.control.others().lm_studio else {
            panic!();
        };
        assert_eq!(keys, ["maker/gemma", "maker/gpt", "gguf", "nomic"]);
        let [instance] = &loaded[..] else {
            panic!("{loaded:?}");
        };
        assert!(instance.is_own());
        assert_eq!(instance.context, Some(65_536));
        assert_eq!(instance.name(), Some("Name of maker/gemma"));
        assert_eq!(instance.size_bytes, Some(15_000_000_000));

        // It is already there.
        assert_eq!(desk.start(&entry), ready());
        assert_eq!(desk.calls(), [""; 0]);

        // Another context needs another start, but no question.
        let entry = mlx("gemma", 32_768);
        let outcome = desk
            .control
            .start(&entry, &[], &Cancel::default(), &progress);
        assert_eq!(outcome, ready());
        assert_eq!(phases.take(), [Phase::StoppingOther, Phase::Loading]);
        let load = "load maker/gemma -c 32768 --identifier llm-manager/gemma -y";
        assert_eq!(desk.calls(), ["unload llm-manager/gemma", load]);
        desk.assert_one_at_a_time();
    }

    /// A list with the entries of the desk, which the app has written into both files.
    fn with_list(desk: &Desk) {
        let mut entries: Vec<Entry> = ["small", "big", "twin"].map(|key| desk.gguf(key)).into();
        entries.push(mlx("gemma", 65_536));
        let registry = Registry {
            default_key: Some("small".to_owned()),
            entries,
        };
        registry.save(&desk.mac.paths).unwrap();
        fs::remove_file(desk.mac.paths.zsh_list()).unwrap();
        let look = zsh_sync::look(&desk.mac.paths).unwrap();
        zsh_sync::write(&desk.mac.paths, &look).unwrap();
    }

    fn changed(before: &Entry, change: impl FnOnce(&mut Entry)) -> (Entry, Edit) {
        let mut after = before.clone();
        change(&mut after);
        let edit = Edit::Change {
            before: before.clone(),
            after: after.clone(),
            is_default: false,
        };
        (after, edit)
    }

    #[test]
    fn a_running_model_can_be_changed_and_restarted_but_not_removed() {
        let desk = Desk::new();
        with_list(&desk);
        let big = desk.gguf("big");
        assert_eq!(desk.start(&big), ready());
        let runs = |entry: &Entry| Err(SyncError::Runs(entry.key.clone()));
        assert_eq!(desk.control.edit(&Edit::Remove(big.clone())), runs(&big));

        // The server still has the former name, and everybody still finds it.
        let (new, edit) = changed(&big, |entry| {
            entry.key = "new".to_owned();
            entry.alias = "new-27b".to_owned();
            entry.context = 32_768;
        });
        let saved = desk.control.edit(&edit).unwrap();
        assert_eq!(saved.terminal, zsh_sync::Terminal::Written);
        assert_eq!(desk.mac.fake.world().starts, 1);
        let status = desk.control.llama_status().unwrap();
        let alias = "big-27b".to_owned();
        assert_eq!(status.state, Llama::Ready { alias });
        assert_eq!(status.key.as_deref(), Some("new"));
        assert_eq!(status.entry(&saved.registry.entries), Some(&new));
        assert_eq!(desk.control.edit(&Edit::Remove(new.clone())), runs(&new));
        // Its twin with the same file does not run.
        assert!(desk.control.edit(&Edit::Remove(desk.gguf("twin"))).is_ok());

        // The next start uses the new values.
        {
            let mut world = desk.mac.fake.world();
            world.aliases.insert("new".to_owned(), new.alias.clone());
        }
        assert_eq!(desk.start(&new), ready());
        assert_eq!(desk.mac.fake.world().starts, 2);
        assert_eq!(desk.journal(), ["+ big", "- big", "+ new"]);

        // Only the context is new, so neither alias nor key tell that a restart is needed.
        let (new, edit) = changed(&new, |entry| entry.context = 8192);
        desk.control.edit(&edit).unwrap();
        assert_eq!(desk.start(&new), ready());
        assert_eq!(desk.mac.fake.world().starts, 2);
        let restart = || {
            let cancel = Cancel::default();
            desk.control.restart(&new, &[], &cancel, &|_| {})
        };
        assert_eq!(restart(), ready());
        assert_eq!(desk.mac.fake.world().starts, 3);

        assert_eq!(
            desk.control.stop(&Target::LlamaServer),
            Ok(Outcome::Stopped)
        );
        assert!(desk.control.edit(&Edit::Remove(new)).is_ok());
        let selected = fs::read_to_string(desk.mac.paths.selected_file()).unwrap();
        assert_eq!(selected, "small\n");
    }

    #[test]
    fn a_loaded_mlx_model_cannot_be_removed() {
        let desk = Desk::new();
        with_list(&desk);
        let gemma = mlx("gemma", 65_536);
        assert_eq!(desk.start(&gemma), ready());
        let remove = Edit::Remove(gemma.clone());
        let runs = Err(SyncError::Runs("gemma".to_owned()));
        assert_eq!(desk.control.edit(&remove), runs);
        let target = Target::LmStudio {
            instance: match desk.control.others().lm_studio {
                lm_studio::State::Running { loaded, .. } => loaded[0].clone(),
                state => panic!("{state:?}"),
            },
            agreed: false,
        };
        assert_eq!(desk.control.stop(&target), Ok(Outcome::Stopped));
        assert!(desk.control.edit(&remove).is_ok());
    }

    #[test]
    fn switching_unloads_the_old_model_first() {
        let desk = Desk::new();
        assert_eq!(desk.start(&desk.gguf("big")), ready());
        assert_eq!(desk.start(&mlx("gemma", 65_536)), ready());
        assert_eq!(desk.start(&mlx("gpt", 65_536)), ready());
        assert_eq!(desk.start(&desk.gguf("small")), ready());
        let expected = [
            "+ big",
            "- big",
            "+ llm-manager/gemma",
            "- llm-manager/gemma",
            "+ llm-manager/gpt",
            "- llm-manager/gpt",
            "+ small",
        ];
        assert_eq!(desk.journal(), expected);
        assert_eq!(desk.mac.running().as_deref(), Some("small"));
    }

    #[test]
    fn the_wait_of_launchd_does_not_delay_mlx_models() {
        let desk = Desk::new();
        desk.mac.fake.throttle(&desk.mac.paths.launch_agents, 60);
        assert_eq!(desk.start(&desk.gguf("big")), ready());
        let start = Instant::now();
        assert_eq!(desk.start(&mlx("gemma", 65_536)), ready());
        assert!(start.elapsed() < Duration::from_secs(20));
        desk.assert_one_at_a_time();
    }

    #[test]
    fn lm_studio_only_opens_for_a_start() {
        let desk = Desk::new();
        desk.studio.outside(|world| world.runs = false);
        assert_eq!(desk.control.others().lm_studio, lm_studio::State::Closed);
        assert_eq!(desk.start(&desk.gguf("big")), ready());
        let gone = Instance {
            identifier: Some("llm-manager/gemma".to_owned()),
            ..instance()
        };
        let target = Target::LmStudio {
            instance: gone,
            agreed: true,
        };
        assert_eq!(desk.control.stop(&target), Ok(Outcome::Stopped));
        assert_eq!(desk.calls(), [""; 0]);

        desk.studio.world().can_start = false;
        let failure = desk.start(&mlx("gemma", 65_536)).unwrap_err();
        assert_eq!(failure.reason, Reason::LmStudioNotStarted);
        assert_eq!(failure.log, ["Error: Failed to start the server"]);
        assert_eq!(desk.calls().len(), 1);
        // The model before is only stopped when LM Studio is there.
        assert_eq!(desk.mac.running().as_deref(), Some("big"));

        desk.studio.world().can_start = true;
        let phases = RefCell::new(Vec::new());
        let progress = |phase| phases.borrow_mut().push(phase);
        let entry = mlx("gemma", 65_536);
        let outcome = desk
            .control
            .start(&entry, &[], &Cancel::default(), &progress);
        assert_eq!(outcome, ready());
        let expected = [
            Phase::StartingLmStudio,
            Phase::StoppingOther,
            Phase::Loading,
        ];
        assert_eq!(phases.take(), expected);
        assert!(desk.calls()[0].starts_with("server start --bind 127.0.0.1 --port "));
        desk.assert_one_at_a_time();
    }

    #[test]
    fn without_lms_nothing_is_stopped() {
        let desk = Desk::new();
        assert_eq!(desk.start(&desk.gguf("big")), ready());
        fs::remove_file(&desk.studio.lms).unwrap();
        let failure = desk.start(&mlx("gemma", 65_536)).unwrap_err();
        assert_eq!(failure.reason, Reason::LmsMissing(desk.studio.lms.clone()));
        assert_eq!(desk.mac.running().as_deref(), Some("big"));
    }

    #[test]
    fn splash_changes_places_with_both_others() {
        let desk = Desk::new();
        let (big, gemma, splash) = (desk.gguf("big"), mlx("gemma", 65_536), desk.in_splash());
        let name = |entry: &Entry| match entry.runner {
            Runner::LmStudio { .. } => entry.model_name(),
            _ => entry.key.clone(),
        };
        // Every change between two of them, in both directions, and each of them once more
        let order = [
            &splash, &big, &splash, &gemma, &splash, &splash, &gemma, &big, &big, &gemma, &splash,
        ];
        for entry in order {
            assert_eq!(desk.start(entry), ready(), "{}", entry.key);
            assert_eq!(desk.running(), [name(entry)]);
            desk.assert_one_at_a_time();
        }
        // The one that runs already was not started again.
        let starts = desk
            .journal()
            .into_iter()
            .filter(|line| line.starts_with("+ splash"));
        assert_eq!(starts.count(), 4);

        // Except after a change of its settings
        let cancel = Cancel::default();
        let again = desk.control.restart(&splash, &[], &cancel, &|_| {});
        assert_eq!(again, ready());
        desk.assert_one_at_a_time();
        let starts = desk
            .journal()
            .into_iter()
            .filter(|line| line.starts_with("+ splash"));
        assert_eq!(starts.count(), 5);

        assert_eq!(desk.control.stop(&Target::Splash), Ok(Outcome::Stopped));
        assert_eq!(desk.running(), [""; 0]);
        assert_eq!(desk.control.stop(&Target::Splash), Ok(Outcome::Stopped));
    }

    #[test]
    fn a_splash_of_the_user_is_only_ended_after_a_yes() {
        let other_port = crate::fake_launchd::free_port();
        for (number, is_usual_port) in (0..3).flat_map(|n| [(n, true), (n, false)]) {
            let desk = Desk::new();
            let entries = [desk.gguf("big"), mlx("gemma", 65_536), desk.in_splash()];
            let (entry, other) = (&entries[number], &entries[(number + 1) % 2]);
            let usual = desk.splash.port;
            let port = if is_usual_port { usual } else { other_port };
            let foreign = desk.splash.in_terminal(port, Duration::ZERO);
            let occupants = desk.asks(entry);
            assert_eq!(names(&occupants), ["Splash"]);
            let Occupant::Splash(holder) = &occupants[0] else {
                panic!();
            };
            assert_eq!(holder.port, port);
            assert!(foreign.is_there());

            assert_eq!(desk.start_after(entry, &occupants), ready());
            assert!(!foreign.is_there());
            desk.assert_one_at_a_time();

            // A yes counts once, not for the next one.
            let next = desk.splash.in_terminal(other_port, Duration::ZERO);
            let running = desk.running();
            let outcome = desk.start_after(other, &occupants).unwrap();
            assert!(matches!(outcome, Outcome::Asks(_)), "{outcome:?}");
            assert!(next.is_there());
            assert_eq!(desk.running(), running);
        }
    }

    #[test]
    fn a_splash_of_the_user_can_end_before_the_yes() {
        let desk = Desk::new();
        let foreign = desk.splash.in_terminal(desk.splash.port, Duration::ZERO);
        let occupants = desk.asks(&desk.in_splash());
        foreign.end();
        assert_eq!(desk.start_after(&desk.in_splash(), &occupants), ready());
        assert_eq!(desk.running(), ["in-splash"]);

        // The stop button of the window
        desk.control.stop(&Target::Splash).unwrap();
        let foreign = desk
            .splash
            .in_terminal(desk.splash.port, Duration::from_millis(30));
        let holder = desk.control.splash_status().unwrap().others.remove(0);
        let target = |agreed| Target::OtherSplash {
            holder: holder.clone(),
            agreed,
        };
        let asked = desk.control.stop(&target(false)).unwrap();
        assert_eq!(asked, Outcome::Asks(vec![Occupant::Splash(holder.clone())]));
        assert!(foreign.is_there());
        assert_eq!(desk.control.stop(&target(true)), Ok(Outcome::Stopped));
        assert!(!foreign.is_there());
        // Another one has the place now.
        let foreign = desk.splash.in_terminal(desk.splash.port, Duration::ZERO);
        desk.control.stop(&target(true)).unwrap();
        thread::sleep(Duration::from_millis(20));
        assert!(foreign.is_there());
    }

    #[test]
    fn a_splash_that_does_not_end_keeps_the_others_out() {
        let desk = Desk::new();
        let timing = splash::Timing {
            stop: Duration::from_millis(50),
            stop_poll: Duration::from_millis(5),
            ..splash::Timing::default()
        };
        let launchctl = desk.splash.launchctl.clone();
        let paths = desk.control.paths.clone();
        let control = Control {
            splash: Splash::new(paths, launchctl, desk.splash.port, timing),
            ..desk.control.clone()
        };
        let foreign = desk
            .splash
            .in_terminal(desk.splash.port, Duration::from_secs(5));
        let agreed: Vec<Occupant> = foreign_splash(&control.splash_status().unwrap());
        for entry in [desk.gguf("big"), mlx("gemma", 65_536), desk.in_splash()] {
            let result = control.start(&entry, &agreed, &Cancel::default(), &|_| {});
            assert_eq!(result.unwrap_err().reason, Reason::NotStopped);
            assert_eq!(desk.running(), [""; 0]);
            assert!(foreign.is_there());
        }
        drop(foreign);
    }

    #[test]
    fn a_start_in_splash_can_be_cancelled_at_any_time() {
        let phases = Mutex::new(Vec::new());
        let desk = Desk::new();
        desk.start(&desk.gguf("big")).unwrap();
        let note = |phase| phases.lock().unwrap().push(phase);
        let splash = desk.in_splash();
        let outcome = desk.control.start(&splash, &[], &Cancel::default(), &note);
        assert_eq!(outcome, ready());
        let phases = phases.into_inner().unwrap();
        assert!(phases.contains(&Phase::StoppingOther) && phases.contains(&Phase::Loading));

        for (at, phase) in phases.iter().enumerate() {
            let desk = Desk::new();
            desk.start(&desk.gguf("big")).unwrap();
            let cancel = Cancel::default();
            let count = std::cell::Cell::new(0);
            let outcome = desk.control.start(&desk.in_splash(), &[], &cancel, &|_| {
                if count.replace(count.get() + 1) == at {
                    cancel.cancel();
                }
            });
            assert_eq!(outcome, Ok(Outcome::Cancelled), "{phase:?}");
            assert_eq!(desk.running(), [""; 0]);
            desk.assert_one_at_a_time();
        }
    }

    #[test]
    fn a_crash_of_splash_leaves_nothing_and_blocks_nobody() {
        use crate::fake_splash::Step;
        let desk = Desk::new();
        desk.start(&mlx("gemma", 65_536)).unwrap();
        let good = std::mem::take(&mut desk.splash.world().steps);
        desk.splash.world().steps = vec![Step::phase("loading"), Step::Ends(9)];
        assert!(desk.start(&desk.in_splash()).is_err());
        assert_eq!(desk.running(), [""; 0]);
        assert_eq!(desk.start(&desk.gguf("big")), ready());

        // It crashes later, and launchd still knows it.
        desk.splash.world().steps = good;
        desk.start(&desk.in_splash()).unwrap();
        desk.splash.world().end(6);
        assert_eq!(desk.start(&desk.gguf("big")), ready());
        assert!(!desk.splash.world().is_known);
        desk.assert_one_at_a_time();
    }

    #[test]
    fn a_start_in_splash_can_be_taken_back() {
        let desk = Desk::new();
        let entry = desk.in_splash();
        let start = || {
            let started = desk
                .control
                .start_to_undo((&entry).into(), &[], &Cancel::default(), &|_| {})
                .unwrap();
            (started.outcome, started.undo)
        };
        let (Outcome::Ready, Some(undo)) = start() else {
            panic!("not started");
        };
        // It was there already, so there is nothing to take back.
        assert!(matches!(start(), (Outcome::Ready, None)));
        desk.control.take_back(&undo).unwrap();
        assert_eq!(desk.running(), [""; 0]);
        // Somebody has started another one since.
        start();
        desk.control.take_back(&undo).unwrap();
        assert_eq!(desk.running(), ["in-splash"]);
    }

    #[test]
    fn the_memory_of_splash_becomes_free_with_a_start() {
        let desk = Desk::new();
        assert_eq!(desk.control.status().leaving(), Leaving::default());
        desk.start(&desk.in_splash()).unwrap();
        let expected = Leaving {
            server: true,
            ..Leaving::default()
        };
        assert_eq!(desk.control.status().leaving(), expected);
        let entries = [desk.gguf("big"), desk.in_splash()];
        let found = desk.control.splash().entry(&entries);
        assert_eq!(found, Some(&entries[1]));
        desk.control.stop(&Target::Splash).unwrap();
        assert_eq!(desk.control.splash().entry(&entries), None);
        let _foreign = desk.splash.foreign(desk.splash.port);
        assert_eq!(desk.control.status().leaving(), expected);
    }

    #[test]
    fn an_entry_that_splash_runs_stays_in_the_list() {
        let desk = Desk::new();
        let entry = desk.in_splash();
        with_list(&desk);
        let edit = |edit| desk.control.edit(&edit);
        let add = Edit::Add {
            entry: entry.clone(),
            is_default: false,
        };
        edit(add).unwrap();
        let (port, model) = (desk.splash.port, "local/in-splash");
        let running = desk.splash.foreign_with(port, model);
        let error = edit(Edit::Remove(entry.clone())).unwrap_err();
        assert!(matches!(error, SyncError::Runs(key) if key == "in-splash"));
        drop(running);
        edit(Edit::Remove(entry)).unwrap();
    }

    #[test]
    fn a_model_of_the_user_is_only_unloaded_after_a_yes() {
        for entry in [mlx("gemma", 65_536), Desk::new().gguf("big")] {
            let desk = Desk::new();
            // The paths differ between two desks.
            let entry = match entry.runner {
                Runner::LlamaCpp { .. } => desk.gguf(&entry.key),
                Runner::LmStudio { .. } | Runner::Splash { .. } => entry,
            };
            // Two instances of one model, and the small one that never matters
            desk.by_user("maker/gpt", "maker/gpt");
            desk.by_user("maker/gpt", "maker/gpt:2");
            desk.by_user("nomic", "nomic");
            let occupants = desk.asks(&entry);
            assert_eq!(names(&occupants), ["maker/gpt", "maker/gpt:2"]);

            // A yes for one of them is not enough.
            let outcome = desk.start_after(&entry, &occupants[..1]).unwrap();
            assert_eq!(outcome, Outcome::Asks(occupants.clone()));
            assert_eq!(desk.loaded().len(), 3);

            // Neither is a yes from before another one was loaded.
            desk.by_user("gguf", "gguf");
            let Outcome::Asks(more) = desk.start_after(&entry, &occupants).unwrap() else {
                panic!();
            };
            assert_eq!(names(&more), ["maker/gpt", "maker/gpt:2", "gguf"]);
            assert_eq!(desk.calls(), [""; 0]);

            assert_eq!(desk.start_after(&entry, &more), ready());
            let calls = desk.calls();
            let unloads = ["unload maker/gpt", "unload maker/gpt:2", "unload gguf"];
            assert_eq!(calls[..3], unloads);
            assert!(desk.loaded().contains(&"nomic".to_owned()));
            let has_own = desk.loaded().contains(&"llm-manager/gemma".to_owned());
            assert_eq!(has_own, matches!(entry.runner, Runner::LmStudio { .. }));
        }
    }

    #[test]
    fn a_large_or_unknown_embedding_model_counts() {
        let desk = Desk::new();
        desk.studio.world().models[3].size_bytes = 4_000_000_000;
        desk.by_user("nomic", "nomic");
        assert_eq!(names(&desk.asks(&mlx("gemma", 65_536))), ["nomic"]);
        assert!(is_minor(true, Some(84_000_000)));
        assert!(!is_minor(true, None));
        assert!(!is_minor(false, Some(84_000_000)));
    }

    #[test]
    fn ollama_is_only_shown() {
        let desk = Desk::new();
        assert_eq!(desk.control.others().ollama, Some(Vec::new()));
        // From the documentation of Ollama, shortened
        let answer = r#"{"models":[{"name":"mistral:latest","model":"mistral:latest",
            "size":5137025024,"details":{"format":"gguf","family":"llama"},
            "expires_at":"2024-06-04T14:38:31.83753-07:00","size_vram":5137025024},
            {"name":"nomic-embed-text:latest","size":849000000,
             "details":{"family":"nomic-bert"}}]}"#;
        desk.studio
            .outside(|world| world.ollama = Some(answer.to_owned()));
        let small = desk.gguf("small");
        for entry in [&mlx("gemma", 65_536), &small] {
            let occupants = desk.asks(entry);
            let [Occupant::Ollama(model)] = &occupants[..] else {
                panic!("{occupants:?}");
            };
            assert_eq!(model.name, "mistral:latest");
            assert_eq!(model.size_bytes, Some(5_137_025_024));
            // The yes means to start next to it.
            assert_eq!(desk.start_after(entry, &occupants), ready());
            desk.calls();
        }

        for unclear in ["", "{}", r#"{"models":[{"size":1}]}"#] {
            desk.studio.world().ollama = Some(unclear.to_owned());
            assert_eq!(desk.control.others().ollama, None);
            assert_eq!(names(&desk.asks(&desk.gguf("big"))), ["Ollama"]);
        }
        desk.studio
            .outside(|world| world.ollama = Some(r#"{"models":[]}"#.to_owned()));
        assert_eq!(desk.start(&desk.gguf("big")), ready());
    }

    #[test]
    fn another_program_on_the_port_of_llama_server() {
        let desk = Desk::new();
        let _other = desk.mac.fake.other_program();
        let entry = mlx("gemma", 65_536);
        assert_eq!(desk.asks(&entry), [Occupant::OtherProgram]);
        assert_eq!(desk.start_after(&entry, &[Occupant::OtherProgram]), ready());
        // Another start could not use the port, so the model that is loaded stays.
        let failure = desk.start(&desk.gguf("small")).unwrap_err();
        assert_eq!(failure.reason, Reason::PortInUse);
        assert_eq!(desk.loaded(), ["llm-manager/gemma"]);
    }

    #[test]
    fn works_without_a_launch_agent() {
        let desk = Desk::new();
        fs::remove_dir_all(&desk.mac.paths.launch_agents).unwrap();
        assert_eq!(desk.start(&mlx("gemma", 65_536)), ready());
        let status = desk.control.llama_status().unwrap_err();
        assert_eq!(status.reason, Reason::NoAgent);
    }

    #[test]
    fn an_answer_that_nobody_understands() {
        let answers = [
            (200, "{}"),
            (200, "no json"),
            (200, r#"{"models":[{"key":"a"}]}"#),
            (401, r#"{"error":{"code":"unauthorized"}}"#),
            (404, ""),
        ];
        for (code, answer) in answers {
            let desk = Desk::new();
            assert_eq!(desk.start(&desk.gguf("big")), ready());
            desk.studio.world().answer = Some((code, answer.to_owned()));
            assert_eq!(desk.control.others().lm_studio, lm_studio::State::Unclear);
            let failure = desk.start(&mlx("gemma", 65_536)).unwrap_err();
            assert_eq!(failure.reason, Reason::LmStudioUnclear);
            assert_eq!(desk.mac.running().as_deref(), Some("big"));

            let occupants = desk.asks(&desk.gguf("small"));
            assert_eq!(names(&occupants), ["LM Studio"]);
            assert_eq!(desk.start_after(&desk.gguf("small"), &occupants), ready());

            // Without an answer, nobody can say that the model is gone.
            let instance = Instance {
                identifier: Some("llm-manager/gemma".to_owned()),
                ..instance()
            };
            let target = Target::LmStudio {
                instance,
                agreed: false,
            };
            let failure = desk.control.stop(&target).unwrap_err();
            assert_eq!(failure.reason, Reason::LmStudioUnclear);
        }
    }

    #[test]
    fn a_model_without_a_usable_name() {
        let desk = Desk::new();
        desk.by_user("maker/gpt", "--all");
        let entry = mlx("gemma", 65_536);
        let occupants = desk.asks(&entry);
        assert_eq!(names(&occupants), ["LM Studio"]);
        let lm_studio::State::Running { loaded, .. } = desk.control.others().lm_studio else {
            panic!();
        };
        let target = Target::LmStudio {
            instance: loaded[0].clone(),
            agreed: true,
        };
        let failure = desk.control.stop(&target).unwrap_err();
        assert_eq!(failure.reason, Reason::NotUnloaded);
        assert_eq!(desk.calls(), [""; 0]);
        assert_eq!(desk.start_after(&entry, &occupants), ready());
        assert_eq!(desk.loaded(), ["llm-manager/gemma", "--all"]);
    }

    #[test]
    fn an_unknown_model_does_not_stop_the_old_one() {
        let desk = Desk::new();
        assert_eq!(desk.start(&desk.gguf("big")), ready());
        let failure = desk.start(&mlx("gemm", 65_536)).unwrap_err();
        let unknown = Reason::UnknownToLmStudio("maker/gemm".to_owned());
        assert_eq!(failure.reason, unknown);
        assert_eq!(desk.calls(), [""; 0]);
        assert_eq!(desk.mac.running().as_deref(), Some("big"));
    }

    #[test]
    fn a_failed_load_leaves_nothing_behind() {
        let memory = "Failed to load the model\n\nModel loading was stopped due to insufficient\n\
                      system resources. Under the current settings, this model requires more memory\n";
        let cases = [
            (Load::Fails(memory), Reason::OutOfMemory),
            (
                Load::Fails("Error: something new\n"),
                Reason::LmStudioFailed,
            ),
            (Load::Lies, Reason::LmStudioFailed),
            (
                Load::WithContext(Some(8192)),
                Reason::SmallerContext {
                    wanted: 65_536,
                    found: 8192,
                },
            ),
        ];
        for (load, reason) in cases {
            let desk = Desk::new();
            desk.studio.world().load = load;
            let failure = desk.start(&mlx("gemma", 65_536)).unwrap_err();
            assert_eq!(failure.reason, reason);
            assert!(!failure.log.is_empty());
            assert_eq!(desk.loaded(), [""; 0]);
        }
    }

    #[test]
    fn a_larger_or_unknown_context_is_no_error() {
        for context in [Some(131_072), None] {
            let desk = Desk::new();
            desk.studio.world().load = Load::WithContext(context);
            assert_eq!(desk.start(&mlx("gemma", 65_536)), ready());
            let lm_studio::State::Running { loaded, .. } = desk.control.others().lm_studio else {
                panic!();
            };
            assert_eq!(loaded[0].context, context);
        }
    }

    /// Cancels as soon as `lms load` runs.
    fn cancel_while_loading(desk: &Desk, entry: &Entry) -> Result<Outcome, Failure> {
        let cancel = Cancel::default();
        thread::scope(|scope| {
            let start = scope.spawn(|| desk.control.start(entry, &[], &cancel, &|_| {}));
            desk.wait_until(|world| world.calls.iter().any(|call| call.starts_with("load")));
            // The lock is for both runners.
            let busy = desk.start(&desk.gguf("big")).unwrap_err();
            assert_eq!(busy.reason, Reason::Busy);
            let busy = desk.control.stop(&Target::LlamaServer).unwrap_err();
            assert_eq!(busy.reason, Reason::Busy);
            cancel.cancel();
            start.join().unwrap()
        })
    }

    #[test]
    fn cancelling_a_load() {
        let desk = Desk::new();
        desk.studio.world().load = Load::Never;
        let outcome = cancel_while_loading(&desk, &mlx("gemma", 65_536));
        assert_eq!(outcome, Ok(Outcome::Cancelled));
        assert_eq!(desk.calls().last().unwrap(), "interrupted");
        assert_eq!(desk.loaded(), [""; 0]);
    }

    #[test]
    fn a_cancelled_load_that_goes_on_is_unloaded_later() {
        let desk = Desk::with_timing(LONG);
        desk.studio.world().load = Load::Never;
        desk.studio.world().cancelled = Cancelled::GoesOn(5);
        assert_eq!(desk.control.late_load_left(), None);
        let outcome = cancel_while_loading(&desk, &mlx("gemma", 65_536));
        assert_eq!(outcome, Ok(Outcome::Cancelled));
        // Whoever quits the app now has to wait.
        assert!(desk.control.late_load_left().is_some());
        desk.wait_until(|world| world.journal.lock().unwrap().len() == 2);
        assert_eq!(
            desk.journal(),
            ["+ llm-manager/gemma", "- llm-manager/gemma"]
        );
    }

    #[test]
    fn the_next_start_waits_for_a_cancelled_load() {
        for is_mlx in [true, false] {
            let desk = Desk::with_timing(LONG);
            desk.studio.world().load = Load::Never;
            desk.studio.world().cancelled = Cancelled::GoesOn(8);
            let outcome = cancel_while_loading(&desk, &mlx("gemma", 65_536));
            assert_eq!(outcome, Ok(Outcome::Cancelled));
            desk.studio.world().load = Load::Works(1);
            let (entry, name) = if is_mlx {
                (mlx("gpt", 65_536), "+ llm-manager/gpt")
            } else {
                (desk.gguf("small"), "+ small")
            };
            let phases = RefCell::new(Vec::new());
            let progress = |phase| phases.borrow_mut().push(phase);
            let outcome = desk
                .control
                .start(&entry, &[], &Cancel::default(), &progress);
            assert_eq!(outcome, ready());
            assert!(matches!(phases.take()[0], Phase::LateLoad { .. }));
            let expected = ["+ llm-manager/gemma", "- llm-manager/gemma", name];
            assert_eq!(desk.journal(), expected);
        }
    }

    #[test]
    fn the_wait_for_a_cancelled_load_ends() {
        let desk = Desk::new();
        desk.studio.world().load = Load::Never;
        let entry = mlx("gemma", 65_536);
        assert_eq!(cancel_while_loading(&desk, &entry), Ok(Outcome::Cancelled));
        desk.studio.world().load = Load::Works(1);
        // This wait can be cancelled too.
        let cancel = Cancel::default();
        cancel.cancel();
        let outcome = desk.control.start(&entry, &[], &cancel, &|_| {});
        assert_eq!(outcome, Ok(Outcome::Cancelled));
        assert_eq!(desk.start(&entry), ready());
        thread::sleep(FAST.late);
        // Nobody unloads the model that was started afterwards, although it has the same name.
        assert_eq!(desk.loaded(), ["llm-manager/gemma"]);
    }

    /// The app was closed while `lms` loads a model.
    #[test]
    fn a_load_keeps_the_lock_without_the_app() {
        let desk = Desk::new();
        desk.studio.world().load = Load::Never;
        let entry = mlx("gemma", 65_536);
        fs::create_dir_all(&desk.mac.paths.app_support).unwrap();
        // Not a `Lock`, which unlocks the file. The end of a program only closes it.
        let file = File::create(desk.mac.paths.control_lock()).unwrap();
        file.try_lock().unwrap();
        let stdin = Stdio::from(file.try_clone().unwrap());
        let cancel = Cancel::default();
        thread::scope(|scope| {
            scope.spawn(|| {
                let wanted = Wanted {
                    key: "maker/gemma",
                    identifier: "llm-manager/gemma",
                    context: 1,
                };
                let load = desk
                    .control
                    .lm_studio
                    .load(&wanted, stdin, &cancel, &|_| {});
                load.unwrap()
            });
            desk.wait_until(|world| !world.calls.is_empty());
            drop(file);
            for _ in 0..3 {
                assert_eq!(desk.start(&entry).unwrap_err().reason, Reason::Busy);
            }
            cancel.cancel();
        });
        desk.studio.world().load = Load::Works(1);
        assert_eq!(desk.start(&entry), ready());
    }

    /// The app was closed after a start was cancelled.
    #[test]
    fn a_restarted_app_knows_the_cancelled_load() {
        // A wait for all of it cannot be mistaken for a busy Mac.
        let late = LONG.late;
        let desk = Desk::with_timing(LONG);
        let write = |text: &str| {
            fs::create_dir_all(&desk.mac.paths.app_support).unwrap();
            fs::write(desk.mac.paths.control_lock(), text).unwrap();
        };
        // With the wrong clock, this would take an hour.
        write(&format!("{} llm-manager/gemma", now() + 3_600_000));
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                desk.by_user("maker/gemma", "llm-manager/gemma");
            });
            assert_eq!(desk.start(&desk.gguf("big")), ready());
        });
        desk.assert_one_at_a_time();
        assert_eq!(desk.journal().len(), 3);
        assert_eq!(fs::read(desk.mac.paths.control_lock()).unwrap(), b"");

        // Neither does it if LM Studio is closed.
        write(&format!("{} llm-manager/gemma", now() + 3_600_000));
        desk.studio.outside(|world| world.runs = false);
        let start = Instant::now();
        assert_eq!(desk.start(&desk.gguf("small")), ready());
        assert!(start.elapsed() < late);
        desk.studio.outside(|world| world.runs = true);

        for text in ["", "x", "x y", "-1 y", "1 llm-manager/gemma"] {
            write(text);
            let start = Instant::now();
            assert_eq!(desk.start(&mlx("gpt", 1)), ready());
            assert!(start.elapsed() < late, "{text}");
            assert_eq!(desk.start(&desk.gguf("big")), ready());
        }
    }

    #[test]
    fn a_load_that_never_ends() {
        let desk = Desk::with_timing(Timing {
            ready: Duration::from_secs(2),
            ..FAST
        });
        desk.studio.world().load = Load::Never;
        let failure = desk.start(&mlx("gemma", 65_536)).unwrap_err();
        assert_eq!(failure.reason, Reason::TimedOut);
        assert_eq!(desk.calls().last().unwrap(), "interrupted");
    }

    #[test]
    fn stopping_in_lm_studio() {
        let desk = Desk::new();
        assert_eq!(desk.start(&mlx("gemma", 65_536)), ready());
        desk.by_user("maker/gpt", "maker/gpt");
        desk.calls();
        let lm_studio::State::Running { loaded, .. } = desk.control.others().lm_studio else {
            panic!();
        };
        let target = |instance: &Instance, agreed| Target::LmStudio {
            instance: instance.clone(),
            agreed,
        };
        let [own, foreign] = &loaded[..] else {
            panic!();
        };
        let asked = desk.control.stop(&target(foreign, false)).unwrap();
        assert_eq!(
            asked,
            Outcome::Asks(vec![Occupant::LmStudio(foreign.clone())])
        );
        assert_eq!(desk.calls(), [""; 0]);

        desk.studio.world().ignores_unload = true;
        let failure = desk.control.stop(&target(own, false)).unwrap_err();
        assert_eq!(failure.reason, Reason::NotUnloaded);
        // Then nothing else may be loaded either.
        let failure = desk
            .start_after(&desk.gguf("big"), &[Occupant::LmStudio(foreign.clone())])
            .unwrap_err();
        assert_eq!(failure.reason, Reason::NotUnloaded);
        assert_eq!(desk.mac.fake.world().pid, None);

        desk.studio.world().ignores_unload = false;
        assert_eq!(desk.control.stop(&target(own, false)), Ok(Outcome::Stopped));
        assert_eq!(desk.loaded(), ["maker/gpt"]);
        assert_eq!(
            desk.control.stop(&target(foreign, true)),
            Ok(Outcome::Stopped)
        );
        assert_eq!(desk.loaded(), [""; 0]);
    }

    #[test]
    fn stopping_llama_server_leaves_lm_studio_alone() {
        let desk = Desk::new();
        assert_eq!(desk.start(&desk.gguf("big")), ready());
        desk.by_user("maker/gpt", "maker/gpt");
        assert_eq!(
            desk.control.stop(&Target::LlamaServer),
            Ok(Outcome::Stopped)
        );
        let status = desk.control.status();
        let stopped = LlamaStatus {
            state: Llama::Stopped,
            pid: None,
            key: Some("big".to_owned()),
            file: None,
        };
        assert_eq!(status.llama, Ok(stopped));
        assert_eq!(desk.loaded(), ["maker/gpt"]);
        assert_eq!(desk.calls(), [""; 0]);
    }

    /// Two copies of the app, clicks at any time, loads that fail, hang or go on after they were
    /// cancelled: the journal never shows two models.
    #[test]
    fn no_order_of_clicks_loads_two_models() {
        let click = |desk: &Desk, mut random: u64| {
            for _ in 0..12 {
                // xorshift: always the same numbers, but without a pattern
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                let entry = match random % 4 {
                    0 => mlx("gemma", 65_536),
                    1 => mlx("gpt", 32_768),
                    2 => desk.gguf("small"),
                    _ => desk.gguf("big"),
                };
                {
                    let mut world = desk.studio.world();
                    world.load = match random / 4 % 8 {
                        0 => Load::Fails("Error: something new"),
                        1 => Load::Never,
                        _ => Load::Works(2),
                    };
                    world.cancelled = match random / 32 % 2 {
                        0 => Cancelled::Stops,
                        _ => Cancelled::GoesOn(4),
                    };
                }
                let patience = match random / 64 % 3 {
                    0 => Duration::from_millis(random / 256 % 200),
                    _ => Duration::from_millis(2500),
                };
                let cancel = Cancel::default();
                thread::scope(|scope| {
                    let start = scope.spawn(|| desk.control.start(&entry, &[], &cancel, &|_| {}));
                    let begin = Instant::now();
                    while !start.is_finished() && begin.elapsed() < patience {
                        thread::sleep(Duration::from_millis(1));
                    }
                    cancel.cancel();
                });
                if (random / 4096).is_multiple_of(4) {
                    let _ = desk.control.stop(&Target::LlamaServer);
                }
            }
        };
        let changes: Vec<usize> = thread::scope(|scope| {
            let desks: Vec<_> = (1..=4)
                .map(|seed: u64| {
                    scope.spawn(move || {
                        let desk = Desk::new();
                        thread::scope(|scope| {
                            scope.spawn(|| click(&desk, seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)));
                            scope.spawn(|| click(&desk, seed.wrapping_mul(0x2545_f491_4f6c_dd1d)));
                        });
                        desk.assert_one_at_a_time();
                        desk.journal().len()
                    })
                })
                .collect();
            desks.into_iter().map(|desk| desk.join().unwrap()).collect()
        });
        // Else the test would say nothing.
        assert!(changes.iter().all(|&count| count > 6), "{changes:?}");
    }

    #[test]
    fn a_crashed_server_does_not_come_back_next_to_an_mlx_model() {
        let desk = Desk::new();
        desk.mac.fake.outside(|world| {
            world.run = Run::Crashes(1, "ggml_metal: out of memory\n");
            world.llm_start("big");
        });
        let start = Instant::now();
        while desk.mac.fake.world().restarts_left().is_none() {
            assert!(start.elapsed() < Duration::from_secs(20));
            let _ = desk.control.llama_status();
        }
        desk.mac.fake.world().run = Run::Loads(1);
        assert_eq!(desk.start(&mlx("gemma", 65_536)), ready());
        for _ in 0..5 {
            assert_eq!(desk.control.llama_status().unwrap().pid, None);
        }
        desk.assert_one_at_a_time();
    }

    fn instance() -> Instance {
        Instance {
            identifier: None,
            context: None,
            key: None,
            display_name: None,
            publisher: None,
            size_bytes: None,
            format: None,
            is_embedding: false,
        }
    }
}
