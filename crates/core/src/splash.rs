//! Starts, watches and stops a GGUF model with Splash, the server of Inco AI.
//!
//! Splash belongs to launchd, like llama-server, so the model goes on running without the app. The
//! service is the app's own: its plist is in the folder of the app and not in `LaunchAgents`, and
//! launchd only knows it while a model runs. So nothing starts at the next login.
//!
//! The state is always read from launchd and from the files of Splash and never remembered. That way
//! a Splash that somebody has started in the terminal shows up as well. Such a one is never stopped.
//!
//! Splash loads nothing from the internet here: it gets the file of the model, and its draft model
//! has to be there already.
//!
//! Everything here starts programs or waits, so call it in `spawn_blocking`.

use std::ffi::OsStr;
use std::fmt::{self, Display};
use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use self::runtime::{Record, Refusal};
use crate::atomic_file::{self, Pending};
use crate::control::{self, Cancel, Failure, Outcome, Phase, Reason};
use crate::flags::refused_by_splash;
use crate::gguf::split_quantization;
use crate::http::{self, Answer};
use crate::launchd::{self, Agent, Exit, Launchctl, LaunchdError, Service};
use crate::llama_log;
use crate::llama_server::read_model;
use crate::mac;
use crate::model::{Format, Model, Source};
use crate::paths::Paths;
use crate::registry::{Entry, Runner};
use crate::scan::{split_name, stem};

pub use self::runtime::Holder;

mod runtime;

pub const LABEL: &str = "local.llm-manager.splash";
/// What `splash serve` uses too if nobody says anything else
pub const PORT: u16 = 8000;
/// Seconds that launchd waits after SIGTERM. Splash itself asks for that much, because it finishes
/// requests first and then gives back the memory.
const EXIT_TIMEOUT: u64 = 30;
/// A start and a day of work write less than this.
const MAX_LOG_BYTES: u64 = 1 << 20;
/// Exit codes after Ctrl-C and SIGTERM
const WAS_ASKED_TO_STOP: [i32; 3] = [0, 130, 143];

/// The draft models that fit an architecture, as Splash 1.9.3 knows them. Without one of them, it does
/// not start. For every other architecture, Splash itself has to say what is missing.
const DRAFTS: [(&str, &[&str]); 1] = [(
    "qwen4exp",
    &[
        "incoai/Qwen4-35B-A3B-DFlash2",
        "RadixArk/Qwen4-35B-A3B-Dflash2",
    ],
)];

/// Whether the app offers this model in Splash: only what was tried with it.
pub fn knows(model: &Model) -> bool {
    let architecture = model.architecture.as_deref();
    model.source == Source::LmStudio
        && model.format == Format::Gguf
        && DRAFTS.iter().any(|(name, _)| Some(*name) == architecture)
}

/// Why Splash does not run a model
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("this entry does not run in Splash")]
    OtherRunner,
    #[error("{} does not exist", .0.display())]
    ProgramMissing(PathBuf),
    /// The name at Hugging Face
    #[error("the draft model {0} is not on this Mac")]
    DraftMissing(String),
    /// Not the port of llama-server
    #[error("another program uses port {0}")]
    PortInUse(u16),
    #[error("somebody else has started Splash: {0}")]
    StartedElsewhere(Holder),
    /// The app sets it itself, or it would open the server to others.
    #[error("the flag {0} is not allowed for Splash")]
    FlagNotAllowed(String),

    #[error("{}", too_little_memory(*.required, *.budget, *.context))]
    TooLittleMemory {
        required: u64,
        budget: u64,
        context: Option<u64>,
    },
    #[error("Splash does not accept a setting of the entry")]
    BadSetting,
    #[error("Splash cannot run this model")]
    BadModel,
    #[error("Splash does not work on this Mac")]
    BadDevice,
    #[error("Splash is being updated")]
    Updating,
    #[error("the installation of Splash is not complete")]
    BadInstallation,
    #[error("Splash has given up after several crashes")]
    GaveUp,
    #[error("Splash could not load the model")]
    NotLoaded,
    #[error("Splash crashed")]
    Crashed,
    #[error("Splash ended for an unknown reason")]
    Ended,
    /// Every program that uses the model would get less than the user has chosen.
    #[error("Splash only offers a context of {found} instead of {wanted}")]
    SmallerContext { wanted: u64, found: u64 },
}

impl Problem {
    /// What to type in the terminal to get what is missing. The app never does that itself.
    pub fn remedy(&self) -> Option<String> {
        match self {
            Self::ProgramMissing(_) => Some("brew install incoai/tap/splash".to_owned()),
            // Into the cache of Hugging Face, where Splash looks for it
            Self::DraftMissing(name) if !name.starts_with('/') => {
                Some(format!("brew install hf && hf download {name}"))
            }
            _ => None,
        }
    }
}

