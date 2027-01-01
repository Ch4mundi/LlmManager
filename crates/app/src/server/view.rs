//! What the window shows about the runners, worked out from the last look and the own action.

use std::time::Instant;

use dioxus::prelude::*;
use llm_core::control::{InOllama, Others, Phase, Program, Target};
use llm_core::i18n::Texts;
use llm_core::llama_server::State;
use llm_core::lm_studio::{self, Instance};
use llm_core::model::{Model, Source};
use llm_core::registry::{Entry, Runner};
use llm_core::splash::{self, Holder};

use super::splash as splash_view;
use super::{Action, Seen, ServerState, Task};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Checking,
    Unknown,
    Stopped,
    Failed,
    /// It was running and has ended by itself.
    Ended,
    /// LM Studio was not running.
    OpeningLmStudio,
    Loading,
    /// Splash has loaded the model and prepares the first answer.
    WarmingUp,
    Switching,
    /// Until launchd allows the next start
    Waiting,
    /// Until a load that was cancelled can no longer appear in LM Studio
    LateLoad,
    Stopping,
    Cancelling,
    Running,
    /// Splash runs, but its model is only loaded again by the next question.
    Released,
    Silent,
    Crashed,
    /// The same in Splash, which starts again by itself
    Recovering,
    Other,
}

/// Where a model runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Host {
    LlamaServer,
    /// `None` while the app loads the model
    LmStudio(Option<Instance>),
    Ollama(InOllama),
    /// `None` for the one of the app, else the one that somebody else has started
    Splash(Option<Holder>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub activity: Activity,
    pub host: Host,
    /// Key of the running entry, or what the program calls the model if there is no entry for it
    pub name: Option<String>,
    pub entry: Option<Entry>,
    /// Name of the model for other programs
    pub model_name: Option<String>,
    /// Start of loading, or the end of the wait
    pub since: Option<Instant>,
    /// Start of a model that is running, if somebody knows it
    pub runs_since: Option<Instant>,
    /// Of a model that is running
    pub context: Option<u64>,
    /// Done and all steps while Splash warms up
    pub steps: Option<(u64, u64)>,
    /// The app itself is starting or stopping something. Until that ends, nothing else can start.
    pub is_own: bool,
    /// llama-server still has the settings from before a change of the entry.
    pub is_outdated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Stop(Target),
    Cancel,
}

impl View {
    pub(super) fn new(activity: Activity, host: Host) -> Self {
        Self {
            activity,
            host,
            name: None,
            entry: None,
            model_name: None,
            since: None,
            runs_since: None,
            context: None,
            steps: None,
            is_own: false,
            is_outdated: false,
        }
    }

    pub fn word(&self, texts: &Texts, port: u16) -> String {
        match self.activity {
            Activity::Checking => texts.server_checking,
            Activity::Unknown => texts.server_unknown,
            Activity::Stopped => texts.server_stopped,
            Activity::Failed => texts.server_failed,
            Activity::Ended => texts.server_ended,
            Activity::OpeningLmStudio => texts.opening_lm_studio,
            Activity::Loading => texts.server_loading,
            Activity::WarmingUp => texts.server_warming_up,
            Activity::Switching | Activity::Waiting | Activity::LateLoad => texts.server_switching,
            Activity::Stopping => texts.server_stopping,
            Activity::Cancelling => texts.server_cancelling,
            Activity::Running => texts.server_running,
            Activity::Released => texts.server_released,
            Activity::Silent => texts.server_silent,
            Activity::Crashed | Activity::Recovering => texts.server_crashed,
            Activity::Other => return (texts.server_other)(port),
        }
        .to_owned()
    }

