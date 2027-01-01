//! Splash in the window: what a look finds out about it, and what the window shows of that.

use std::time::{Duration, Instant};

use llm_core::control::{Control, Failure};
use llm_core::launchd;
use llm_core::registry::Entry;
use llm_core::splash::{Holder, Problem, State, Status};

use super::view::{Activity, Host, View};

/// The state at the last look
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplashSeen {
    pub status: Result<Status, Failure>,
    /// Key of the entry that the app has started, and whether it still has the same settings
    pub started: Option<(String, bool)>,
    /// The memory of the model is free until the next question.
    pub is_released: bool,
    /// Why no model can start in Splash on this Mac
    pub lacks: Option<Problem>,
    /// Start of the process that belongs to the app
    pub since: Option<Instant>,
}

impl SplashSeen {
    pub fn pid(&self) -> Option<u32> {
        self.status.as_ref().ok()?.pid
    }

    pub fn is_loading(&self) -> bool {
        let state = self.status.as_ref().map(|status| &status.state);
        matches!(state, Ok(State::Loading { .. }))
    }

    /// Whether a model of it is in memory, or comes back there with the next question
    pub fn is_ready(&self) -> bool {
        self.status.as_ref().is_ok_and(|status| {
            let is_own = matches!(
                status.state,
                State::Ready { .. } | State::Silent | State::Recovering
            );
            is_own || !status.others.is_empty()
        })
    }

    /// The Splash of the app has loaded its model, whatever became of it after that.
    pub fn runs(&self) -> bool {
        self.pid().is_some() && !self.is_loading()
    }

    /// For the log of the app
    pub fn describe(&self) -> String {
        let status = match &self.status {
            Ok(status) => status,
            Err(failure) => return failure.to_string(),
        };
        let key = self.started.as_ref().map_or("-", |(key, _)| key);
        let mut text = match &status.state {
            State::Stopped => "stopped".to_owned(),
            State::Loading { steps: None, .. } => format!("loading {key}"),
            State::Loading {
                steps: Some((done, steps)),
                ..
            } => format!("warming up {key}, {done} of {steps}"),
            State::Ready { .. } if self.is_released => format!("ready with {key}, memory released"),
            State::Ready { .. } => format!("ready with {key}"),
            State::Recovering => "restarting after an error".to_owned(),
            State::Silent => "does not answer".to_owned(),
            State::Failed(failure) => format!("failed: {failure}"),
        };
        for other in &status.others {
            text += &format!("; not from the app: {other}");
        }
        if let Some(problem) = &self.lacks {
            text += &format!("; cannot start: {problem}");
        }
        text
    }
}

/// Starts programs and asks Splash, so call it in `spawn_blocking`.
pub struct SplashLook {
    seen: SplashSeen,
    /// Only for a process that is new
    running_for: Option<Duration>,
}

impl SplashLook {
    /// `known` is the process of which the app already knows how long it runs.
    pub fn at(control: &Control, entries: &[Entry], known: Option<u32>) -> Self {
        let splash = control.splash();
        let mut status = control.splash_status();
        if let Ok(status) = &mut status
            && let State::Loading { running_for, .. } = &mut status.state
        {
            // Else the time alone would be a change at every look.
            *running_for = None;
        }
        let own = status.as_ref().ok().filter(|status| status.pid.is_some());
        let pid = own.and_then(|status| status.pid);
        let is_ready = own.is_some_and(|status| matches!(status.state, State::Ready { .. }));
        // Also after a failure, when there is no process any more
        let has_started = !matches!(&status, Ok(status) if status.state == State::Stopped);
        let started = has_started.then(|| splash.started(entries)).flatten();
        Self {
            running_for: pid.filter(|_| pid != known).and_then(launchd::running_for),
            seen: SplashSeen {
                started: started.map(|(entry, is_same)| (entry.key.clone(), is_same)),
                is_released: is_ready && splash.has_released(),
                lacks: splash.lacks(),
                since: None,
                status,
            },
        }
    }

    pub fn failed(failure: Failure) -> Self {
        Self {
            seen: SplashSeen {
                status: Err(failure),
                started: None,
                is_released: false,
                lacks: None,
                since: None,
            },
            running_for: None,
        }
    }

    /// The time of the same process is kept, so what is shown never jumps.
    pub fn after(self, previous: Option<&SplashSeen>) -> SplashSeen {
        let pid = self.seen.pid();
        let known = previous.filter(|seen| pid.is_some() && seen.pid() == pid);
        let since = known.and_then(|seen| seen.since);
        let new = |running_for| Instant::now().checked_sub(running_for);
        SplashSeen {
            since: since.or_else(|| self.running_for.and_then(new)),
            ..self.seen
        }
    }
}

/// The Splash of the app first, if it does something, then all others
pub fn views(seen: &SplashSeen, entries: &[&Entry], outdated: Option<&(u32, String)>) -> Vec<View> {
    let Ok(status) = &seen.status else {
        return Vec::new();
    };
    let own = of_app(seen, status, entries, outdated);
    let is_loading = |other: &Holder| status.others_loading.contains(&other.port);
    let others = status
        .others
        .iter()
        .map(|other| of_other(other, is_loading(other)));
    own.into_iter().chain(others).collect()
}

fn of_app(
    seen: &SplashSeen,
    status: &Status,
    entries: &[&Entry],
    outdated: Option<&(u32, String)>,
) -> Option<View> {
    let (activity, steps) = match &status.state {
        // The message with the reason can be closed. After that, nothing runs.
        State::Stopped | State::Failed(_) => return None,
        State::Loading { steps: None, .. } => (Activity::Loading, None),
        State::Loading { steps, .. } => (Activity::WarmingUp, *steps),
        State::Ready { .. } if seen.is_released => (Activity::Released, None),
        State::Ready { .. } => (Activity::Running, None),
        State::Recovering => (Activity::Recovering, None),
        State::Silent => (Activity::Silent, None),
    };
    let find = |key: &str| entries.iter().find(|entry| entry.key == key).copied();
    let marked = outdated.filter(|(pid, _)| Some(*pid) == status.pid);
    let marked = marked.and_then(|(_, key)| find(key));
    let started = seen.started.as_ref();
    let entry = marked.or_else(|| started.and_then(|(key, _)| find(key)));
    let is_same = marked.is_none() && started.is_some_and(|(_, is_same)| *is_same);
    let alias = entry.filter(|_| is_same).map(|entry| entry.alias.clone());
    let name = entry.map(|entry| entry.key.clone());
    let is_loading = matches!(activity, Activity::Loading | Activity::WarmingUp);
    Some(View {
        name: name.or_else(|| status.model.clone()),
        entry: entry.cloned(),
        // Splash knows both names, but the one of an entry that was changed is not the one it has.
        model_name: alias.or_else(|| status.model.clone()),
        since: seen.since.filter(|_| is_loading),
        runs_since: seen.since.filter(|_| !is_loading),
        context: match status.state {
            State::Ready { context } => context,
            _ => None,
        },
        is_outdated: entry.is_some() && !is_same,
        steps,
        ..View::new(activity, Host::Splash(None))
    })
}

/// One that somebody has started in the terminal
pub fn of_other(other: &Holder, is_loading: bool) -> View {
    let activity = match is_loading {
        true => Activity::Loading,
        false => Activity::Running,
    };
    View {
        name: other.model.clone(),
        model_name: other.model.clone(),
        ..View::new(activity, Host::Splash(Some(other.clone())))
    }
}