fn too_little_memory(required: u64, budget: u64, context: Option<u64>) -> String {
    let gb = |bytes: u64| bytes as f64 / 1e9;
    let mut text = format!(
        "not enough memory: Splash needs {:.1} GB and may use {:.1} GB",
        gb(required),
        gb(budget)
    );
    if let Some(context) = context {
        text += &format!(" with a context of {context}");
    }
    text
}

impl Display for Holder {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let model = self.model.as_deref().unwrap_or("an unknown model");
        write!(f, "{model} on port {}", self.port)?;
        match self.pid {
            Some(pid) => write!(f, ", process {pid}"),
            None => Ok(()),
        }
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        let memory = refusal.required_bytes.zip(refusal.budget_bytes);
        let reason = match (refusal.kind.as_str(), memory) {
            (_, Some((required, budget))) if required > budget => Problem::TooLittleMemory {
                required,
                budget,
                context: refusal.plan_context_tokens.filter(|&context| context > 0),
            }
            .into(),
            ("configuration", _) => Problem::BadSetting.into(),
            ("model", _) => Problem::BadModel.into(),
            ("device", _) => Problem::BadDevice.into(),
            ("upgrade", _) => Problem::Updating.into(),
            ("install", _) => Problem::BadInstallation.into(),
            ("stopped", _) => Problem::GaveUp.into(),
            _ => Problem::NotLoaded.into(),
        };
        Self {
            reason,
            // In its own words, for whoever wants to know more
            log: llama_log::last_lines(&refusal.message),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Stopped,
    Loading {
        /// Done and all steps of the warm-up, after the model itself is loaded
        steps: Option<(u64, u64)>,
        running_for: Option<Duration>,
    },
    Ready {
        /// What Splash really offers
        context: Option<u64>,
    },
    /// The part that computes has crashed, and Splash starts it again.
    Recovering,
    Failed(Failure),
    /// It should be ready, but it does not answer.
    Silent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Of the Splash that belongs to the app
    pub state: State,
    pub pid: Option<u32>,
    /// The name with which it was started. Not the alias
    pub model: Option<String>,
    /// Every other Splash, on whatever port
    pub others: Vec<Holder>,
    /// The ports of those among them that cannot answer yet
    pub others_loading: Vec<u16>,
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Between two looks at a server that loads
    pub poll: Duration,
    /// Between two looks at a server that stops
    pub stop_poll: Duration,
    /// Until a process exists after launchd was told to start it
    pub appear: Duration,
    /// A start may take as long as it wants, but not this long without any sign of progress. The first
    /// one after an update prepares Splash itself and needs about three minutes.
    pub stall: Duration,
    /// Longer than [`EXIT_TIMEOUT`], after which launchd itself ends the process
    pub stop: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(500),
            stop_poll: Duration::from_millis(200),
            appear: Duration::from_secs(5),
            stall: Duration::from_secs(10 * 60),
            stop: Duration::from_secs(EXIT_TIMEOUT + 10),
        }
    }
}

/// How waiting for a new server ended.
enum Ended {
    Ready(Option<u32>),
    Cancelled,
    /// Somebody else started another server. Everything belongs to them now.
    TakenOver,
    /// Somebody else stopped the server.
    StoppedOutside,
    Failed(Failure),
}

#[derive(Debug, PartialEq, Eq)]
enum Readiness {
    Ready,
    NotReady,
    Silent,
}

#[derive(Debug, Clone)]
pub struct Splash {
    paths: Paths,
    launchctl: Launchctl,
    port: u16,
    timing: Timing,
    /// The last process of the service that was seen. Says nothing about the state, only whether the
    /// reason for a failure in the files of Splash belongs to it.
    last: Arc<Mutex<Option<u32>>>,
}

impl Splash {
    /// The program and the port have no default, so a test cannot reach the real server.
    pub fn new(paths: Paths, launchctl: PathBuf, port: u16, timing: Timing) -> Self {
        #[cfg(test)]
        assert!(
            ![PORT, 8080, 1234, 11434].contains(&port),
            "tests need a port of their own"
        );
        Self {
            paths,
            launchctl: Launchctl::new(launchctl),
            port,
            timing,
            last: Arc::default(),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Changes nothing.
    pub fn status(&self) -> Result<Status, Failure> {
        let service = self.service()?;
        let pid = service.and_then(|service| service.pid);
        let mut others = runtime::holders(&self.paths.splash_runtime());
        let is_own = |holder: &Holder| {
            pid.is_some() && (holder.pid == pid || holder.pid.is_none() && holder.port == self.port)
        };
        let own = others.iter().position(is_own);
        let own = own.map(|index| others.remove(index));
        let state = match (service, pid) {
            (None, _) => State::Stopped,
            (Some(service), None) => self.ended_state(service),
            (Some(_), Some(pid)) => self.running_state(pid, own.is_some())?,
        };
        let is_loading = |holder: &&Holder| {
            let pid = holder.pid;
            pid.is_some_and(|pid| !is_ready(&self.paths, holder.port, pid))
        };
        let loading = others.iter().filter(is_loading);
        Ok(Status {
            state,
            pid,
            model: own.and_then(|own| own.model),
            others_loading: loading.map(|holder| holder.port).collect(),
            others,
        })
    }

    /// Which of these entries the Splash of the app runs. An entry that was changed since the start is
    /// another one.
    pub fn entry<'a>(&self, entries: impl IntoIterator<Item = &'a Entry>) -> Option<&'a Entry> {
        self.service().ok()??.pid?;
        let agent = fs::read(self.paths.splash_agent()).ok()?;
        let is_it = |entry: &&Entry| {
            let plist = self.plist(entry).map(String::into_bytes);
            plist.as_ref() == Some(&agent)
        };
        entries.into_iter().find(is_it)
    }