    /// Only the color of a dot. The word next to it says the same.
    pub fn color(&self) -> &'static str {
        match self.activity {
            Activity::Running | Activity::Released => "on",
            Activity::WarmingUp | Activity::Recovering => "working",
            Activity::Loading | Activity::Switching | Activity::Waiting => "working",
            Activity::OpeningLmStudio | Activity::LateLoad => "working",
            Activity::Stopping | Activity::Cancelling => "working",
            Activity::Unknown
            | Activity::Failed
            | Activity::Ended
            | Activity::Silent
            | Activity::Crashed => "bad",
            Activity::Checking | Activity::Stopped | Activity::Other => "off",
        }
    }

    /// Something is there that a start would replace.
    pub fn runs(&self) -> bool {
        !matches!(self.host, Host::Ollama(_))
            && matches!(
                self.activity,
                Activity::Loading
                    | Activity::WarmingUp
                    | Activity::Running
                    | Activity::Released
                    | Activity::Silent
                    | Activity::Crashed
                    | Activity::Recovering
            )
    }

    /// How it can be ended right now.
    pub fn end(&self) -> Option<End> {
        if self.is_own {
            return match self.activity {
                Activity::OpeningLmStudio
                | Activity::Loading
                | Activity::WarmingUp
                | Activity::Switching
                | Activity::Waiting
                | Activity::LateLoad => Some(End::Cancel),
                _ => None,
            };
        }
        let target = match &self.host {
            Host::LlamaServer => Target::LlamaServer,
            Host::LmStudio(Some(instance)) if instance.identifier.is_some() => Target::LmStudio {
                instance: instance.clone(),
                agreed: false,
            },
            Host::Splash(None) => Target::Splash,
            Host::Splash(Some(holder)) if holder.pid.is_some() => Target::OtherSplash {
                holder: holder.clone(),
                agreed: false,
            },
            // Nobody can end what does not say who it is.
            Host::Splash(Some(_)) | Host::LmStudio(_) | Host::Ollama(_) => return None,
        };
        self.runs().then_some(End::Stop(target))
    }

    /// The program, unless it is llama-server, which has no window of its own
    pub fn program(&self) -> Option<Program> {
        match self.host {
            Host::LlamaServer => None,
            Host::LmStudio(_) => Some(Program::LmStudio),
            Host::Ollama(_) => Some(Program::Ollama),
            Host::Splash(_) => Some(Program::Splash),
        }
    }

    /// The Splash that somebody has started in the terminal
    pub fn foreign_splash(&self) -> Option<&Holder> {
        match &self.host {
            Host::Splash(holder) => holder.as_ref(),
            _ => None,
        }
    }

    pub fn is_of(&self, model: &Model) -> bool {
        let is_started = self.entry.as_ref().is_some_and(|entry| entry.starts(model));
        is_started
            || match &self.host {
                Host::LlamaServer | Host::LmStudio(None) | Host::Splash(None) => false,
                Host::Splash(Some(holder)) => {
                    let name = holder.model.as_deref();
                    name.is_some_and(|name| splash::has_name(model, name))
                }
                Host::LmStudio(Some(instance)) => instance.is_of(model),
                Host::Ollama(loaded) => model.source == Source::Ollama && model.name == loaded.name,
            }
    }
}

/// Everything that is loaded or about to be.
#[derive(Debug, Clone, PartialEq)]
pub struct Views {
    /// What the app does itself, or what runs, or the state of llama-server if nothing runs.
    pub main: View,
    /// Everything else that is loaded
    pub rest: Vec<View>,
    /// State of llama-server at the last look, whatever else is going on
    pub llama: Activity,
    /// Programs that run, but do not say what is loaded
    pub unclear: Vec<Program>,
    /// Why Splash cannot start anything. The outer `None`: nobody has looked yet.
    pub splash_lacks: Option<Option<splash::Problem>>,
}

impl Views {
    /// Everything that is going on with this model
    pub fn of(&self, model: &Model) -> Vec<&View> {
        let all = std::iter::once(&self.main).chain(&self.rest);
        all.filter(|view| view.is_of(model)).collect()
    }

    /// Whether a start would replace something.
    pub fn runs(&self) -> bool {
        self.main.is_own || self.main.runs()
    }

    /// Whether the entry could be started at this moment.
    pub fn can_start(&self, entry: &Entry) -> bool {
        let knows = match (&entry.runner, self.llama) {
            // Without the state, nobody knows what a start would replace.
            (_, Activity::Checking) => false,
            // LM Studio works without llama-server and its port.
            (Runner::LmStudio { .. }, _) => true,
            (Runner::Splash { .. }, _) => {
                self.splash_lacks.is_some() && self.lacks(entry).is_none()
            }
            (Runner::LlamaCpp { .. }, activity) => {
                !matches!(activity, Activity::Unknown | Activity::Other)
            }
        };
        knows && !self.main.is_own
    }

    /// What is missing on this Mac for this entry, if it belongs to Splash
    pub fn lacks(&self, entry: &Entry) -> Option<&splash::Problem> {
        if !matches!(entry.runner, Runner::Splash { .. }) {
            return None;
        }
        // Such an entry does not need the usual draft model.
        let mut flags = entry.extra_flags.iter();
        let has_own_draft = flags.any(|flag| flag.starts_with("--draft-model"));
        let problem = self.splash_lacks.as_ref()?.as_ref()?;
        let is_draft = matches!(problem, splash::Problem::DraftMissing(_));
        (!(is_draft && has_own_draft)).then_some(problem)
    }

