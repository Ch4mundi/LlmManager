//! Starts, switches and stops GGUF models with llama-server.
//!
//! The server belongs to launchd, not to the app: the LaunchAgent of the terminal commands runs
//! `llama-serve`, which starts the model whose key is in the `selected` file. The state is
//! always read from launchd and the port and never remembered, so `llm-start` and `llm-stop`
//! show up here as well.
//!
//! The app starts and stops it only through [`crate::control::Control`], which also makes sure that
//! no second model is loaded.
//!
//! Everything here starts programs or waits, so call it in `spawn_blocking`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::atomic_file;
#[cfg(test)]
use crate::control;
use crate::control::{Cancel, Failure, Outcome, Phase, Reason};
use crate::gguf::{GgufError, GgufInfo};
use crate::http::{self, Answer};
use crate::import_zsh::{self, Notice};
use crate::launchd::{self, Agent, Exit, Launchctl, LaunchdError, Service, Signal};
use crate::llama_log::{self, LogReason};
use crate::memory::Setup;
use crate::paths::Paths;
use crate::registry::{Entry, Runner};

/// More restarts than this while stopping mean that something else keeps the server alive.
const MAX_RESTARTS: usize = 3;
/// How often a server may name another model before it counts. In the first moments, the answer
/// can come from another program on the port.
const MAX_WRONG_ANSWERS: usize = 2;

impl From<LogReason> for Reason {
    fn from(reason: LogReason) -> Self {
        match reason {
            LogReason::FileMissing(path) => Self::FileMissing(path),
            LogReason::FileDamaged => Self::FileDamaged,
            LogReason::UnknownFlag(flag) => Self::UnknownFlag(flag),
            LogReason::BadFlag { flag, message } => Self::BadFlag { flag, message },
            LogReason::PortInUse => Self::PortInUse,
            LogReason::OutOfMemory => Self::OutOfMemory,
            LogReason::UnknownArchitecture(name) => Self::UnknownArchitecture(name),
            LogReason::NotLoaded => Self::NotLoaded,
        }
    }
}