    /// The entry that the app has started last, and whether it still has the same settings. Only says
    /// something about the running Splash if the app has one.
    pub fn started<'a>(
        &self,
        entries: impl IntoIterator<Item = &'a Entry>,
    ) -> Option<(&'a Entry, bool)> {
        let agent = fs::read_to_string(self.paths.splash_agent()).ok()?;
        let mut changed = None;
        for entry in entries {
            if self.plist(entry).as_ref() == Some(&agent) {
                return Some((entry, true));
            }
            let Some(file) = entry.runner.file().and_then(Path::to_str) else {
                continue;
            };
            // Another program can have the same file.
            let is_splash = matches!(entry.runner, Runner::Splash { .. });
            if is_splash && agent.contains(&format!("<string>{}</string>", escaped(file))) {
                changed = changed.or(Some((entry, false)));
            }
        }
        changed
    }

    /// Whether the Splash of the app has given the memory of its model back, because nobody has asked
    /// anything for a while. The next question loads it again. `false` if it does not say it.
    ///
    /// Asks Splash for a long text, so this is not a part of [`Self::status`].
    pub fn has_released(&self) -> bool {
        work(self.port).is_some_and(|work| work.has_released)
    }

    fn running_state(&self, pid: u32, has_lock: bool) -> Result<State, Failure> {
        let record = self.record(pid).filter(|_| has_lock);
        let loading = |steps| State::Loading {
            steps,
            running_for: launchd::running_for(pid),
        };
        let Some(record) = record else {
            return Ok(loading(None));
        };
        let is_ready = match record.phase.as_str() {
            "starting" | "loading" => return Ok(loading(None)),
            "warming" => {
                let steps = record
                    .warmup
                    .map(|warmup| (warmup.steps_done, warmup.steps));
                return Ok(loading(steps));
            }
            "recovering" => return Ok(State::Recovering),
            "failed" => return Ok(State::Failed(self.why(Some(record), None, 0))),
            phase => phase == "ready",
        };
        Ok(match self.readiness()? {
            Readiness::Ready => State::Ready {
                context: self.context()?,
            },
            Readiness::NotReady if is_ready => State::Recovering,
            Readiness::Silent if is_ready => State::Silent,
            // A phase of a newer version
            Readiness::NotReady | Readiness::Silent => loading(None),
        })
    }

    /// Nothing runs, but launchd still knows the service. Did the last run end well?
    fn ended_state(&self, service: Service) -> State {
        if was_asked_to_stop(service.last_exit) {
            return State::Stopped;
        }
        let last = *self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let record = last.and_then(|pid| self.record(pid));
        State::Failed(self.why(record, service.last_exit, 0))
    }

    /// Starts the model of `entry` and waits until it is ready. An earlier Splash of the app is
    /// stopped first.
    ///
    /// Does not look at the other programs: whoever calls this has to make sure that no other large
    /// model is loaded.
    pub fn start(
        &self,
        entry: &Entry,
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Outcome, Failure> {
        let _lock = control::lock(&self.paths)?;
        let Some(status) = self.check(entry, false)? else {
            return Ok(Outcome::Ready);
        };
        // Before the old model is stopped
        if let Some(other) = status.others.into_iter().next() {
            return Err(Problem::StartedElsewhere(other).into());
        }
        let started = self.start_checked(entry, cancel, progress)?;
        Ok(started.0)
    }

    /// Everything that can be checked while the old model is still running. The result is the
    /// state before the start, or `None` if this model already runs and must not start `again`.
    pub(crate) fn check(&self, entry: &Entry, again: bool) -> Result<Option<Status>, Failure> {
        let Runner::Splash { file } = &entry.runner else {
            return Err(Problem::OtherRunner.into());
        };
        if !self.paths.splash.is_file() {
            return Err(Problem::ProgramMissing(self.paths.splash.clone()).into());
        }
        // The form refuses them already, but the list can also be written by hand.
        if let Some(flag) = entry
            .extra_flags
            .iter()
            .find(|flag| refused_by_splash(flag))
        {
            let name = flag.split_once('=').map_or(flag.as_str(), |(name, _)| name);
            return Err(Problem::FlagNotAllowed(name.to_owned()).into());
        }
        let info = read_model(file)?;
        if let Some(missing) = missing_part(file) {
            return Err(Reason::FileMissing(missing).into());
        }
        self.check_draft(entry, info.architecture.as_deref())?;

        let status = self.status()?;
        self.check_port(&status)?;
        let is_same = matches!(status.state, State::Ready { .. })
            && fs::read(self.paths.splash_agent()).ok()
                == self.plist(entry).map(String::into_bytes);
        Ok((again || !is_same).then_some(status))
    }

    /// No other program may have the port. Splash itself would notice it too, but only after the old model
    /// was stopped. Another Splash is a matter of whoever starts this one.
    fn check_port(&self, status: &Status) -> Result<(), Failure> {
        let is_splash = status.others.iter().any(|other| other.port == self.port);
        if status.pid.is_none() && !is_splash && self.is_port_taken()? {
            return Err(Problem::PortInUse(self.port).into());
        }
        Ok(())
    }

    /// What is missing on this Mac for every model that the app offers in Splash. Only looks for some
    /// files, so it can be asked all the time.
    pub fn lacks(&self) -> Option<Problem> {
        if !self.paths.splash.is_file() {
            return Some(Problem::ProgramMissing(self.paths.splash.clone()));
        }
        let cache = self.paths.hugging_face_cache();
        let missing = DRAFTS
            .iter()
            .find(|(_, drafts)| !drafts.iter().any(|draft| is_in_cache(&cache, draft)));
        missing.map(|(_, drafts)| Problem::DraftMissing(drafts[0].to_owned()))
    }

    fn check_draft(&self, entry: &Entry, architecture: Option<&str>) -> Result<(), Failure> {
        let mut flags = entry.extra_flags.iter();
        let chosen = flags.find_map(|flag| match flag.strip_prefix("--draft-model") {
            Some("") => Some(None),
            Some(rest) => rest.strip_prefix('=').map(Some),
            None => None,
        });
        if let Some(chosen) = chosen {
            let chosen = chosen.or_else(|| flags.next().map(String::as_str));
            let folder = PathBuf::from(chosen.unwrap_or_default());
            return match is_draft(&folder) {
                true => Ok(()),
                false => Err(Problem::DraftMissing(folder.display().to_string()).into()),
            };
        }
        let drafts = DRAFTS.iter().find(|(name, _)| Some(*name) == architecture);
        let Some((_, drafts)) = drafts else {
            return Ok(());
        };
        let cache = self.paths.hugging_face_cache();
        if drafts.iter().any(|draft| is_in_cache(&cache, draft)) {
            return Ok(());
        }
        Err(Problem::DraftMissing(drafts[0].to_owned()).into())
    }

    /// The second half of [`Self::start`], after everything else has made room for the model.
    ///
    /// After an error or a cancellation nothing is left running, unless somebody else has started
    /// something in the meantime. With the process if the model is ready.
    pub(crate) fn start_checked(
        &self,
        entry: &Entry,
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<(Outcome, Option<u32>), Failure> {
        // Not the one of the check: making room for the model may have taken a while.
        let status = self.status()?;
        self.check_port(&status)?;
        // On whatever port, it is in the same memory.
        if let Some(other) = status.others.into_iter().next() {
            return Err(Problem::StartedElsewhere(other).into());
        }
        // launchd knows each label only once, also if the process has ended.
        if let Some(service) = self.service()? {
            if service.pid.is_some() {
                progress(Phase::StoppingOther);
            }
            self.end()?;
        }
        self.wait_for_port()?;
        if cancel.is_cancelled() {
            return Ok((Outcome::Cancelled, None));
        }

        let ended = self
            .launch(entry, cancel, progress)
            .unwrap_or_else(Ended::Failed);
        let result = match ended {
            Ended::Ready(pid) => return Ok((Outcome::Ready, pid)),
            Ended::TakenOver => return Ok((Outcome::TakenOver, None)),
            Ended::StoppedOutside => Ok((Outcome::TakenOver, None)),
            Ended::Cancelled => Ok((Outcome::Cancelled, None)),
            Ended::Failed(failure) => Err(failure),
        };
        progress(Phase::CleaningUp);
        self.end()?;
        result
    }

    /// Stops the Splash of the app. Does nothing if none is running, and never stops another one.
    pub fn stop(&self) -> Result<(), Failure> {
        let _lock = control::lock(&self.paths)?;
        self.end()
    }

    /// Ends the service and waits until its process is gone, because only then the memory is free.
    pub(crate) fn end(&self) -> Result<(), Failure> {
        let Some(service) = self.service()? else {
            return Ok(());
        };
        let start = Instant::now();
        // It can say "in progress" although everything works, so only the state counts.
        let asked = self.launchctl.bootout(&self.agent());
        loop {
            let now = self.service()?;
            if now
                .and_then(|now| now.pid)
                .is_some_and(|pid| Some(pid) != service.pid)
            {
                // Somebody else has started it again.
                return Ok(());
            }
            if now.is_none() && !service.pid.is_some_and(runtime::is_alive) {
                return Ok(());
            }
            if start.elapsed() >= self.timing.stop {
                let log = asked.err().map(|error| error.to_string());
                return Err(Failure {
                    reason: Reason::NotStopped,
                    log: log.into_iter().collect(),
                });
            }
            thread::sleep(self.timing.stop_poll);
        }
    }

    /// Ends the process of a start, but not another one that somebody has started since. If it has ended
    /// by itself, launchd only has to forget it.
    pub(crate) fn take_back(&self, pid: u32) -> Result<(), Failure> {
        match self.service()? {
            Some(service) if service.pid.is_none_or(|now| now == pid) => self.end(),
            _ => Ok(()),
        }
    }

    /// Ends a Splash that somebody else has started. Only after a yes of the user.
    ///
    /// Asks it to stop like Control-C in its terminal, and never forces it. If another one has its
    /// place by now, that one is left alone.
    pub(crate) fn end_other(&self, other: &Holder) -> Result<(), Failure> {
        let folder = self.paths.splash_runtime();
        let is_there = || runtime::holders(&folder).contains(other);
        let Some(pid) = other.pid.filter(|_| is_there()) else {
            return Ok(());
        };
        runtime::ask_to_stop(pid).map_err(|error| Reason::System(error.to_string()))?;
        let start = Instant::now();
        while is_there() || runtime::is_alive(pid) {
            if start.elapsed() >= self.timing.stop {
                return Err(Reason::NotStopped.into());
            }
            thread::sleep(self.timing.stop_poll);
        }
        Ok(())
    }

    /// The files of every model that a Splash uses, loads or has only put aside, whoever has started
    /// it. `None` if not every Splash says it.
    pub(crate) fn used_files(&self) -> Option<Vec<PathBuf>> {
        let status = self.status().ok()?;
        let running = status.others.len() + usize::from(status.pid.is_some());
        if running == 0 {
            return Some(Vec::new());
        }
        let used = runtime::used_models(&self.paths.splash_models())?;
        // One that has just started does not say it yet.
        (used.len() >= running).then(|| used.into_iter().flatten().collect())
    }

    /// Tells launchd to start the server and watches it.
    fn launch(
        &self,
        entry: &Entry,
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Ended, Failure> {
        let log = self.paths.splash_log();
        shorten_log(&log).map_err(|error| cannot_write(&log, &error))?;
        let log_start = llama_log::end(&log);
        self.write_agent(entry)?;
        let former = runtime::record(&self.paths.splash_runtime(), self.port);
        progress(Phase::Loading);
        self.launchctl.bootstrap(&self.agent())?;

        let start = Instant::now();
        let mut pid = None;
        let mut steps = None;
        let mut seen = None;
        let mut changed = start;
        loop {
            if cancel.is_cancelled() {
                return Ok(Ended::Cancelled);
            }
            let Some(service) = self.service()? else {
                // launchd has forgotten it, so somebody has stopped it.
                return Ok(Ended::TakenOver);
            };
            match (pid, service.pid) {
                (Some(old), Some(new)) if old != new => return Ok(Ended::TakenOver),
                (_, Some(new)) => pid = Some(new),
                (None, None)
                    if was_asked_to_stop(service.last_exit)
                        && start.elapsed() < self.timing.appear =>
                {
                    thread::sleep(self.timing.poll);
                    continue;
                }
                (_, None) => {
                    let record = runtime::record(&self.paths.splash_runtime(), self.port);
                    // Without a look at the process, a new text has to be enough.
                    let is_new = |record: &Record| match pid {
                        Some(pid) => record.pid == pid,
                        None => Some(record) != former.as_ref(),
                    };
                    let record = record.filter(is_new);
                    let has_failed = record.as_ref().is_some_and(|r| r.failure.is_some());
                    if pid.is_some() && was_asked_to_stop(service.last_exit) && !has_failed {
                        return Ok(Ended::StoppedOutside);
                    }
                    let failure = self.why(record, service.last_exit, log_start);
                    return Ok(Ended::Failed(failure));
                }
            }

            let record = pid.and_then(|pid| self.record(pid));
            let look = Some((record.clone(), llama_log::end(&log)));
            if look != seen {
                seen = look;
                changed = Instant::now();
            }
            match record.as_ref().map(|record| record.phase.as_str()) {
                Some("failed") => {
                    return Ok(Ended::Failed(self.why(record, None, log_start)));
                }
                Some("warming") => {
                    let now = record.and_then(|record| record.warmup);
                    if let Some(warmup) = now.filter(|_| now != steps) {
                        progress(Phase::WarmingUp {
                            done: warmup.steps_done,
                            steps: warmup.steps,
                        });
                        steps = now;
                    }
                }
                Some("ready") if self.readiness()? == Readiness::Ready => {
                    let context = self.context()?;
                    // The answer is only worth something if the process is still the same.
                    if self.service()?.and_then(|service| service.pid) != pid {
                        continue;
                    }
                    return Ok(match context {
                        Some(found) if found < entry.context => {
                            let wanted = entry.context;
                            let problem = Problem::SmallerContext { wanted, found };
                            Ended::Failed(problem.into())
                        }
                        _ => Ended::Ready(pid),
                    });
                }
                _ => {}
            }
            if changed.elapsed() >= self.timing.stall {
                return Ok(Ended::Failed(Failure {
                    reason: Reason::TimedOut,
                    log: log_lines(&log, log_start),
                }));
            }
            thread::sleep(self.timing.poll);
        }
    }

    /// What Splash says about its failure, else what its end looks like. Its last lines follow.
    fn why(&self, record: Option<Record>, exit: Option<Exit>, log_start: u64) -> Failure {
        let refusal = record.and_then(|record| record.failure);
        let mut failure = match (refusal, exit) {
            (Some(refusal), _) if refusal.kind == "port" => Failure {
                reason: Problem::PortInUse(self.port).into(),
                log: llama_log::last_lines(&refusal.message),
            },
            (Some(refusal), _) => Failure::from(refusal),
            // A signal without anybody who has asked for it, mostly because the memory is full
            (None, Some(Exit::Signal(_))) => Problem::Crashed.into(),
            (None, _) => Problem::Ended.into(),
        };
        let lines = log_lines(&self.paths.splash_log(), log_start);
        let is_new = |line: &String| !failure.log.contains(line);
        let lines: Vec<String> = lines.into_iter().filter(is_new).collect();
        failure.log.extend(lines);
        failure
    }

    fn agent(&self) -> Agent {
        Agent {
            plist: self.paths.splash_agent(),
            label: LABEL.to_owned(),
            log: Some(self.paths.splash_log()),
            restart_delay: Duration::ZERO,
        }
    }

    /// `None` if launchd does not know the service, which is normal while nothing runs.
    fn service(&self) -> Result<Option<Service>, Failure> {
        // Without the file, the app has never started one, and launchd does not have to be asked.
        if !self.paths.splash_agent().exists() {
            return Ok(None);
        }
        let service = match self.launchctl.service(&self.agent()) {
            Ok(service) => service,
            Err(LaunchdError::NotLoaded(_)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if service.pid.is_some() {
            *self.last.lock().unwrap_or_else(PoisonError::into_inner) = service.pid;
        }
        Ok(Some(service))
    }

    /// Only if this process has written it. Else it is left over from another one.
    fn record(&self, pid: u32) -> Option<Record> {
        let record = runtime::record(&self.paths.splash_runtime(), self.port)?;
        (record.pid == pid).then_some(record)
    }

    fn readiness(&self) -> Result<Readiness, Failure> {
        Ok(match http::get(self.port, "/ready").map_err(system)? {
            Answer::Status { code: 200, .. } => Readiness::Ready,
            Answer::Status { .. } => Readiness::NotReady,
            Answer::Closed | Answer::Silent => Readiness::Silent,
        })
    }

    /// The context that every program gets. Splash chooses a smaller one if the memory is not enough.
    fn context(&self) -> Result<Option<u64>, Failure> {
        let answer = http::get(self.port, "/v1/models").map_err(system)?;
        let Answer::Status { code: 200, body } = answer else {
            return Ok(None);
        };
        Ok(body["data"][0]["context_length"].as_u64())
    }

    fn is_port_taken(&self) -> Result<bool, Failure> {
        let answer = http::get(self.port, "/ready").map_err(system)?;
        Ok(answer != Answer::Closed)
    }

    /// The port is free as soon as the old server is gone, unless another program was waiting.
    fn wait_for_port(&self) -> Result<(), Failure> {
        let start = Instant::now();
        while self.is_port_taken()? {
            if start.elapsed() >= self.timing.appear {
                return Err(Problem::PortInUse(self.port).into());
            }
            thread::sleep(self.timing.stop_poll);
        }
        Ok(())
    }

    fn write_agent(&self, entry: &Entry) -> Result<(), Failure> {
        let path = self.paths.splash_agent();
        let text = self.plist(entry);
        let text = text.ok_or_else(|| Reason::System("a path cannot be written as text".into()))?;
        let written = fs::create_dir_all(&self.paths.app_support).and_then(|()| {
            // launchd refuses a file that others may change.
            let permissions = Permissions::from_mode(0o644);
            Pending::create(&path, text.as_bytes(), Some(permissions))?.commit()
        });
        written.map_err(|error| cannot_write(&path, &error).into())
    }

    /// `None` for a path that cannot be written as text
    fn plist(&self, entry: &Entry) -> Option<String> {
        let arguments: String = self
            .arguments(entry)?
            .iter()
            .map(|argument| format!("\t\t<string>{}</string>\n", escaped(argument)))
            .collect();
        let log = self.paths.splash_log();
        let log = escaped(log.to_str()?);
        Some(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Written by LlmManager at every start of a model in Splash. Changes are lost. -->
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
{arguments}	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>ExitTimeOut</key>
	<integer>{EXIT_TIMEOUT}</integer>
	<key>StandardOutPath</key>
	<string>{log}</string>
	<key>StandardErrorPath</key>
	<string>{log}</string>
</dict>
</plist>
"#
        ))
    }

    /// The own ones come last, because Splash takes the last value of a flag.
    fn arguments(&self, entry: &Entry) -> Option<Vec<String>> {
        let Runner::Splash { file } = &entry.runner else {
            return None;
        };
        let mut arguments = vec![self.paths.splash.to_str()?.to_owned(), "serve".to_owned()];
        arguments.extend(entry.extra_flags.iter().cloned());
        for (flag, value) in [
            ("--model", model_id(&self.paths, entry)),
            ("--model-dir", file.to_str()?.to_owned()),
            ("--served-model-name", entry.alias.clone()),
            ("--max-context", entry.context.to_string()),
            ("--host", "127.0.0.1".to_owned()),
            ("--port", self.port.to_string()),
        ] {
            arguments.extend([flag.to_owned(), value]);
        }
        Some(arguments)
    }
}

/// Whether a Splash runs the model of this entry, as far as it says so
pub(crate) fn runs(paths: &Paths, entry: &Entry) -> bool {
    let id = model_id(paths, entry);
    let holders = runtime::holders(&paths.splash_runtime());
    let mut models = holders.iter().map(|holder| holder.model.as_ref());
    models.any(|model| model.is_none_or(|model| *model == id))
}

/// The port and the process of the Splash that has the model of this entry, whoever has started it,
/// and whether it can answer
pub(crate) fn serving(paths: &Paths, entry: &Entry) -> Option<(u16, u32, bool)> {
    let id = model_id(paths, entry);
    let holders = runtime::holders(&paths.splash_runtime());
    let holder = holders
        .into_iter()
        .find(|h| h.model.as_ref() == Some(&id))?;
    let pid = holder.pid?;
    Some((holder.port, pid, is_ready(paths, holder.port, pid)))
}

pub(crate) fn is_ready(paths: &Paths, port: u16, pid: u32) -> bool {
    let record = runtime::record(&paths.splash_runtime(), port);
    record.is_some_and(|record| record.pid == pid && record.phase == "ready")
}

/// What the Splash on this port says about its work. Only `/status` knows it, which is long.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Work {
    /// The memory of the model is free until the next question.
    pub has_released: bool,
    /// Whether it works on a question of anybody. `None` if it is too busy to look
    pub is_busy: Option<bool>,
    /// How many questions there were so far. The same applies here.
    pub questions: Option<u64>,
    /// How often the part that computes was started again after a crash
    pub restarts: Option<u64>,
    /// It has crashed and is not there again.
    pub is_recovering: bool,
}

pub(crate) fn work(port: u16) -> Option<Work> {
    let Ok(Answer::Status { code: 200, body }) = http::get(port, "/status") else {
        return None;
    };
    let transport = &body["transport"];
    // It then repeats what it has said before.
    let is_old = transport["status_stale"] == true;
    let requests = body["active_requests"].as_array();
    Some(Work {
        has_released: body["weights"]["released"] == true,
        is_busy: requests.filter(|_| !is_old).map(|all| !all.is_empty()),
        questions: body["requests"]["submitted"].as_u64().filter(|_| !is_old),
        restarts: transport["restarts"].as_u64(),
        is_recovering: transport["recovering"] == true,
    })
}

/// Whether this process has given up: after several crashes in a row, Splash ends by itself.
pub(crate) fn has_given_up(paths: &Paths, port: u16, pid: u32) -> bool {
    let record = runtime::record(&paths.splash_runtime(), port);
    record.is_some_and(|record| record.pid == pid && record.phase == "failed")
}

/// Name and version of the Splash in this process, which can be older than the installed one
pub(crate) fn version(pid: u32) -> Option<String> {
    version_of(&mac::program(pid)?)
}

/// Splash brings its own Python, and a file with its version is some folders above it.
fn version_of(program: &Path) -> Option<String> {
    let mut folders = program.ancestors().skip(1).take(4);
    let release = folders.find_map(|folder| fs::read(folder.join("release.json")).ok())?;
    let release: Value = serde_json::from_slice(&release).ok()?;
    Some(format!("Splash {}", release["version"].as_str()?))
}

/// Whether the same process still serves on this port
pub(crate) fn is_serving(paths: &Paths, port: u16, pid: u32) -> bool {
    let holders = runtime::holders(&paths.splash_runtime());
    let mut holders = holders.iter();
    holders.any(|holder| holder.port == port && holder.pid == Some(pid))
}

/// The name that Splash gives the model: the one at Hugging Face, as far as the folder of LM Studio
/// tells it. Programs can use it as well as the alias.
pub(crate) fn model_id(paths: &Paths, entry: &Entry) -> String {
    let file = entry.runner.file();
    let known = file.and_then(|file| hugging_face_id(&paths.lmstudio_models, file));
    known.unwrap_or_else(|| format!("local/{}", entry.key))
}

/// Whether a Splash that was started with this name runs the model. Only for a file in the folder of LM
/// Studio, because only there the path tells the name.
pub fn has_name(model: &Model, name: &str) -> bool {
    let file = model.files.first().map(|file| file.path.as_path());
    let file = file.filter(|_| model.source == Source::LmStudio);
    // The folder of a model is inside the one of its publisher.
    let folder = file.and_then(|file| Some((file.ancestors().nth(3)?, file)));
    let own = folder.and_then(|(folder, file)| hugging_face_id(folder, file));
    own.is_some_and(|own| own == name)
}

/// `unsloth/Qwen4-35B-A3B-GGUF:UD-IQ3_XXS` for
/// `unsloth/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B-UD-IQ3_XXS-00001-of-00002.gguf`
fn hugging_face_id(models: &Path, file: &Path) -> Option<String> {
    let inside = file.strip_prefix(models).ok()?;
    let parts: Option<Vec<&str>> = inside.iter().map(OsStr::to_str).collect();
    let [publisher, repo, .., name] = parts?[..] else {
        return None;
    };
    let name = stem(name, "gguf")?;
    let name = split_name(name).map_or(name, |(base, ..)| base);
    let id = match split_quantization(name) {
        (_, Some(quantization)) => format!("{publisher}/{repo}:{quantization}"),
        (_, None) => format!("{publisher}/{repo}"),
    };
    let is_allowed = |c: char| c.is_ascii_alphanumeric() || "._-/:".contains(c);
    id.chars().all(is_allowed).then_some(id)
}

/// The first part of a divided model that is not there
fn missing_part(file: &Path) -> Option<PathBuf> {
    let name = file.file_name()?.to_str()?;
    let (base, _, count) = split_name(stem(name, "gguf")?)?;
    let extension = file.extension()?.to_str()?;
    (1..=count)
        .map(|part| file.with_file_name(format!("{base}-{part:05}-of-{count:05}.{extension}")))
        .find(|part| !part.is_file())
}

/// Whether the cache of Hugging Face has the whole model. A download that was stopped has the name of
/// the version already, but not the files.
fn is_in_cache(cache: &Path, model: &str) -> bool {
    let folder = cache.join(format!("models--{}", model.replace('/', "--")));
    let version = fs::read_to_string(folder.join("refs/main")).unwrap_or_default();
    let version = version.trim();
    !version.is_empty() && is_draft(&folder.join("snapshots").join(version))
}

fn is_draft(folder: &Path) -> bool {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    // The files are links, so the target has to be there as well.
    let is_weight =
        |path: PathBuf| path.extension().is_some_and(|e| e == "safetensors") && path.is_file();
    folder.join("config.json").is_file() && files.map(|file| file.path()).any(is_weight)
}

fn was_asked_to_stop(exit: Option<Exit>) -> bool {
    match exit {
        None | Some(Exit::Signal(2 | 15)) => true,
        Some(Exit::Code(code)) => WAS_ASKED_TO_STOP.contains(&code),
        Some(Exit::Signal(_)) => false,
    }
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// Keeps the end of a log that has become long. Only while nothing writes into it.
fn shorten_log(log: &Path) -> io::Result<()> {
    if let Some(folder) = log.parent() {
        fs::create_dir_all(folder)?;
    }
    if llama_log::end(log) <= MAX_LOG_BYTES {
        return Ok(());
    }
    let end = llama_log::since(log, 0)?;
    let end = end.split_once('\n').map_or("", |(_, lines)| lines);
    atomic_file::write(log, end.as_bytes())
}

fn log_lines(log: &Path, start: u64) -> Vec<String> {
    llama_log::last_lines(&llama_log::since(log, start).unwrap_or_default())
}

fn system(error: io::Error) -> Reason {
    Reason::System(error.to_string())
}

fn cannot_write(path: &Path, error: &io::Error) -> Reason {
    Reason::System(format!("cannot write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests;