    /// The model that goes on running without the app, and how to stop it. Only one that the app
    /// may stop without a question.
    pub fn stays(&self) -> Option<(Option<&str>, Target)> {
        let Some(End::Stop(target)) = self.main.end() else {
            return None;
        };
        let is_foreign = match &target {
            Target::LmStudio { instance, .. } => !instance.is_own(),
            Target::OtherSplash { .. } => true,
            Target::LlamaServer | Target::Splash => false,
        };
        (!is_foreign).then_some((self.main.name.as_deref(), target))
    }
}

impl ServerState {
    pub fn views(self, entries: &[&Entry]) -> Views {
        let seen = self.seen.read();
        let mut llama = seen.as_ref().map_or_else(
            || View::new(Activity::Checking, Host::LlamaServer),
            |seen| of_llama_server(seen, entries, self.outdated.read().as_ref()),
        );
        let llama_activity = llama.activity;
        if llama.activity == Activity::Stopped
            && let Some(problem) = self.problem.read().as_ref()
        {
            let failed = match &problem.task {
                Task::Start(key) => Some((Activity::Failed, key)),
                Task::Run(key) => Some((Activity::Ended, key)),
                _ => None,
            };
            if let Some((activity, key)) = failed {
                llama.activity = activity;
                llama.name = key.clone();
            }
        }

        let others = self.others.read();
        let loaded = self.loaded.read();
        let splash = self.splash.read();
        let mut rest = splash.as_ref().map_or_else(Vec::new, |seen| {
            splash_view::views(seen, entries, self.outdated.read().as_ref())
        });
        let in_others = others.as_ref().map_or_else(Vec::new, |others| {
            let mut views = of_lm_studio(others, entries);
            for view in &mut views {
                let is_it = |(name, _): &&(String, Instant)| view.model_name.as_ref() == Some(name);
                view.runs_since = loaded.as_ref().filter(is_it).map(|(_, since)| *since);
            }
            views.extend(of_ollama(others));
            views
        });
        rest.extend(in_others);
        let main = match self.action.read().as_ref() {
            Some(Action::Start {
                entry,
                phase,
                loading_since,
                cancel,
            }) => {
                // The start replaces everything but the models of Ollama.
                rest.retain(|view| matches!(view.host, Host::Ollama(_)));
                of_start(entry, *phase, *loading_since, cancel.is_cancelled())
            }
            Some(Action::Stop(target)) => {
                let stopping = |view: View| View {
                    activity: Activity::Stopping,
                    is_own: true,
                    since: None,
                    runs_since: None,
                    context: None,
                    steps: None,
                    ..view
                };
                match target {
                    Target::LlamaServer => stopping(llama),
                    Target::Splash | Target::OtherSplash { .. } => {
                        let other = match target {
                            Target::OtherSplash { holder, .. } => Some(holder.clone()),
                            _ => None,
                        };
                        let host = Host::Splash(other.clone());
                        match rest.iter().position(|view| view.host == host) {
                            Some(index) => stopping(rest.remove(index)),
                            None => stopping(match &other {
                                Some(other) => splash_view::of_other(other, false),
                                None => View::new(Activity::Stopping, host),
                            }),
                        }
                    }
                    Target::LmStudio { instance, .. } => {
                        let host = Host::LmStudio(Some(instance.clone()));
                        match rest.iter().position(|view| view.host == host) {
                            Some(index) => stopping(rest.remove(index)),
                            None => stopping(of_instance(instance, entries)),
                        }
                    }
                }
            }
            None if llama.runs() => llama,
            None => match rest.iter().position(View::runs) {
                Some(index) => rest.remove(index),
                None => llama,
            },
        };

        let mut unclear = Vec::new();
        if let Some(others) = others.as_ref() {
            if let lm_studio::State::Silent | lm_studio::State::Unclear = others.lm_studio {
                unclear.push(Program::LmStudio);
            }
            if others.ollama.is_none() {
                unclear.push(Program::Ollama);
            }
        }
        if splash.as_ref().is_some_and(|seen| seen.status.is_err()) {
            unclear.push(Program::Splash);
        }
        Views {
            main,
            rest,
            llama: llama_activity,
            unclear,
            splash_lacks: splash.as_ref().map(|seen| seen.lacks.clone()),
        }
    }
}