impl From<LaunchdError> for Reason {
    fn from(error: LaunchdError) -> Self {
        match error {
            LaunchdError::NoAgent { .. } => Self::NoAgent,
            LaunchdError::NotLoaded(_) => Self::AgentNotLoaded,
            error => Self::System(error.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Stopped,
    Loading {
        /// Since the start of the process
        running_for: Option<Duration>,
    },
    Ready {
        alias: String,
    },
    /// The process runs, but it does not answer. This happens if the Mac has no memory left.
    Silent,
    /// Ended by a crash. launchd starts it again within its restart delay.
    Crashed,
    /// The last start ended with an error, and nothing runs.
    Failed(Failure),
    /// Another program uses the port. It is never stopped.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    pub pid: Option<u32>,
    /// Key of the model that `llama-serve` was told to start
    pub key: Option<String>,
    /// The loaded model file, if the server says it
    pub file: Option<PathBuf>,
}

impl Status {
    /// The entry that is running or loading.
    ///
    /// Several entries can have the same alias. Then the selected one counts, else the first. If
    /// the alias or the key was changed after the start, the file still tells the entry.
    pub fn entry<'a>(&self, entries: impl IntoIterator<Item = &'a Entry>) -> Option<&'a Entry> {
        let key = self.key.as_deref();
        match &self.state {
            State::Stopped | State::Other => None,
            State::Ready { alias } => {
                let entries: Vec<&Entry> = entries
                    .into_iter()
                    .filter(|entry| is_llama_cpp(entry))
                    .collect();
                let is_selected = |entry: &&&Entry| Some(entry.key.as_str()) == key;
                let has_file = |entry: &&&Entry| match (&entry.runner, &self.file) {
                    (Runner::LlamaCpp { file }, Some(loaded)) => file == loaded,
                    _ => false,
                };
                let has_alias = |entry: &&&Entry| entry.alias == *alias;
                let fitting = || entries.iter().filter(has_alias);
                let same_file = || entries.iter().filter(has_file);
                let only = || match same_file().count() {
                    1 => same_file().next(),
                    // One of them, but nobody knows which.
                    _ => None,
                };
                let entry = fitting()
                    .find(is_selected)
                    .or_else(|| same_file().find(is_selected))
                    // Another entry may have got the alias in the meantime.
                    .or_else(|| fitting().find(has_file))
                    .or_else(only)
                    .or_else(|| fitting().next());
                entry.copied()
            }
            State::Loading { .. } | State::Silent | State::Crashed | State::Failed(_) => entries
                .into_iter()
                .find(|entry| is_llama_cpp(entry) && Some(entry.key.as_str()) == key),
        }
    }
}

fn is_llama_cpp(entry: &Entry) -> bool {
    matches!(entry.runner, Runner::LlamaCpp { .. })
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Between two looks at a server that loads
    pub poll: Duration,
    /// Between two looks at a server that stops
    pub stop_poll: Duration,
    /// Until a process exists after launchd was told to start it
    pub appear: Duration,
    pub ready: Duration,
    /// After SIGTERM, before SIGKILL
    pub terminate: Duration,
    /// After SIGKILL, before giving up
    pub kill: Duration,
    /// Added to the restart delay of launchd
    pub restart_margin: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(500),
            stop_poll: Duration::from_millis(200),
            appear: Duration::from_secs(5),
            ready: Duration::from_secs(300),
            terminate: Duration::from_secs(10),
            kill: Duration::from_secs(5),
            restart_margin: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Health {
    /// Nothing listens on the port.
    Closed,
    Loading,
    Ready,
    Silent,
    /// Something that is no llama-server
    Foreign,
}

/// How waiting for a new server ended.
enum Ended {
    Ready {
        pid: u32,
    },
    Cancelled,
    /// Somebody else started another server. Everything belongs to them now.
    TakenOver,
    /// Somebody else stopped the server.
    StoppedOutside,
    Failed(Failure),
    /// launchd starts the server again if nobody stops it.
    Crashed(Failure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stopped {
    Gone,
    /// It is gone, but somebody else has started a new one.
    Replaced,
}

/// A server that was just started, with what is needed to take the start back
pub(crate) struct Running {
    pid: u32,
    selection: Selection,
}

#[derive(Debug, Clone)]
pub struct LlamaServer {
    paths: Paths,
    launchctl: Launchctl,
    port: u16,
    timing: Timing,
    /// Reading all plist files takes a moment, and they hardly ever change.
    agent: Arc<Mutex<Option<Agent>>>,
    /// The last process that was seen, and when it started. Says nothing about the state, only how
    /// long launchd refuses to start the server again.
    last_start: Arc<Mutex<Option<(u32, Instant)>>>,
    /// The process that was asked last for its model file, and the answer
    file: Arc<Mutex<Option<(u32, PathBuf)>>>,
}

impl LlamaServer {
    /// The program and the port have no default, so a test cannot reach the real server.
    pub fn new(paths: Paths, launchctl: PathBuf, port: u16, timing: Timing) -> Self {
        #[cfg(test)]
        assert!(
            ![8080, 1234, 11434].contains(&port),
            "tests need a port of their own"
        );
        Self {
            paths,
            launchctl: Launchctl::new(launchctl),
            port,
            timing,
            agent: Arc::default(),
            last_start: Arc::default(),
            file: Arc::default(),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Changes nothing.
    pub fn status(&self) -> Result<Status, Failure> {
        let agent = self.agent()?;
        let mut service = self.service(&agent)?;
        let mut health = self.health()?;
        if service.pid.is_none() && health != Health::Closed {
            // It may have been started between the two questions.
            service = self.service(&agent)?;
            health = self.health()?;
        }

        let Some(pid) = service.pid else {
            return Ok(match health {
                Health::Closed => self.ended_status(&agent, service),
                _ => Status {
                    state: State::Other,
                    pid: None,
                    key: None,
                    file: None,
                },
            });
        };
        let state = match health {
            Health::Ready => match self.alias()? {
                Some(alias) => State::Ready { alias },
                None => State::Silent,
            },
            Health::Silent => State::Silent,
            // With another program on the port, the server is about to end with an error.
            Health::Closed | Health::Loading | Health::Foreign => State::Loading {
                running_for: launchd::running_for(pid),
            },
        };
        let is_ready = matches!(state, State::Ready { .. });
        Ok(Status {
            state,
            pid: Some(pid),
            key: self.selected_key(),
            file: is_ready.then(|| self.loaded_file(pid)).flatten(),
        })
    }

    /// Whether the last server that has ended did so by a crash. launchd has started the present
    /// one then.
    pub(crate) fn has_crashed(&self) -> Result<bool, Failure> {
        let agent = self.agent()?;
        Ok(self.service(&agent)?.has_crashed())
    }

    /// Nothing runs. Did the last run end well?
    fn ended_status(&self, agent: &Agent, service: Service) -> Status {
        let mut key = self.selected_key();
        let state = match service.last_exit {
            Some(exit) if exit.is_crash() => State::Crashed,
            Some(Exit::Code(code)) if code != 0 => {
                let run = agent.log.as_deref().map(llama_log::last_run);
                let run = run.and_then(Result::ok).unwrap_or_default();
                if llama_log::was_stopped(&run) {
                    State::Stopped
                } else {
                    // `selected` has its former value back after a failed start.
                    key = llama_log::started_key(&run).map(str::to_owned);
                    State::Failed(failure(&run, Reason::Ended))
                }
            }
            // A signal such as SIGTERM: somebody has stopped it.
            _ => State::Stopped,
        };
        Status {
            state,
            pid: None,
            key,
            file: None,
        }
    }

    /// [`Self::check`] and [`Self::start_checked`] together, without a look at the other programs.
    #[cfg(test)]
    pub fn start(
        &self,
        entry: &Entry,
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Outcome, Failure> {
        let _lock = control::lock(&self.paths)?;
        match self.check(entry, false)? {
            Some(_) => {
                let (outcome, _) = self.start_checked(entry, cancel, progress)?;
                Ok(outcome)
            }
            None => Ok(Outcome::Ready),
        }
    }

    /// Everything that can be checked while the old model is still running. The result is the
    /// state before the start, or `None` if this model already runs and must not start `again`.
    pub(crate) fn check(&self, entry: &Entry, again: bool) -> Result<Option<Status>, Failure> {
        check_files(entry)?;
        self.check_zsh_list(entry)?;
        let status = self.status()?;
        match &status.state {
            State::Other => Err(Reason::PortInUse.into()),
            State::Ready { alias }
                if !again && *alias == entry.alias && status.key.as_ref() == Some(&entry.key) =>
            {
                Ok(None)
            }
            _ => Ok(Some(status)),
        }
    }

    /// Starts the model of `entry` and waits until it is ready. Whatever ran before is stopped.
    ///
    /// After an error or a cancellation nothing is left running, and `selected` has its former
    /// value, unless somebody else has changed something in the meantime. The second part of the
    /// result is there if the model is ready.
    pub(crate) fn start_checked(
        &self,
        entry: &Entry,
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<(Outcome, Option<Running>), Failure> {
        let agent = self.agent()?;
        // Not the one of the check: making room for the model may have taken a while.
        let status = self.status()?;
        if status.state == State::Other {
            return Err(Reason::PortInUse.into());
        }

        // Not left to launchd: this way the memory is free before the new model loads, and the
        // last lines of the old server are not taken for those of the new one.
        if status.pid.is_some() || status.state == State::Crashed {
            progress(Phase::StoppingOther);
            if self.end_process(&agent, status.state == State::Crashed)? == Stopped::Replaced {
                return Ok((Outcome::TakenOver, None));
            }
            self.wait_for_port()?;
        }
        if let Some(outcome) = self.wait_for_launchd(&agent, cancel, progress)? {
            return Ok((outcome, None));
        }

        let selection = Selection::write(self.paths.selected_file(), &entry.key)
            .map_err(|error| Reason::NotSelected(error.to_string()))?;
        let ended = self
            .launch(&agent, entry, &selection, cancel, progress)
            .unwrap_or_else(Ended::Failed);
        let (result, crashed) = match ended {
            Ended::Ready { pid } => {
                return Ok((Outcome::Ready, Some(Running { pid, selection })));
            }
            Ended::TakenOver => return Ok((Outcome::TakenOver, None)),
            Ended::StoppedOutside => (Ok(Outcome::TakenOver), false),
            Ended::Cancelled => (Ok(Outcome::Cancelled), false),
            Ended::Failed(failure) => (Err(failure), false),
            Ended::Crashed(failure) => (Err(failure), true),
        };

        progress(Phase::CleaningUp);
        if !selection.is_ours() {
            // The next server is already the one of somebody else.
            return result.map(|_| (Outcome::TakenOver, None));
        }
        let stopped = self.end_process(&agent, crashed);
        let restored = selection.restore();
        stopped?;
        restored.map_err(|error| Reason::NotSelected(error.to_string()))?;
        result.map(|outcome| (outcome, None))
    }

    /// Stops the server that a start has left running, and selects the model from before. Whatever
    /// somebody else has started or selected in the meantime is left alone.
    pub(crate) fn take_back(&self, running: &Running) -> Result<(), Failure> {
        let selection = &running.selection;
        if !selection.is_ours() {
            return Ok(());
        }
        let agent = self.agent()?;
        let service = self.service(&agent)?;
        // After a crash, launchd itself has started the server again.
        let has_crashed = service.has_crashed();
        if service.pid.is_some_and(|pid| pid != running.pid) && !has_crashed {
            return Ok(());
        }
        let stopped = self.end_process(&agent, service.pid.is_none() && has_crashed);
        if let Ok(Stopped::Replaced) = stopped {
            return Ok(());
        }
        let restored = selection.restore();
        stopped?;
        restored.map_err(|error| Reason::NotSelected(error.to_string()))?;
        Ok(())
    }

    /// Leaves the server of a start running, but selects the model from before the start, if nobody
    /// else has selected one.
    pub(crate) fn keep(&self, running: &Running) -> Result<(), Failure> {
        let restored = running.selection.restore();
        Ok(restored.map_err(|error| Reason::NotSelected(error.to_string()))?)
    }

    #[cfg(test)]
    pub fn stop(&self) -> Result<(), Failure> {
        let _lock = control::lock(&self.paths)?;
        self.end().map(|_| ())
    }

    /// Stops the server. Does nothing if none is running, and never stops another program.
    pub(crate) fn end(&self) -> Result<Stopped, Failure> {
        let agent = self.agent()?;
        let service = self.service(&agent)?;
        let restarts = service.pid.is_none() && service.has_crashed();
        self.end_process(&agent, restarts)
    }

    /// The state for starting a model elsewhere: that works without a LaunchAgent too. Then this
    /// server cannot run, but another program can use its port.
    pub(crate) fn status_or_stopped(&self) -> Result<Status, Failure> {
        match self.status() {
            Err(failure) if matches!(failure.reason, Reason::NoAgent | Reason::AgentNotLoaded) => {
                Ok(Status {
                    state: match self.health()? {
                        Health::Closed => State::Stopped,
                        _ => State::Other,
                    },
                    pid: None,
                    key: None,
                    file: None,
                })
            }
            status => status,
        }
    }

    /// Tells launchd to start the server and watches it.
    fn launch(
        &self,
        agent: &Agent,
        entry: &Entry,
        selection: &Selection,
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Ended, Failure> {
        let log_start = agent.log.as_deref().map_or(0, llama_log::end);
        let run = || {
            let log = agent.log.as_deref();
            let run = log.and_then(|log| llama_log::since(log, log_start).ok());
            run.unwrap_or_default()
        };
        progress(Phase::Loading);
        self.launchctl.start(agent)?;

        let start = Instant::now();
        let mut pid = None;
        let mut wrong_answers = 0;
        loop {
            if cancel.is_cancelled() {
                return Ok(Ended::Cancelled);
            }
            let service = self.service(agent)?;
            match (pid, service.pid) {
                (Some(old), Some(new)) if old != new => {
                    let stopped = matches!(
                        service.last_exit,
                        None | Some(Exit::Code(0) | Exit::Signal(15))
                    );
                    return Ok(if stopped || !selection.is_ours() {
                        Ended::TakenOver
                    } else {
                        Ended::Crashed(failure(&run(), Reason::Crashed))
                    });
                }
                (_, Some(new)) => pid = Some(new),
                (Some(_), None) => return Ok(ended(service, &run())),
                // Ended before the first look, or launchd has not started it yet.
                (None, None) => {
                    let run = run();
                    if !run.is_empty() || start.elapsed() >= self.timing.appear {
                        return Ok(ended(service, &run));
                    }
                }
            }
            if pid.is_some() && self.health()? == Health::Ready {
                match self.alias()? {
                    Some(alias) if alias == entry.alias => {
                        // The answer is only worth something if the process is still the same.
                        let now = self.service(agent)?.pid;
                        if let Some(pid) = now.filter(|_| now == pid) {
                            return Ok(Ended::Ready { pid });
                        }
                    }
                    Some(alias) => {
                        wrong_answers += 1;
                        if wrong_answers > MAX_WRONG_ANSWERS {
                            return Ok(Ended::Failed(Reason::WrongModel(alias).into()));
                        }
                    }
                    None => {}
                }
            }
            if start.elapsed() >= self.timing.ready {
                return Ok(Ended::Failed(Failure {
                    reason: Reason::TimedOut,
                    log: llama_log::last_lines(&run()),
                }));
            }
            thread::sleep(self.timing.poll);
        }
    }

    /// Stops the process and makes sure that launchd does not bring it back.
    /// `restarts`: it has crashed, so launchd is about to start it again.
    fn end_process(&self, agent: &Agent, restarts: bool) -> Result<Stopped, Failure> {
        struct Ending {
            pid: u32,
            since: Instant,
            killed: bool,
        }
        let selected_file = self.paths.selected_file();
        let selected = modified(&selected_file);
        let restart_time = agent.restart_delay + self.timing.restart_margin;
        // Until then, a new process can appear.
        let mut watch_until = restarts.then(|| Instant::now() + restart_time);
        let mut ending: Option<Ending> = None;
        let mut terminated = 0;
        loop {
            let service = self.service(agent)?;
            match (service.pid, &mut ending) {
                (None, _) => {
                    if ending.take().is_some() && service.has_crashed() {
                        watch_until = Some(Instant::now() + restart_time);
                    }
                    if watch_until.is_none_or(|until| Instant::now() >= until) {
                        return Ok(Stopped::Gone);
                    }
                }
                (Some(pid), Some(ending)) if ending.pid == pid => {
                    let waited = ending.since.elapsed();
                    if waited >= self.timing.terminate + self.timing.kill {
                        return Err(Reason::NotStopped.into());
                    }
                    if waited >= self.timing.terminate && !ending.killed {
                        self.signal(agent, pid, Signal::Kill)?;
                        ending.killed = true;
                    }
                }
                (Some(pid), previous) => {
                    let replaced = previous.is_some() && !service.has_crashed();
                    if replaced || modified(&selected_file) != selected {
                        return Ok(Stopped::Replaced);
                    }
                    if terminated > MAX_RESTARTS {
                        return Err(Reason::NotStopped.into());
                    }
                    // Only once for each process: a second SIGTERM makes llama-server crash, and
                    // then launchd starts it again.
                    self.signal(agent, pid, Signal::Terminate)?;
                    terminated += 1;
                    ending = Some(Ending {
                        pid,
                        since: Instant::now(),
                        killed: false,
                    });
                }
            }
            thread::sleep(self.timing.stop_poll);
        }
    }

    /// An error does not matter if the process has ended by itself in the meantime.
    fn signal(&self, agent: &Agent, pid: u32, signal: Signal) -> Result<(), Failure> {
        match self.launchctl.signal(agent, signal) {
            Err(error) if self.service(agent)?.pid == Some(pid) => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// The port is free as soon as the old server is gone, unless another program was waiting.
    fn wait_for_port(&self) -> Result<(), Failure> {
        let start = Instant::now();
        while self.health()? != Health::Closed {
            if start.elapsed() >= self.timing.appear {
                return Err(Reason::PortInUse.into());
            }
            thread::sleep(self.timing.stop_poll);
        }
        Ok(())
    }

    /// Waits until launchd is willing to start the server again. `launchctl kickstart` would wait
    /// as well, but launchd does not forget such a start any more, whatever happens to
    /// `launchctl`. So a cancellation would have to wait for the server only to stop it.
    ///
    /// Returns an outcome if there is nothing left to start.
    fn wait_for_launchd(
        &self,
        agent: &Agent,
        cancel: &Cancel,
        progress: &dyn Fn(Phase),
    ) -> Result<Option<Outcome>, Failure> {
        let last_start = *self
            .last_start
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let until = last_start.map(|(_, start)| start + agent.restart_delay);
        let selected_file = self.paths.selected_file();
        let selected = modified(&selected_file);
        let mut is_waiting = false;
        loop {
            if cancel.is_cancelled() {
                return Ok(Some(Outcome::Cancelled));
            }
            let left = until.map(|until| (until, until.saturating_duration_since(Instant::now())));
            let Some((until, left)) = left.filter(|(_, left)| !left.is_zero()) else {
                return Ok(None);
            };
            if !is_waiting {
                is_waiting = true;
                progress(Phase::Waiting { until });
            }
            thread::sleep(left.min(self.timing.poll));
            if self.service(agent)?.pid.is_some() || modified(&selected_file) != selected {
                return Ok(Some(Outcome::TakenOver));
            }
        }
    }

    /// `llama-serve` reads the list of the terminal commands, not the one of the app. If the two
    /// differ, it would start something else than the window says.
    fn check_zsh_list(&self, entry: &Entry) -> Result<(), Failure> {
        let (list, notices) = import_zsh::read(&self.paths)
            .map_err(|error| Reason::ListUnreadable(error.to_string()))?;
        let other_file = notices.into_iter().find_map(|notice| match notice {
            Notice::OtherStateFile(path) => Some(path),
            _ => None,
        });
        if let Some(path) = other_file {
            return Err(Reason::OtherStateFile(path).into());
        }
        let Some(other) = list.get(&entry.key) else {
            return Err(Reason::NotInZshList.into());
        };
        let differences: Vec<&'static str> = [
            ("LLM_GGUF", other.runner != entry.runner),
            ("LLM_ALIAS", other.alias != entry.alias),
            ("LLM_CTX", other.context != entry.context),
            ("LLM_EXTRA", other.extra_flags != entry.extra_flags),
        ]
        .into_iter()
        .filter_map(|(name, differs)| differs.then_some(name))
        .collect();
        if differences.is_empty() {
            Ok(())
        } else {
            Err(Reason::ListDiffers(differences).into())
        }
    }

    fn agent(&self) -> Result<Agent, Failure> {
        let mut known = self.agent.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(agent) = &*known {
            return Ok(agent.clone());
        }
        let agent = Agent::find(&self.paths)?;
        *known = Some(agent.clone());
        Ok(agent)
    }

    fn service(&self, agent: &Agent) -> Result<Service, Failure> {
        let result = self.launchctl.service(agent);
        if matches!(result, Err(LaunchdError::NotLoaded(_))) {
            // The file may be another one now, so read it again the next time.
            *self.agent.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
        let service = result?;
        if let Some(pid) = service.pid {
            self.note_start(pid);
        }
        Ok(service)
    }

    fn note_start(&self, pid: u32) {
        let mut last = self
            .last_start
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if last.is_none_or(|(known, _)| known != pid) {
            // Full seconds, so the start may seem up to a second too late. That is the safe side.
            let ran = launchd::running_for(pid).unwrap_or_default();
            let now = Instant::now();
            *last = Some((pid, now.checked_sub(ran).unwrap_or(now)));
        }
    }

    fn health(&self) -> Result<Health, Failure> {
        let answer = http::get(self.port, "/health").map_err(system)?;
        Ok(match answer {
            Answer::Closed => Health::Closed,
            Answer::Silent => Health::Silent,
            Answer::Status { code: 503, .. } => Health::Loading,
            Answer::Status { code: 200, body } if body["status"] == "ok" => Health::Ready,
            Answer::Status { .. } => Health::Foreign,
        })
    }

    /// Name of the loaded model
    fn alias(&self) -> Result<Option<String>, Failure> {
        let answer = http::get(self.port, "/v1/models").map_err(system)?;
        Ok(match answer {
            Answer::Status { code: 200, body } => body["data"][0]["id"].as_str().map(str::to_owned),
            _ => None,
        })
    }

    /// Asked once for each process, because it never changes.
    fn loaded_file(&self, pid: u32) -> Option<PathBuf> {
        let mut known = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, file)) = known.as_ref().filter(|(of, _)| *of == pid) {
            return Some(file.clone());
        }
        // Without an answer, the alias has to do.
        let Ok(Answer::Status { code: 200, body }) = http::get(self.port, "/props") else {
            return None;
        };
        let file = PathBuf::from(body["model_path"].as_str()?);
        *known = Some((pid, file.clone()));
        Some(file)
    }

    fn selected_key(&self) -> Option<String> {
        let text = fs::read_to_string(self.paths.selected_file()).ok()?;
        // Like `$(< file)` in the script
        Some(text.trim_end_matches('\n').to_owned()).filter(|key| !key.is_empty())
    }
}

fn system(error: io::Error) -> Reason {
    Reason::System(error.to_string())
}

/// The reason in the log if there is a known one, else `otherwise`.
fn failure(run: &str, otherwise: Reason) -> Failure {
    Failure {
        reason: llama_log::reason(run).map_or(otherwise, Reason::from),
        log: llama_log::last_lines(run),
    }
}

/// Why a server that was just started is gone.
fn ended(service: Service, run: &str) -> Ended {
    match service.last_exit {
        Some(exit) if exit.is_crash() => Ended::Crashed(failure(run, Reason::Crashed)),
        // SIGKILL comes from macOS, or from somebody who has lost patience.
        Some(Exit::Signal(9)) => Ended::Failed(failure(run, Reason::Crashed)),
        Some(Exit::Code(code)) if code != 0 => Ended::Failed(failure(run, Reason::Ended)),
        // Nothing was written: launchd did not start it at all.
        _ if run.is_empty() => Ended::Failed(Reason::Ended.into()),
        _ => Ended::StoppedOutside,
    }
}

/// llama-server would notice the same, but only after the old model was stopped.
fn check_files(entry: &Entry) -> Result<(), Failure> {
    let Runner::LlamaCpp { file } = &entry.runner else {
        return Err(Reason::NotLlamaCpp.into());
    };
    read_model(file)?;
    match Setup::from_flags(&entry.extra_flags).missing_files() {
        [] => Ok(()),
        [missing, ..] => Err(Reason::FileMissing(missing.clone()).into()),
    }
}

/// Reads the beginning of a model file, which finds the most common damage.
pub(crate) fn read_model(file: &Path) -> Result<GgufInfo, Failure> {
    match GgufInfo::read(file) {
        Ok(info) => Ok(info),
        Err(GgufError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            Err(Reason::FileMissing(file.to_owned()).into())
        }
        Err(error) => Err(Failure {
            reason: Reason::FileDamaged,
            log: vec![format!("{}: {error}", file.display())],
        }),
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|file| file.modified()).ok()
}

/// The `selected` file with our key in it, and what was there before.
struct Selection {
    path: PathBuf,
    content: String,
    former: Option<Vec<u8>>,
    /// Tells our key from the same key written by `llm-start`
    written: Option<SystemTime>,
}

impl Selection {
    fn write(path: PathBuf, key: &str) -> io::Result<Self> {
        let former = match fs::read(&path) {
            Ok(former) => Some(former),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let content = format!("{key}\n");
        atomic_file::write(&path, content.as_bytes())?;
        Ok(Self {
            written: modified(&path),
            path,
            content,
            former,
        })
    }

    fn is_ours(&self) -> bool {
        modified(&self.path) == self.written
            && fs::read(&self.path).is_ok_and(|content| content == self.content.as_bytes())
    }

    /// Does nothing if somebody else has selected a model in the meantime.
    fn restore(&self) -> io::Result<()> {
        if !self.is_ours() {
            return Ok(());
        }
        match &self.former {
            Some(former) => atomic_file::write(&self.path, former),
            None => fs::remove_file(&self.path),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::export_zsh;
    use crate::fake_launchd::{self, End, FakeLaunchd, Run};
    use crate::gguf::testing::GgufBuilder;
    use crate::registry::Registry;

    const FAST: Timing = Timing {
        poll: Duration::from_millis(5),
        stop_poll: Duration::from_millis(5),
        appear: Duration::from_millis(300),
        ready: Duration::from_secs(20),
        terminate: Duration::from_millis(400),
        kill: Duration::from_secs(5),
        restart_margin: Duration::from_millis(400),
    };

    /// A Mac with three entries: `small` and `big`, and `twin` with the file and alias of `big`
    pub struct Mac {
        root: tempfile::TempDir,
        pub paths: Paths,
        pub fake: FakeLaunchd,
        pub server: LlamaServer,
        entries: Vec<Entry>,
    }

    impl Mac {
        pub fn new() -> Self {
            Self::with_timing(FAST)
        }

        fn with_timing(timing: Timing) -> Self {
            let root = tempfile::tempdir().unwrap();
            let paths = Paths::under(root.path());
            let fake = FakeLaunchd::install(
                root.path(),
                &paths.llama_serve(),
                &paths.launch_agents,
                &paths.selected_file(),
            );
            let entry = |key: &str, file: &str, alias: &str| Entry {
                key: key.to_owned(),
                runner: Runner::LlamaCpp {
                    file: root.path().join(file),
                },
                alias: alias.to_owned(),
                context: 65_536,
                extra_flags: vec!["--temp".to_owned(), "1.0".to_owned()],
                description: String::new(),
                notes: String::new(),
            };
            let entries = vec![
                entry("small", "small.gguf", "small-9b"),
                entry("big", "big.gguf", "big-27b"),
                entry("twin", "big.gguf", "big-27b"),
            ];
            for entry in &entries {
                let Runner::LlamaCpp { file } = &entry.runner else {
                    unreachable!()
                };
                let mut world = fake.world();
                let key = &entry.key;
                world.aliases.insert(key.clone(), entry.alias.clone());
                world.files.insert(key.clone(), file.clone());
            }
            for file in ["small.gguf", "big.gguf"] {
                let content = GgufBuilder::model("test").build();
                fs::write(root.path().join(file), content).unwrap();
            }
            let server = LlamaServer::new(paths.clone(), fake.launchctl.clone(), fake.port, timing);
            let mac = Self {
                root,
                paths,
                fake,
                server,
                entries,
            };
            mac.write_zsh_list(&mac.entries);
            mac.select("big");
            mac
        }

        fn write_zsh_list(&self, entries: &[Entry]) {
            let registry = Registry {
                default_key: None,
                entries: entries.to_vec(),
            };
            let target = self.paths.zsh_list();
            export_zsh::write(&registry, &self.paths.selected_file(), &target).unwrap();
        }

        pub fn entry(&self, key: &str) -> &Entry {
            self.entries.iter().find(|entry| entry.key == key).unwrap()
        }

        fn select(&self, key: &str) {
            fs::create_dir_all(&self.paths.llm_serve).unwrap();
            fs::write(self.paths.selected_file(), format!("{key}\n")).unwrap();
        }

        fn selected(&self) -> String {
            fs::read_to_string(self.paths.selected_file()).unwrap()
        }

        fn start(&self, key: &str) -> Result<Outcome, Failure> {
            self.server
                .start(self.entry(key), &Cancel::default(), &|_| {})
        }

        fn state(&self) -> State {
            self.server.status().unwrap().state
        }

        pub fn running(&self) -> Option<String> {
            let status = self.server.status().unwrap();
            Some(status.entry(&self.entries)?.key.clone())
        }

        /// Nothing runs, nothing comes back, and `selected` is the former one.
        fn assert_clean(&self) {
            assert_eq!(self.fake.world().pid, None);
            assert_eq!(self.selected(), "big\n");
            let starts = self.fake.world().starts;
            thread::sleep(Duration::from_millis(50));
            for _ in 0..5 {
                assert_eq!(self.server.status().unwrap().pid, None);
            }
            assert_eq!(self.fake.world().starts, starts);
            // No temporary files next to `selected`
            assert_eq!(fs::read_dir(&self.paths.llm_serve).unwrap().count(), 1);
        }

        fn calls(&self) -> Vec<String> {
            self.fake.world().calls.clone()
        }
    }

    fn ready(alias: &str) -> State {
        State::Ready {
            alias: alias.to_owned(),
        }
    }

    #[test]
    fn every_state() {
        let mac = Mac::new();
        assert_eq!(mac.state(), State::Stopped);
        assert_eq!(mac.running(), None);

        mac.fake.outside(|world| {
            world.run = Run::Never;
            world.llm_start("small");
        });
        assert!(matches!(mac.state(), State::Loading { .. }));
        assert_eq!(mac.running().as_deref(), Some("small"));

        mac.fake.world().run = Run::Loads(0);
        assert_eq!(mac.state(), ready("small-9b"));
        assert_eq!(mac.running().as_deref(), Some("small"));

        // Exit code 1 without a start of the app: the reason comes from the end of the log.
        mac.fake.outside(|world| {
            world.run = Run::Exits(1, "error: invalid argument: --nope\n");
            world.llm_start("small");
        });
        mac.select("big");
        let status = mac.server.status().unwrap();
        let State::Failed(failure) = &status.state else {
            panic!("{status:?}");
        };
        assert_eq!(failure.reason, Reason::UnknownFlag("--nope".to_owned()));
        assert_eq!(failure.log.len(), 3);
        assert_eq!(status.entry(&mac.entries).unwrap().key, "small");

        // Exit code 1 after a second signal is no failure.
        let end = "9.9 I srv  server_run_i: model loaded\n9.9 I srv    operator(): operator(): \
                   cleaning up before exit...\nReceived second interrupt, terminating immediately.\n";
        mac.fake.outside(|world| {
            world.run = Run::Exits(1, end);
            world.llm_start("big");
        });
        assert_eq!(mac.state(), State::Stopped);

        for (wait_status, state) in [
            (0, State::Stopped),
            (15, State::Stopped),
            (9, State::Stopped),
            (6, State::Crashed),
        ] {
            mac.fake.world().wait_status = wait_status;
            assert_eq!(mac.state(), state, "{wait_status}");
        }

        mac.fake.world().loaded = false;
        let error = mac.server.status().unwrap_err();
        assert_eq!(error.reason, Reason::AgentNotLoaded);
        fs::remove_dir_all(&mac.paths.launch_agents).unwrap();
        assert_eq!(mac.server.status().unwrap_err().reason, Reason::NoAgent);
        assert_eq!(mac.start("small").unwrap_err().reason, Reason::NoAgent);
        assert_eq!(mac.selected(), "big\n");
        assert_eq!(mac.calls(), [""; 0]);
    }

    #[test]
    fn another_program_on_the_port_is_never_stopped() {
        let mac = Mac::new();
        let _other = mac.fake.other_program();
        assert_eq!(mac.state(), State::Other);
        assert_eq!(mac.start("small").unwrap_err().reason, Reason::PortInUse);
        mac.server.stop().unwrap();
        assert_eq!(mac.state(), State::Other);
        assert_eq!(mac.calls(), [""; 0]);
        assert_eq!(mac.selected(), "big\n");
    }

    #[test]
    fn start_switch_and_stop() {
        let mac = Mac::new();
        let phases = RefCell::new(Vec::new());
        let start = |key: &str| {
            phases.borrow_mut().clear();
            let progress = |phase| phases.borrow_mut().push(phase);
            let result = mac
                .server
                .start(mac.entry(key), &Cancel::default(), &progress);
            assert_eq!(result, Ok(Outcome::Ready));
            assert_eq!(mac.selected(), format!("{key}\n"));
            assert_eq!(mac.running().as_deref(), Some(key));
        };
        start("small");
        assert_eq!(*phases.borrow(), [Phase::Loading]);
        assert_eq!(mac.state(), ready("small-9b"));

        start("big");
        assert_eq!(*phases.borrow(), [Phase::StoppingOther, Phase::Loading]);
        assert_eq!(mac.state(), ready("big-27b"));
        // The same alias, but other flags: the server has to start again.
        start("twin");
        assert_eq!(*phases.borrow(), [Phase::StoppingOther, Phase::Loading]);
        // Nothing to do for the running one
        start("twin");
        assert_eq!(*phases.borrow(), []);

        mac.server.stop().unwrap();
        assert_eq!(mac.state(), State::Stopped);
        // Stopping does not change the selection, like `llm-stop`.
        assert_eq!(mac.selected(), "twin\n");
        mac.server.stop().unwrap();
        let (start, stop) = ("kickstart", "kill SIGTERM");
        assert_eq!(mac.calls(), [start, stop, start, stop, start, stop]);
    }

    #[test]
    fn the_same_alias_twice() {
        let mac = Mac::new();
        let entry = |state: State, key: Option<&str>| {
            let status = Status {
                state,
                pid: Some(1),
                key: key.map(str::to_owned),
                file: None,
            };
            status.entry(&mac.entries).map(|entry| entry.key.clone())
        };
        let ready = || ready("big-27b");
        assert_eq!(entry(ready(), Some("twin")).as_deref(), Some("twin"));
        assert_eq!(entry(ready(), Some("big")).as_deref(), Some("big"));
        // The selection was changed without a start.
        assert_eq!(entry(ready(), Some("small")).as_deref(), Some("big"));
        assert_eq!(entry(ready(), None).as_deref(), Some("big"));
        let unknown = State::Ready {
            alias: "unknown".to_owned(),
        };
        assert_eq!(entry(unknown, Some("big")), None);
        assert_eq!(entry(State::Silent, Some("twin")).as_deref(), Some("twin"));
        assert_eq!(entry(State::Stopped, Some("twin")), None);
    }

    /// Key, alias and other settings can change while the server runs with the former ones.
    #[test]
    fn a_running_model_is_found_after_a_change() {
        let mac = Mac::new();
        let ok = mac
            .server
            .start(mac.entry("big"), &Cancel::default(), &|_| {});
        assert_eq!(ok, Ok(Outcome::Ready));
        let status = mac.server.status().unwrap();
        assert_eq!(status.file, Some(mac.root.path().join("big.gguf")));

        let found = |status: &Status, change: &dyn Fn(&mut Vec<Entry>)| {
            let mut entries = mac.entries.clone();
            change(&mut entries);
            status.entry(&entries).map(|entry| entry.key.clone())
        };
        let find = |change: &dyn Fn(&mut Vec<Entry>)| found(&status, change);
        let some = |key: &str| Some(key.to_owned());
        assert_eq!(find(&|_| {}), some("big"));
        // Although its twin still has the alias
        assert_eq!(find(&|e| e[1].alias = "new".into()), some("big"));
        assert_eq!(
            find(&|e| {
                e.pop();
                e[1].alias = "new".into();
            }),
            some("big")
        );
        assert_eq!(
            find(&|e| {
                e.pop();
                e[1].alias = "new".into();
                e[1].key = "new".into();
            }),
            some("new")
        );
        // Another entry gets the former alias of the running one.
        assert_eq!(
            find(&|e| {
                e.pop();
                e[1].alias = "new".into();
                e[0].alias = "big-27b".into();
            }),
            some("big")
        );
        // Both have the file, and none has the alias or the key: no guessing.
        assert_eq!(
            find(&|e| {
                e[1].alias = "one".into();
                e[1].key = "one".into();
                e[2].alias = "two".into();
            }),
            None
        );
        // The selected one of both
        let renamed = Status {
            key: some("two"),
            ..status.clone()
        };
        assert_eq!(
            found(&renamed, &|e| {
                e[1].alias = "one".into();
                e[2].alias = "two".into();
                e[2].key = "two".into();
            }),
            some("two")
        );
    }

    #[test]
    fn a_server_that_does_not_name_its_file() {
        let mac = Mac::new();
        mac.fake.world().files.clear();
        let entry = mac.entry("small");
        let ok = mac.server.start(entry, &Cancel::default(), &|_| {});
        assert_eq!(ok, Ok(Outcome::Ready));
        let status = mac.server.status().unwrap();
        assert_eq!(
            (status.file.as_ref(), status.key.as_deref()),
            (None, Some("small"))
        );
        assert_eq!(status.entry(&mac.entries), Some(entry));
    }

    #[test]
    fn cancelling_leaves_nothing_behind() {
        let mac = Mac::new();
        mac.fake.world().run = Run::Never;
        let cancel = Cancel::default();
        let phases = RefCell::new(Vec::new());
        let result = thread::scope(|scope| {
            scope.spawn(|| {
                while mac.fake.world().pid.is_none() {
                    thread::sleep(Duration::from_millis(2));
                }
                cancel.cancel();
            });
            mac.server.start(mac.entry("small"), &cancel, &|phase| {
                phases.borrow_mut().push(phase);
            })
        });
        assert_eq!(result, Ok(Outcome::Cancelled));
        assert_eq!(*phases.borrow(), [Phase::Loading, Phase::CleaningUp]);
        assert_eq!(mac.calls(), ["kickstart", "kill SIGTERM"]);
        mac.assert_clean();

        // Before anything has started
        let result = mac.server.start(mac.entry("small"), &cancel, &|_| {});
        assert_eq!(result, Ok(Outcome::Cancelled));
        assert_eq!(mac.calls().len(), 2);
        mac.assert_clean();
    }

    #[test]
    fn the_wait_for_launchd_can_be_cancelled() {
        let mac = Mac::new();
        // So long that a wait for all of it cannot be mistaken for a busy Mac
        mac.fake.throttle(&mac.paths.launch_agents, 20);
        let begin = Instant::now();
        assert_eq!(mac.start("small"), Ok(Outcome::Ready));

        // Cancelled while waiting: nothing was given to launchd, so nothing has to be stopped.
        let cancel = Cancel::default();
        let phases = RefCell::new(Vec::new());
        let outcome = mac.server.start(mac.entry("big"), &cancel, &|phase| {
            phases.borrow_mut().push(phase);
            if matches!(phase, Phase::Waiting { .. }) {
                cancel.cancel();
            }
        });
        assert_eq!(outcome, Ok(Outcome::Cancelled));
        assert!(begin.elapsed() < Duration::from_secs(20), "it has waited");
        assert!(matches!(
            phases.borrow()[..],
            [Phase::StoppingOther, Phase::Waiting { .. }]
        ));
        assert_eq!(mac.calls(), ["kickstart", "kill SIGTERM"]);
        assert_eq!(mac.selected(), "small\n");
        assert_eq!(mac.state(), State::Stopped);

        // Without a cancellation, it starts as soon as launchd is willing to.
        let mac = Mac::new();
        mac.fake.throttle(&mac.paths.launch_agents, 2);
        let begin = Instant::now();
        assert_eq!(mac.start("small"), Ok(Outcome::Ready));
        assert_eq!(mac.start("big"), Ok(Outcome::Ready));
        assert!(begin.elapsed() >= Duration::from_secs(2), "too early");
        assert_eq!(mac.running().as_deref(), Some("big"));
    }

    #[test]
    fn a_start_in_the_terminal_ends_the_wait() {
        let mac = Mac::new();
        mac.fake.throttle(&mac.paths.launch_agents, 20);
        assert_eq!(mac.start("small"), Ok(Outcome::Ready));
        let outcome = mac
            .server
            .start(mac.entry("big"), &Cancel::default(), &|phase| {
                if matches!(phase, Phase::Waiting { .. }) {
                    mac.fake.outside(|world| world.llm_start("twin"));
                }
            });
        assert_eq!(outcome, Ok(Outcome::TakenOver));
        assert_eq!(mac.selected(), "twin\n");
        assert_eq!(mac.running().as_deref(), Some("twin"));
    }

    #[test]
    fn a_first_start_without_a_selection_leaves_none_behind() {
        let mac = Mac::new();
        fs::remove_file(mac.paths.selected_file()).unwrap();
        mac.fake.world().run = Run::Exits(1, "");
        mac.start("small").unwrap_err();
        assert!(!mac.paths.selected_file().exists());
    }

    #[test]
    fn a_model_that_never_gets_ready() {
        let mac = Mac::with_timing(Timing {
            ready: Duration::from_millis(150),
            ..FAST
        });
        mac.fake.world().run = Run::Never;
        let failure = mac.start("small").unwrap_err();
        assert_eq!(failure.reason, Reason::TimedOut);
        assert!(failure.log[1].starts_with("Modell: small"), "{failure:?}");
        mac.assert_clean();
    }

    #[test]
    fn an_error_at_the_start_explains_itself() {
        let port =
            "0.0 E srv start: couldn't bind HTTP server socket, hostname: 127.0.0.1, port: 1\n";
        for (code, text, reason) in [
            (1, port, Reason::PortInUse),
            (1, "something new\n", Reason::Ended),
            (
                1,
                "x: failed to allocate buffer, size = 1 MiB\n",
                Reason::OutOfMemory,
            ),
        ] {
            let mac = Mac::new();
            // An old error in the log is not taken for a new one.
            mac.fake
                .world()
                .write_log("error: invalid argument: --old\n");
            mac.fake.world().run = Run::Exits(code, text);
            let failure = mac.start("small").unwrap_err();
            assert_eq!(failure.reason, reason);
            assert_eq!(failure.log.len(), 3, "{failure:?}");
            assert_eq!(mac.calls(), ["kickstart"]);
            mac.assert_clean();
        }
    }

    #[test]
    fn a_failed_switch_does_not_keep_the_old_model() {
        let mac = Mac::new();
        mac.start("big").unwrap();
        mac.fake.world().run = Run::Exits(1, "");
        mac.start("small").unwrap_err();
        mac.assert_clean();
    }

    #[test]
    fn a_crash_loop_is_ended() {
        for crash_after in [1, 2, 5] {
            let mac = Mac::new();
            let text = "ggml_abort: failed to allocate buffer\n";
            mac.fake.world().run = Run::Crashes(crash_after, text);
            let failure = mac.start("small").unwrap_err();
            assert_eq!(failure.reason, Reason::OutOfMemory);
            // launchd has brought it back once, and it was stopped before the next crash.
            // Not in one statement: the calls would wait for the world, which it still holds.
            let starts = mac.fake.world().starts;
            let calls = mac.calls();
            assert_eq!(starts, 2, "{calls:?}");
            assert_eq!(calls.last().unwrap(), "kill SIGTERM");
            mac.assert_clean();
        }
        let mac = Mac::new();
        mac.fake.world().run = Run::Crashes(2, "no known text\n");
        assert_eq!(mac.start("small").unwrap_err().reason, Reason::Crashed);
    }

    #[test]
    fn a_crash_loop_from_the_terminal_can_be_stopped() {
        let mac = Mac::new();
        mac.fake.outside(|world| {
            world.run = Run::Crashes(1, "");
            world.llm_start("small");
        });
        while mac.state() != State::Crashed {}
        mac.server.stop().unwrap();
        assert_eq!(mac.state(), State::Stopped);
        assert_eq!(mac.fake.world().restarts_left(), None);
    }

    #[test]
    fn a_crash_while_stopping_does_not_bring_the_model_back() {
        let mac = Mac::new();
        mac.start("small").unwrap();
        mac.fake.world().end = End::Crashes;
        mac.server.stop().unwrap();
        assert_eq!(mac.fake.world().pid, None);
        // One signal for each process, never two
        assert_eq!(mac.calls(), ["kickstart", "kill SIGTERM", "kill SIGTERM"]);
        assert_eq!(mac.fake.world().starts, 2);
    }

    #[test]
    fn a_server_that_ignores_the_signal_is_killed() {
        let mac = Mac::new();
        mac.start("small").unwrap();
        mac.fake.world().end = End::Ignores;
        mac.server.stop().unwrap();
        assert_eq!(mac.calls(), ["kickstart", "kill SIGTERM", "kill SIGKILL"]);
        assert_eq!(mac.state(), State::Stopped);
    }

    #[test]
    fn a_start_in_the_terminal_wins() {
        // Another model, and the same one again: only the time of the file is different.
        for key in ["big", "small"] {
            let mac = Mac::new();
            mac.fake.world().run = Run::Loads(100);
            let start = Box::new(move |world: &mut fake_launchd::World| {
                world.run = Run::Loads(0);
                world.llm_start(key);
            });
            mac.fake.world().events.push((3, start));
            assert_eq!(mac.start("small"), Ok(Outcome::TakenOver));
            assert_eq!(mac.selected(), format!("{key}\n"));
            assert_eq!(mac.running().as_deref(), Some(key));
            assert!(!mac.calls().iter().any(|call| call.starts_with("kill")));
        }
    }

    #[test]
    fn a_new_selection_survives_a_cancelled_and_a_failed_start() {
        for run in [Run::Never, Run::Crashes(4, "")] {
            let mac = Mac::with_timing(Timing {
                ready: Duration::from_millis(400),
                ..FAST
            });
            mac.fake.world().run = run;
            let selected = mac.paths.selected_file();
            let change = Box::new(move |_: &mut fake_launchd::World| {
                thread::sleep(Duration::from_millis(5));
                fs::write(selected, "twin\n").unwrap();
            });
            mac.fake.world().events.push((2, change));
            // Whatever the result is, the choice of the user stays.
            let _ = mac.start("small");
            assert_eq!(mac.selected(), "twin\n");
        }
    }

    #[test]
    fn a_stop_in_the_terminal_ends_the_start() {
        let mac = Mac::new();
        mac.fake.world().run = Run::Never;
        let stop = Box::new(|world: &mut fake_launchd::World| world.llm_stop());
        mac.fake.world().events.push((3, stop));
        assert_eq!(mac.start("small"), Ok(Outcome::TakenOver));
        mac.assert_clean();
    }

    #[test]
    fn two_starts_at_once_are_impossible() {
        let mac = Mac::new();
        mac.fake.world().run = Run::Never;
        let cancel = Cancel::default();
        thread::scope(|scope| {
            let first = scope.spawn(|| mac.server.start(mac.entry("small"), &cancel, &|_| {}));
            while mac.fake.world().pid.is_none() {
                thread::sleep(Duration::from_millis(2));
            }
            // Also from a second copy of the app, which has a server object of its own
            let second = LlamaServer::new(
                mac.paths.clone(),
                mac.fake.launchctl.clone(),
                mac.fake.port,
                FAST,
            );
            for server in [&mac.server, &second] {
                let busy = server.start(mac.entry("big"), &Cancel::default(), &|_| {});
                assert_eq!(busy.unwrap_err().reason, Reason::Busy);
                assert_eq!(server.stop().unwrap_err().reason, Reason::Busy);
            }
            cancel.cancel();
            assert_eq!(first.join().unwrap(), Ok(Outcome::Cancelled));
        });
        assert_eq!(mac.fake.world().starts, 1);
        mac.fake.world().run = Run::Loads(1);
        assert_eq!(mac.start("small"), Ok(Outcome::Ready));
    }

    #[test]
    fn nothing_is_touched_if_the_check_finds_a_problem() {
        let mac = Mac::new();
        mac.start("small").unwrap();
        let calls = mac.calls();
        let reason = |entry: &Entry| {
            let result = mac.server.start(entry, &Cancel::default(), &|_| {});
            assert_eq!(mac.running().as_deref(), Some("small"));
            assert_eq!(mac.selected(), "small\n");
            result.unwrap_err()
        };
        let big = mac.entry("big");

        let missing = mac.root.path().join("missing.gguf");
        let entry = Entry {
            runner: Runner::LlamaCpp {
                file: missing.clone(),
            },
            ..big.clone()
        };
        assert_eq!(reason(&entry).reason, Reason::FileMissing(missing.clone()));
        let damaged = mac.root.path().join("damaged.gguf");
        fs::write(&damaged, "GGUF").unwrap();
        let entry = Entry {
            runner: Runner::LlamaCpp { file: damaged },
            ..big.clone()
        };
        let failure = reason(&entry);
        assert_eq!(failure.reason, Reason::FileDamaged);
        assert!(failure.log[0].contains("damaged.gguf"));
        let entry = Entry {
            extra_flags: vec!["-md".into(), missing.display().to_string()],
            ..big.clone()
        };
        assert_eq!(reason(&entry).reason, Reason::FileMissing(missing));
        let entry = Entry {
            runner: Runner::LmStudio {
                lms_key: "x".into(),
            },
            ..big.clone()
        };
        assert_eq!(reason(&entry).reason, Reason::NotLlamaCpp);

        let entry = Entry {
            key: "new".into(),
            ..big.clone()
        };
        assert_eq!(reason(&entry).reason, Reason::NotInZshList);
        let entry = Entry {
            context: 32_768,
            extra_flags: Vec::new(),
            ..big.clone()
        };
        let differs = Reason::ListDiffers(vec!["LLM_CTX", "LLM_EXTRA"]);
        assert_eq!(reason(&entry).reason, differs);
        let entry = Entry {
            alias: "x".into(),
            ..big.clone()
        };
        let differs = Reason::ListDiffers(vec!["LLM_ALIAS"]);
        assert_eq!(reason(&entry).reason, differs);

        let list = fs::read_to_string(mac.paths.zsh_list()).unwrap();
        let elsewhere = format!("{list}LLM_STATE_FILE=/somewhere/else\n");
        fs::write(mac.paths.zsh_list(), elsewhere).unwrap();
        let other = Reason::OtherStateFile("/somewhere/else".into());
        assert_eq!(reason(big).reason, other);
        fs::write(mac.paths.zsh_list(), "if then").unwrap();
        assert!(matches!(reason(big).reason, Reason::ListUnreadable(_)));

        assert_eq!(mac.calls(), calls);
    }

    #[test]
    fn a_server_with_another_model_is_no_success() {
        let mac = Mac::new();
        mac.fake.world().run = Run::Loads(0);
        let aliases = [("small".to_owned(), "surprise".to_owned())];
        mac.fake.world().aliases = aliases.into();
        let failure = mac.start("small").unwrap_err();
        assert_eq!(failure.reason, Reason::WrongModel("surprise".to_owned()));
        mac.assert_clean();
    }
}