fn of_llama_server(seen: &Seen, entries: &[&Entry], outdated: Option<&(u32, String)>) -> View {
    let Ok(status) = &seen.status else {
        return View::new(Activity::Unknown, Host::LlamaServer);
    };
    let marked = outdated.filter(|(pid, _)| Some(*pid) == status.pid);
    let marked = marked.and_then(|(_, key)| entries.iter().find(|entry| entry.key == *key));
    let entry = marked
        .copied()
        .or_else(|| status.entry(entries.iter().copied()));
    let alias = match &status.state {
        State::Ready { alias } => Some(alias.clone()),
        _ => None,
    };
    let activity = match &status.state {
        State::Stopped => Activity::Stopped,
        State::Loading { .. } => Activity::Loading,
        State::Ready { .. } => Activity::Running,
        State::Silent => Activity::Silent,
        State::Crashed => Activity::Crashed,
        // The message with the reason can be closed. After that, nothing runs.
        State::Failed(_) => Activity::Stopped,
        State::Other => Activity::Other,
    };
    let runs = !matches!(activity, Activity::Stopped | Activity::Other);
    // The other name also tells it after the app was started again.
    let has_other_alias = |entry: &Entry| alias.as_ref().is_some_and(|alias| *alias != entry.alias);
    let is_outdated = marked.is_some() || entry.is_some_and(has_other_alias);
    let name = entry.map(|entry| entry.key.clone());
    // Until the next start, the server still has the former one.
    let context = entry.filter(|_| activity == Activity::Running && !is_outdated);
    View {
        context: context.map(|entry| entry.context),
        runs_since: seen.running_since,
        is_outdated: runs && is_outdated,
        name: name.or_else(|| alias.clone()).filter(|_| runs),
        entry: entry.filter(|_| runs).cloned(),
        model_name: alias,
        since: seen.loading_since,
        ..View::new(activity, Host::LlamaServer)
    }
}

/// The models of the app come first. A small embedding model does not matter.
fn of_lm_studio(others: &Others, entries: &[&Entry]) -> Vec<View> {
    let lm_studio::State::Running { loaded, .. } = &others.lm_studio else {
        return Vec::new();
    };
    let mut large: Vec<_> = loaded.iter().filter(|i| !i.is_minor()).collect();
    large.sort_by_key(|instance| !instance.is_own());
    let views = large.into_iter().map(|i| of_instance(i, entries));
    views.collect()
}

fn of_instance(instance: &Instance, entries: &[&Entry]) -> View {
    let is_started = |entry: &&&Entry| {
        matches!(entry.runner, Runner::LmStudio { .. })
            && instance.identifier.as_ref() == Some(&entry.model_name())
    };
    // The alias of the entry may be another one since.
    let is_file = |entry: &&&Entry| match &entry.runner {
        Runner::LmStudio { lms_key } => instance.is_own() && instance.key.as_ref() == Some(lms_key),
        Runner::LlamaCpp { .. } | Runner::Splash { .. } => false,
    };
    let entry = entries.iter().find(is_started);
    let entry = entry.or_else(|| entries.iter().find(is_file)).copied();
    let name = entry.map(|entry| entry.key.as_str());
    View {
        name: name.or_else(|| instance.name()).map(str::to_owned),
        entry: entry.cloned(),
        model_name: instance.identifier.clone(),
        context: instance.context,
        ..View::new(Activity::Running, Host::LmStudio(Some(instance.clone())))
    }
}

fn of_ollama(others: &Others) -> impl Iterator<Item = View> {
    let models = others.ollama.iter().flatten();
    models.filter(|model| !model.is_minor()).map(|model| View {
        name: Some(model.name.clone()),
        model_name: Some(model.name.clone()),
        ..View::new(Activity::Running, Host::Ollama(model.clone()))
    })
}

fn of_start(
    entry: &Entry,
    phase: Option<Phase>,
    loading_since: Option<Instant>,
    is_cancelled: bool,
) -> View {
    let activity = match phase {
        _ if is_cancelled => Activity::Cancelling,
        Some(Phase::StartingLmStudio) => Activity::OpeningLmStudio,
        Some(Phase::StoppingOther) => Activity::Switching,
        Some(Phase::Waiting { .. }) => Activity::Waiting,
        Some(Phase::LateLoad { .. }) => Activity::LateLoad,
        Some(Phase::CleaningUp) => Activity::Stopping,
        Some(Phase::WarmingUp { .. }) => Activity::WarmingUp,
        Some(Phase::Loading) | None => Activity::Loading,
    };
    let host = match entry.runner {
        Runner::LlamaCpp { .. } => Host::LlamaServer,
        Runner::LmStudio { .. } => Host::LmStudio(None),
        Runner::Splash { .. } => Host::Splash(None),
    };
    let steps = match phase {
        Some(Phase::WarmingUp { done, steps }) if !is_cancelled => Some((done, steps)),
        _ => None,
    };
    let has_time = matches!(
        activity,
        Activity::Loading | Activity::WarmingUp | Activity::Waiting | Activity::LateLoad
    );
    View {
        steps,
        name: Some(entry.key.clone()),
        entry: Some(entry.clone()),
        // Everything else is short.
        since: loading_since.filter(|_| has_time),
        is_own: true,
        ..View::new(activity, host)
    }
}
