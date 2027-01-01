//! The local models: what is loaded, starting and stopping, and what every screen shows of it.
//!
//! The state is asked for again and again instead of being remembered, because the terminal
//! commands, LM Studio and Ollama load models too.

mod question;
mod splash;
#[cfg(test)]
pub mod tests;
mod view;

use std::rc::Rc;
use std::time::{Duration, Instant};

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::control::{
    self, Cancel, Control, Failure, Occupant, Others, Outcome, Phase, Plan, Reason, Target,
};
use llm_core::i18n::{Language, Texts};
use llm_core::launchd;
use llm_core::llama_server::{State, Status};
use llm_core::lm_studio;
use llm_core::memory::{Estimate, Judgement, MemoryLimit, Verdict};
use llm_core::paths::Paths;
use llm_core::registry::{Entry, Registry, RegistryError, Runner};
use llm_core::splash::{State as SplashState, Status as SplashStatus};
use llm_core::system::Leaving;
use tokio::sync::Notify;
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::{JoinError, spawn_blocking};
use tokio::time::{sleep, timeout};

pub use self::question::{Consent, ServerQuestion, sentence};
use self::splash::SplashLook;
pub use self::splash::SplashSeen;
pub use self::view::{Activity, End, Host, View, Views};
use crate::models::ModelsState;
use crate::state::{AppState, Screen, signal, value};
use crate::status::Front;
use crate::tests_state::{Next, Testing};
use crate::window::WindowState;

/// Which programs to use and how often to ask for their state. Tests put their own ones here.
#[derive(Clone)]
pub struct ServerAccess {
    pub control: Control,
    pub pace: Pace,
}

/// The time between two looks. While nobody can see the window, only the icon in the menu bar needs
/// the state.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// At llama-server and the memory
    pub visible: Duration,
    /// At LM Studio and Ollama. Longer, because they write every question into a log.
    pub others: Duration,
    /// The same without anybody who can see the window
    pub hidden: Duration,
    pub hidden_others: Duration,
}

/// A model that the user wants to start, with what the window knows about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wish {
    pub entry: Entry,
    /// With the context of the entry
    pub need: Estimate,
    /// The limit of the GPU, if the model needs more. Then nothing starts without a question.
    pub too_big: Option<MemoryLimit>,
}

impl Wish {
    pub fn new(entry: Entry, judgement: Judgement) -> Self {
        let is_too_big = judgement.verdict == Verdict::TooBig;
        Self {
            entry,
            need: judgement.need,
            too_big: judgement.limit.filter(|_| is_too_big),
        }
    }
}

impl From<Entry> for Wish {
    fn from(entry: Entry) -> Self {
        Self {
            entry,
            need: Estimate::UNKNOWN,
            too_big: None,
        }
    }
}

/// The state at the last look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub status: Result<Status, Failure>,
    /// Start of the process while a model is loading
    pub loading_since: Option<Instant>,
    /// The same while a model is ready
    pub running_since: Option<Instant>,
}

impl Seen {
    fn new(mut status: Result<Status, Failure>, previous: Option<&Self>) -> Self {
        let mut loading_since = None;
        let mut running_since = None;
        if let Ok(status) = &status
            && matches!(status.state, State::Ready { .. })
        {
            let same_process = previous.filter(|seen| seen.pid() == status.pid);
            running_since = same_process.and_then(Self::process_since);
        }
        if let Ok(status) = &mut status
            && let State::Loading { running_for } = &mut status.state
        {
            let same_process = previous.filter(|seen| seen.pid() == status.pid);
            // Kept for the same process, so the shown time never jumps. And taken out of the
            // state, so nothing is drawn again as long as only the time goes on.
            loading_since = same_process
                .and_then(|seen| seen.loading_since)
                .or_else(|| Instant::now().checked_sub(running_for.unwrap_or_default()));
            *running_for = None;
        }
        Self {
            status,
            loading_since,
            running_since,
        }
    }

    fn process_since(&self) -> Option<Instant> {
        self.running_since.or(self.loading_since)
    }

    fn pid(&self) -> Option<u32> {
        self.status.as_ref().ok()?.pid
    }
}

/// What the app itself is doing right now.
#[derive(Debug, Clone)]
pub enum Action {
    Start {
        entry: Entry,
        /// `None` while the files and the list are checked
        phase: Option<Phase>,
        loading_since: Option<Instant>,
        cancel: Cancel,
    },
    Stop(Target),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    /// The key is unknown if somebody else has started the model and the log does not name it.
    Start(Option<String>),
    /// It was running, and then its server ended by itself.
    Run(Option<String>),
    Stop,
    /// The same in LM Studio
    Unload,
    /// Saving the chosen context after a start that has worked
    Remember,
    /// Making everything as it was before a test
    AfterTest,
}

/// An error that stays visible until it is closed or something runs again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub task: Task,
    pub failure: Failure,
}

#[derive(Clone, Copy)]
pub struct ServerState {
    control: Signal<Control>,
    models: ModelsState,
    pub seen: Signal<Option<Seen>>,
    /// Looked at together with llama-server
    pub splash: Signal<Option<SplashSeen>>,
    pub others: Signal<Option<Others>>,
    pub action: Signal<Option<Action>>,
    /// A test uses the model for some minutes. Whatever would end it asks first.
    pub test: Signal<Option<Testing>>,
    pub problem: Signal<Option<Problem>>,
    /// A start or stop that needs a yes
    pub consent: Signal<Option<Consent>>,
    /// Process of llama-server or Splash that still has the former settings of the entry with this key
    outdated: Signal<Option<(u32, String)>>,
    /// Name of the model that the app has loaded in LM Studio, and when. LM Studio does not say it.
    loaded: Signal<Option<(String, Instant)>>,
    /// Changes when an action begins or ends. A look that began before shows an old state.
    changes: Signal<u64>,
    /// Ends the pause between two looks
    wake: CopyValue<Rc<Notify>>,
    /// Somebody wants to know it now, for example with the mouse on the icon in the menu bar.
    is_wanted: CopyValue<bool>,
    /// See [`Self::may_show_late_load`].
    saw_late_load: CopyValue<bool>,
}

impl ServerState {
    pub fn new(control: Control, models: ModelsState) -> Self {
        Self {
            control: signal(control),
            models,
            seen: signal(None),
            splash: signal(None),
            others: signal(None),
            action: signal(None),
            test: signal(None),
            problem: signal(None),
            consent: signal(None),
            outdated: signal(None),
            loaded: signal(None),
            changes: signal(0),
            wake: value(Rc::new(Notify::new())),
            is_wanted: value(false),
            saw_late_load: value(false),
        }
    }

    pub fn llama_port(self) -> u16 {
        self.control.read().llama_port()
    }

    pub fn lm_studio_port(self) -> u16 {
        self.control.read().lm_studio_port()
    }

    pub fn splash_port(self) -> u16 {
        self.control.read().splash().port()
    }

    /// Whether LM Studio has answered at the last look
    pub fn is_lm_studio_running(self) -> bool {
        let others = self.others.read();
        let state = others.as_ref().map(|others| &others.lm_studio);
        matches!(state, Some(lm_studio::State::Running { .. }))
    }

    pub fn control(self) -> Control {
        self.control.peek().clone()
    }

    pub fn paths(self) -> Paths {
        self.control.peek().paths().clone()
    }

    /// Whether the entry is loaded, or about to be.
    pub fn runs(self, entry: &Entry) -> bool {
        let is_tested = |test: &Testing| test.key == entry.key;
        if self.test.read().as_ref().is_some_and(is_tested) {
            return true;
        }
        let views = self.views(&self.models.list.read().entries());
        let mut all = std::iter::once(&views.main).chain(&views.rest);
        all.any(|view| {
            let is_it = view.entry.as_ref().is_some_and(|own| own.key == entry.key);
            is_it && (view.is_own || view.runs())
        })
    }

    /// The process of llama-server or Splash that has loaded the entry
    pub fn pid_of(self, entry: &Entry) -> Option<u32> {
        if let Runner::Splash { .. } = entry.runner {
            let seen = self.splash.peek();
            let seen = seen.as_ref()?;
            let is_it = |(key, _): &(String, bool)| *key == entry.key;
            return seen
                .pid()
                .filter(|_| seen.started.as_ref().is_some_and(is_it));
        }
        let seen = self.seen.peek();
        let status = seen.as_ref()?.status.as_ref().ok()?;
        let list = self.models.list.peek();
        let running = status.entry(list.entries())?;
        status.pid.filter(|_| running.key == entry.key)
    }

    /// Remembers that the process has been started with other settings than those in the list now.
    pub fn entry_changed(mut self, pid: Option<u32>, before: &Entry, after: &Entry) {
        let Some(pid) = pid else {
            return;
        };
        let was_outdated = self.outdated.peek().as_ref() == Some(&(pid, before.key.clone()));
        let starts_the_same = (&before.runner, &before.alias, before.context)
            == (&after.runner, &after.alias, after.context)
            && before.extra_flags == after.extra_flags;
        if was_outdated || !starts_the_same {
            self.outdated.set(Some((pid, after.key.clone())));
        }
    }

    /// Whether a model is loaded that the app could stop, and nothing is going on with it. Only for
    /// this moment: nothing is drawn again when it changes.
    pub fn is_model_ready(self) -> bool {
        if self.action.peek().is_some() {
            return false;
        }
        let in_llama_server = self.seen.peek().as_ref().is_some_and(|seen| {
            let state = seen.status.as_ref().map(|status| &status.state);
            matches!(
                state,
                Ok(State::Ready { .. } | State::Silent | State::Crashed)
            )
        });
        let others = self.others.peek();
        let in_lm_studio = match others.as_ref().map(|others| &others.lm_studio) {
            Some(lm_studio::State::Running { loaded, .. }) => loaded
                .iter()
                .any(|instance| instance.identifier.is_some() && !instance.is_minor()),
            _ => false,
        };
        let in_splash = self
            .splash
            .peek()
            .as_ref()
            .is_some_and(SplashSeen::is_ready);
        in_llama_server || in_lm_studio || in_splash
    }

    /// What a start would end now. `None` as long as nobody has looked.
    pub fn leaving(self) -> Option<Leaving> {
        let status = control::Status {
            llama: self.seen.read().as_ref()?.status.clone(),
            splash: self.splash.read().as_ref()?.status.clone(),
            others: self.others.read().clone()?,
        };
        Some(status.leaving())
    }

    /// Looks again now instead of after the pause.
    pub fn look_now(mut self) {
        self.is_wanted.set(true);
        self.wake.peek().notify_one();
    }

    /// Looks at the programs, but less often while nobody can see the window. Each look waits for
    /// the one before.
    pub fn use_watcher(self, visible: ReadSignal<bool>, pace: Pace) {
        let mut is_wanted = self.is_wanted;
        // `None`: at the next look
        let mut others_seen = use_signal(|| None::<Instant>);
        let mut was_visible = use_hook(|| CopyValue::new(true));
        use_effect(move || {
            let is_visible = visible();
            // Not at the start, when the first look is on its way anyway
            if !was_visible.replace(is_visible) && is_visible {
                self.look_now();
            }
        });
        use_future(move || async move {
            let wake = Rc::clone(&self.wake.peek());
            loop {
                let is_watched = is_wanted.replace(false) || *visible.peek();
                // After an own action, everything has just been looked at.
                if self.action.peek().is_none() {
                    let age = if is_watched {
                        pace.others
                    } else {
                        pace.hidden_others
                    };
                    let is_due = |seen: Instant| seen.elapsed() >= age;
                    let with_others = others_seen.peek().is_none_or(is_due);
                    if with_others {
                        others_seen.set(Some(Instant::now()));
                    }
                    self.look(with_others).await;
                }
                self.models.notice_changes(self.paths()).await;
                // The end of loading is what somebody waits for, also without the window.
                let pause = if *visible.peek() || self.is_loading() {
                    pace.visible
                } else {
                    pace.hidden
                };
                // Woken up or not, it is time for the next look.
                let _ = timeout(pause, wake.notified()).await;
            }
        });
    }

    /// Whether llama-server or Splash loads a model that somebody else has started.
    fn is_loading(self) -> bool {
        if self
            .splash
            .peek()
            .as_ref()
            .is_some_and(SplashSeen::is_loading)
        {
            return true;
        }
        let seen = self.seen.peek();
        seen.as_ref()
            .is_some_and(|seen| seen.loading_since.is_some())
    }

    async fn look(self, with_others: bool) {
        let changes = *self.changes.peek();
        let control = self.control.peek().clone();
        let known = self.known();
        let looked = spawn_blocking(move || Look::at(&control, &known, with_others)).await;
        if *self.changes.peek() == changes {
            self.show(looked);
        }
    }

    fn show(mut self, looked: Result<Look, JoinError>) {
        let Look {
            status,
            running_for,
            splash,
            others,
        } = looked.unwrap_or_else(|error| Look {
            status: Err(crashed(&error)),
            running_for: None,
            splash: SplashLook::failed(crashed(&error)),
            others: None,
        });
        self.show_splash(splash);
        // Without a change, nothing has to be drawn again.
        if others.is_some() && *self.others.peek() != others {
            if let Some(others) = &others {
                info!("{}", describe_others(others));
            }
            self.others.set(others);
            self.forget_unloaded();
        }
        self.show_llama_server(status, running_for);
    }

    /// Somebody may load a model with the same name again later.
    fn forget_unloaded(mut self) {
        let is_gone = {
            let loaded = self.loaded.peek();
            let others = self.others.peek();
            let instances = match others.as_ref().map(|others| &others.lm_studio) {
                Some(lm_studio::State::Running { loaded, .. }) => &loaded[..],
                _ => &[],
            };
            loaded.as_ref().is_some_and(|(name, _)| {
                !instances
                    .iter()
                    .any(|i| i.identifier.as_ref() == Some(name))
            })
        };
        if is_gone {
            self.loaded.set(None);
        }
    }

    fn known(self) -> Known {
        let seen = self.seen.peek();
        let llama = seen
            .as_ref()
            .and_then(|seen| seen.process_since().and(seen.pid()));
        let splash = self.splash.peek();
        let splash = splash.as_ref().and_then(|seen| seen.since.and(seen.pid()));
        let list = self.models.list.peek();
        Known {
            llama,
            splash,
            entries: list.entries().into_iter().cloned().collect(),
        }
    }

    fn show_splash(mut self, look: SplashLook) {
        let seen = look.after(self.splash.peek().as_ref());
        if self.splash.peek().as_ref() == Some(&seen) {
            return;
        }
        // A message that was closed does not come back, and one about something else stays.
        let is_new = {
            let of = |seen: &SplashSeen| {
                let status = seen.status.as_ref().ok();
                let is_failed =
                    |status: &SplashStatus| matches!(status.state, SplashState::Failed(_));
                status.map(|status| (status.pid, is_failed(status)))
            };
            self.splash.peek().as_ref().and_then(of) != of(&seen)
        };
        match &seen.status {
            Ok(status) => {
                info!("Splash: {}", seen.describe());
                if !is_new {
                    // The same process goes on.
                } else if let SplashState::Failed(failure) = &status.state {
                    let key = seen.started.as_ref().map(|(key, _)| key.clone());
                    let has_run = self.splash.peek().as_ref().is_some_and(SplashSeen::runs);
                    self.problem.set(Some(Problem {
                        task: if has_run {
                            Task::Run(key)
                        } else {
                            Task::Start(key)
                        },
                        failure: failure.clone(),
                    }));
                } else if status.pid.is_some() && self.problem.peek().is_some() {
                    self.problem.set(None);
                }
            }
            Err(failure) => error!("Splash: {failure}"),
        }
        self.splash.set(Some(seen));
    }

    fn show_llama_server(mut self, status: Result<Status, Failure>, running_for: Option<Duration>) {
        let mut seen = Seen::new(status, self.seen.peek().as_ref());
        if let (None, Some(running_for)) = (seen.running_since, running_for) {
            seen.running_since = Instant::now().checked_sub(running_for);
        }
        if self.seen.peek().as_ref() == Some(&seen) {
            return;
        }
        match &seen.status {
            Ok(status) => {
                info!("server: {}", describe(status));
                if let State::Failed(failure) = &status.state {
                    self.problem.set(Some(Problem {
                        task: Task::Start(status.key.clone()),
                        failure: failure.clone(),
                    }));
                } else if status.pid.is_some() && self.problem.peek().is_some() {
                    self.problem.set(None);
                }
            }
            Err(failure) => error!("server: {failure}"),
        }
        self.seen.set(Some(seen));
    }

    /// Whether the app itself is starting, stopping or testing something
    pub fn is_busy(self) -> bool {
        self.action.peek().is_some() || self.test.peek().is_some()
    }

    /// Starts the model, whatever is running now. Does nothing while something else is going on,
    /// so a double click starts it only once.
    pub fn start(self, wish: impl Into<Wish>) {
        let wish = wish.into();
        if self.test.peek().is_some() {
            return self.after_test(Next::Start(wish));
        }
        self.start_after(wish, Vec::new());
    }

    /// A test never ends without a yes. If it is about to end anyway, there is nothing to ask.
    fn after_test(mut self, next: Next) {
        let Some((tested, is_ending)) = ({
            let test = self.test.peek();
            test.as_ref().map(|test| (test.name(), test.is_ending()))
        }) else {
            return;
        };
        if is_ending {
            if let Some(test) = self.test.write().as_mut() {
                test.then(next);
            }
            return;
        }
        let name = match &next {
            Next::Start(wish) => Some(wish.entry.key.clone()),
            Next::Stop(target) => self.name_of(target),
        };
        self.consent
            .set(Some(Consent::EndTest { tested, name, next }));
    }

    /// As the window calls what would be stopped
    fn name_of(self, target: &Target) -> Option<String> {
        let views = self.views(&self.models.list.peek().entries());
        let end = Some(End::Stop(target.clone()));
        let mut all = std::iter::once(views.main).chain(views.rest);
        all.find(|view| view.end() == end)?.name
    }

    pub fn begin_test(mut self, test: Testing) {
        *self.changes.write() += 1;
        self.consent.set(None);
        self.problem.set(None);
        self.test.set(Some(test));
    }

    /// Call it after [`Self::refresh`]. Whatever has waited for the end of the test happens now.
    pub fn end_test(mut self, consent: Option<Consent>, problem: Option<Problem>) {
        // The question whether to end it makes no sense any more.
        self.consent.set(consent);
        // The app knows better why its own start failed than a look at the log.
        if problem.is_some() {
            self.problem.set(problem);
        }
        let test = self.test.write().take();
        match test.and_then(Testing::into_next) {
            Some(Next::Start(wish)) => self.start(wish),
            // The test may have stopped it already.
            Some(Next::Stop(target)) if self.is_loaded(&target) => self.stop_now(agreed(target)),
            Some(Next::Stop(_)) | None => {}
        }
    }

    /// At the last look
    fn is_loaded(self, target: &Target) -> bool {
        match target {
            Target::LlamaServer => {
                let seen = self.seen.peek();
                let status = seen.as_ref().and_then(|seen| seen.status.as_ref().ok());
                status.is_some_and(|status| status.pid.is_some() || status.state == State::Crashed)
            }
            Target::LmStudio { instance, .. } => {
                let others = self.others.peek();
                let state = others.as_ref().map(|others| &others.lm_studio);
                matches!(state, Some(lm_studio::State::Running { loaded, .. })
                    if loaded.iter().any(|other| other.identifier == instance.identifier))
            }
            Target::Splash | Target::OtherSplash { .. } => {
                let splash = self.splash.peek();
                let status = splash.as_ref().and_then(|seen| seen.status.as_ref().ok());
                status.is_some_and(|status| match target {
                    Target::OtherSplash { holder, .. } => status.others.contains(holder),
                    _ => status.pid.is_some(),
                })
            }
        }
    }

    /// The user has said yes to the question.
    pub fn agree(mut self) {
        if self.action.peek().is_some() {
            return;
        }
        let consent = self.consent.write().take();
        match consent {
            Some(Consent::EndTest { next, .. }) => {
                if let Some(test) = self.test.write().as_mut() {
                    test.then(next);
                }
            }
            // See `TestsState::agree`.
            Some(Consent::Test(..)) => {}
            Some(Consent::Start(wish, agreed)) => {
                let wish = Wish {
                    too_big: None,
                    ..wish
                };
                self.start_after(wish, agreed);
            }
            Some(Consent::Unload(instance)) => self.stop_now(Target::LmStudio {
                instance,
                agreed: true,
            }),
            Some(Consent::EndSplash(holder)) => self.stop_now(Target::OtherSplash {
                holder,
                agreed: true,
            }),
            None => {}
        }
    }

    fn start_after(mut self, wish: Wish, agreed: Vec<Occupant>) {
        if self.is_busy() {
            return;
        }
        let entry = wish.entry.clone();
        let pid = self.pid_of(&entry);
        let is_outdated =
            |(process, key): &(u32, String)| Some(*process) == pid && *key == entry.key;
        let again = self.outdated.peek().as_ref().is_some_and(is_outdated);
        let cancel = Cancel::default();
        self.begin(Action::Start {
            entry: entry.clone(),
            phase: None,
            loading_since: None,
            cancel: cancel.clone(),
        });
        let control = self.control.peek().clone();
        // Not `spawn`: the task would end together with the details that have the button.
        spawn_forever(async move {
            let key = &entry.key;
            info!("start of {key} with {} tokens", entry.context);
            let (sender, mut phases) = unbounded_channel();
            let work = control.clone();
            let wanted = entry.clone();
            let (need, asks_first) = (wish.need, wish.too_big.is_some());
            let start = spawn_blocking(move || {
                let plan = Plan {
                    entry: &wanted,
                    need,
                    asks_first,
                };
                let progress = |phase| {
                    // Fails only if the window is gone, and then nobody needs to know.
                    let _ = sender.send(phase);
                };
                let outcome = if again {
                    // Neither name nor alias would tell that something is new.
                    work.restart(plan, &agreed, &cancel, &progress)
                } else {
                    work.start(plan, &agreed, &cancel, &progress)
                }?;
                // The entries of llama-server are in the list already.
                let is_new = outcome == Outcome::Ready
                    && matches!(
                        wanted.runner,
                        Runner::LmStudio { .. } | Runner::Splash { .. }
                    );
                let remembered = is_new.then(|| Registry::remember(work.paths(), &wanted));
                Ok((outcome, remembered))
            });
            let mut has_loaded = false;
            // Ends together with the start, because the sender is gone then.
            while let Some(new) = phases.recv().await {
                has_loaded |= new == Phase::Loading;
                if let Some(Action::Start {
                    phase,
                    loading_since,
                    ..
                }) = self.action.write().as_mut()
                {
                    *phase = Some(new);
                    match new {
                        Phase::Loading => *loading_since = Some(Instant::now()),
                        // The wait is counted down.
                        Phase::Waiting { until } | Phase::LateLoad { until } => {
                            *loading_since = Some(until);
                        }
                        // The time goes on.
                        Phase::StoppingOther
                        | Phase::StartingLmStudio
                        | Phase::WarmingUp { .. }
                        | Phase::CleaningUp => {}
                    }
                }
            }
            let result = start.await.unwrap_or_else(|error| Err(crashed(&error)));
            let mut consent = None;
            let problem = match result {
                Ok((outcome, remembered)) => {
                    match outcome {
                        Outcome::Ready => {
                            info!("{key} is ready");
                            if has_loaded && matches!(entry.runner, Runner::LmStudio { .. }) {
                                self.loaded.set(Some((entry.model_name(), Instant::now())));
                            }
                        }
                        Outcome::Cancelled => info!("start of {key} cancelled"),
                        Outcome::TakenOver => info!("start of {key} ended by someone else"),
                        Outcome::Stopped => {}
                        Outcome::Asks(occupants) => {
                            info!("start of {key} needs a yes for {occupants:?}");
                            consent = Some(Consent::Start(wish, occupants));
                        }
                    }
                    self.remembered(&entry, remembered).await
                }
                Err(failure) => {
                    error!("start of {key} failed: {failure}");
                    Some(Problem {
                        task: Task::Start(Some(key.clone())),
                        failure,
                    })
                }
            };
            self.finish(problem).await;
            self.consent.set(consent);
        });
    }

    /// Shows the new entry in the list. A context that cannot be saved is no reason to stop a model
    /// that runs.
    async fn remembered(
        self,
        entry: &Entry,
        result: Option<Result<(), RegistryError>>,
    ) -> Option<Problem> {
        match result? {
            Ok(()) => {
                let is_known = self.models.list.peek().entries().contains(&entry);
                if !is_known {
                    let paths = self.control.peek().paths().clone();
                    self.models.reload_list(paths).await;
                }
                None
            }
            Err(error) => {
                error!("context of {} not saved: {error}", entry.key);
                Some(Problem {
                    task: Task::Remember,
                    failure: Reason::System(error.to_string()).into(),
                })
            }
        }
    }

    /// Stops what the window shows. Asks first if the app has not loaded it itself.
    pub fn stop(mut self, target: Target) {
        if self.action.peek().is_some() {
            return;
        }
        if self.test.peek().is_some() {
            return self.after_test(Next::Stop(target));
        }
        match target {
            Target::LmStudio { instance, .. } if !instance.is_own() => {
                self.consent.set(Some(Consent::Unload(instance)));
            }
            Target::OtherSplash { holder, .. } => {
                self.consent.set(Some(Consent::EndSplash(holder)));
            }
            target => self.stop_now(target),
        }
    }

    fn stop_now(mut self, target: Target) {
        if self.is_busy() {
            return;
        }
        self.begin(Action::Stop(target.clone()));
        let control = self.control.peek().clone();
        spawn_forever(async move {
            let task = match &target {
                Target::LlamaServer => {
                    info!("stop");
                    Task::Stop
                }
                Target::Splash | Target::OtherSplash { .. } => {
                    info!("stop of Splash");
                    Task::Stop
                }
                Target::LmStudio { instance, .. } => {
                    info!("unload {:?}", instance.identifier);
                    Task::Unload
                }
            };
            let work = control.clone();
            let stopped = spawn_blocking(move || work.stop(&target)).await;
            let stopped = stopped.unwrap_or_else(|error| Err(crashed(&error)));
            let problem = stopped.err().map(|failure| {
                error!("stop failed: {failure}");
                Problem { task, failure }
            });
            self.finish(problem).await;
        });
    }

    pub fn cancel(mut self) {
        if let Some(Action::Start { cancel, .. }) = self.action.write().as_ref() {
            cancel.cancel();
        }
    }

    fn begin(&mut self, action: Action) {
        *self.changes.write() += 1;
        self.consent.set(None);
        self.problem.set(None);
        self.action.set(Some(action));
    }

    /// The new state is read before the action counts as finished, so the old one never appears
    /// in between.
    async fn finish(mut self, problem: Option<Problem>) {
        self.refresh().await;
        // The app knows better why its own start failed than a look at the log.
        if problem.is_some() {
            self.problem.set(problem);
        }
        self.action.set(None);
    }

    /// Everything as it is now, after the app itself has changed something
    pub async fn refresh(mut self) {
        let control = self.control();
        let known = self.known();
        let looked = spawn_blocking(move || {
            // Asked before the look: a load that ends during the look may still be in it.
            let is_late = control.late_load_left().is_some();
            (is_late, Look::at(&control, &known, true))
        });
        let (is_late, looked) = match looked.await {
            Ok((is_late, look)) => (is_late, Ok(look)),
            Err(error) => (false, Err(error)),
        };
        self.saw_late_load.set(is_late);
        *self.changes.write() += 1;
        self.show(looked);
    }

    /// Whether what the window knows may include a model that LM Studio has loaded after a
    /// cancellation, and that is being unloaded or already is. Only another [`Self::refresh`] can tell.
    pub fn may_show_late_load(self) -> bool {
        *self.saw_late_load.peek() || self.control().late_load_left().is_some()
    }
}

/// The user has said yes, also if somebody else has loaded it.
fn agreed(target: Target) -> Target {
    match target {
        Target::LlamaServer => Target::LlamaServer,
        Target::LmStudio { instance, .. } => Target::LmStudio {
            instance,
            agreed: true,
        },
        Target::Splash => Target::Splash,
        Target::OtherSplash { holder, .. } => Target::OtherSplash {
            holder,
            agreed: true,
        },
    }
}

/// What a look does not have to find out again
struct Known {
    /// The processes of llama-server and Splash of which the app knows how long they run
    llama: Option<u32>,
    splash: Option<u32>,
    entries: Vec<Entry>,
}

/// llama-server and Splash, and from time to time all others
struct Look {
    status: Result<Status, Failure>,
    /// Only for a process that is new
    running_for: Option<Duration>,
    splash: SplashLook,
    others: Option<Others>,
}

impl Look {
    fn at(control: &Control, known: &Known, with_others: bool) -> Self {
        let status = control.llama_status();
        let is_ready = |status: &&Status| matches!(status.state, State::Ready { .. });
        let ready = status.as_ref().ok().filter(is_ready);
        let new = ready
            .and_then(|status| status.pid)
            .filter(|&pid| Some(pid) != known.llama);
        Self {
            running_for: new.and_then(launchd::running_for),
            splash: SplashLook::at(control, &known.entries, known.splash),
            others: with_others.then(|| control.others()),
            status,
        }
    }
}

fn crashed(error: &JoinError) -> Failure {
    Reason::System(error.to_string()).into()
}

/// For the log of the app
fn describe(status: &Status) -> String {
    let key = status.key.as_deref().unwrap_or("-");
    match &status.state {
        State::Stopped => "stopped".to_owned(),
        State::Loading { .. } => format!("loading {key}"),
        State::Ready { alias } => format!("ready with {alias}, selected {key}"),
        State::Silent => "does not answer".to_owned(),
        State::Crashed => "crashed".to_owned(),
        State::Failed(failure) => format!("the last start failed: {failure}"),
        State::Other => "another program uses the port".to_owned(),
    }
}

/// For the log of the app. Small embedding models are in it too.
fn describe_others(others: &Others) -> String {
    let lm_studio = match &others.lm_studio {
        lm_studio::State::Closed => "not running".to_owned(),
        lm_studio::State::Silent => "does not answer".to_owned(),
        lm_studio::State::Unclear => "gives an unknown answer".to_owned(),
        lm_studio::State::Running { loaded, .. } if loaded.is_empty() => {
            "nothing loaded".to_owned()
        }
        lm_studio::State::Running { loaded, .. } => {
            let name = |i: &lm_studio::Instance| format!("{:?} ({:?})", i.identifier, i.context);
            loaded.iter().map(name).collect::<Vec<_>>().join(", ")
        }
    };
    let ollama = match &others.ollama {
        None => "gives an unknown answer".to_owned(),
        Some(loaded) if loaded.is_empty() => "nothing loaded".to_owned(),
        Some(loaded) => {
            let names: Vec<&str> = loaded.iter().map(|model| model.name.as_str()).collect();
            names.join(", ")
        }
    };
    format!("LM Studio: {lm_studio}; Ollama: {ollama}")
}

/// Stops or cancels, whatever fits. The same button in the sidebar and in the details.
#[component]
pub fn EndButton(end: End, name: Option<String>, near: Place) -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let server = use_context::<ServerState>();
    let mut screen = state.screen;
    let (label, target) = match end {
        End::Stop(target) => (texts.stop, Some(target)),
        End::Cancel => (texts.cancel, None),
    };
    // "Stop" alone says too little without the lines around it.
    let spoken = name
        .filter(|_| target.is_some())
        .map(|name| (texts.stop_key)(&name));

    rsx! {
        button {
            r#type: "button",
            class: "button",
            tabindex: "0",
            aria_label: spoken,
            onclick: move |_| {
                focus(near);
                match target.clone() {
                    Some(target) => server.stop(target),
                    None => server.cancel(),
                }
                // The question is above the list of models.
                if server.consent.peek().is_some() && *screen.peek() != Screen::Models {
                    screen.set(Screen::Models);
                }
            },
            {label}
        }
    }
}

/// Counts the seconds since a time in the past, or down to one that is still to come. Not read
/// out by VoiceOver, which would never be quiet again.
#[component]
pub fn Elapsed(since: Instant) -> Element {
    let window = use_context::<WindowState>();
    let mut seconds = use_signal(|| distance(since));
    // The time can change to the one of another process.
    let since = use_memo(use_reactive!(|since| since));
    use_future(move || async move {
        loop {
            // A test takes minutes. Without anybody who sees it, the page can go on sleeping.
            if window.is_seen() {
                seconds.set(distance(*since.peek()));
            }
            sleep(Duration::from_secs(1)).await;
        }
    });

    rsx! {
        span { class: "elapsed", role: "timer", aria_live: "off", {clock(seconds())} }
    }
}

fn distance(time: Instant) -> u64 {
    match time.checked_duration_since(Instant::now()) {
        // Rounded up, so it does not show 0 while there is still something to wait for
        Some(left) => left.as_millis().div_ceil(1000) as u64,
        None => time.elapsed().as_secs(),
    }
}

/// `0:07`, `12:34`
fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// How long a model has been running. In minutes, so it is quiet and costs nothing.
#[component]
fn RunsFor(since: Instant) -> Element {
    let state = use_context::<AppState>();
    let mut elapsed = use_signal(|| since.elapsed());
    // The time can change to the one of another process.
    let since = use_memo(use_reactive!(|since| since));
    use_resource(move || async move {
        let since = since();
        loop {
            elapsed.set(since.elapsed());
            sleep(Duration::from_secs(60 - since.elapsed().as_secs() % 60)).await;
        }
    });

    let duration = state.language().duration(elapsed());
    rsx! {
        p { class: "hint", {(state.texts().runs_for)(&duration)} }
    }
}

/// An element that can get the keyboard focus
pub type Place = Signal<Option<Rc<MountedData>>>;

/// Keeps the keyboard focus near a button that disappears after a click.
pub fn focus(place: Place) {
    if let Some(element) = place.peek().clone() {
        focus_on(element);
    }
}

pub fn focus_on(element: Rc<MountedData>) {
    // Not `spawn`: the task would end together with the button.
    spawn_forever(async move {
        // Dioxus 0.7.10 reports an error even if it has worked: it expects an answer that its own
        // script never gives. So this is no reason for a warning.
        if let Err(error) = element.set_focus(true).await {
            debug!("answer to moving the keyboard focus: {error}");
        }
    });
}

/// The bottom of the sidebar, on every screen.
#[component]
pub fn ServerStatus() -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let paths = use_context::<Paths>();
    let server = use_context::<ServerState>();
    let models = use_context::<ModelsState>();
    let mut screen = state.screen;
    let mut place: Place = use_signal(|| None);

    let port = server.llama_port();
    let Views {
        main: view,
        rest,
        unclear,
        ..
    } = server.views(&models.list.read().entries());
    let why_unknown = match server.seen.read().as_ref().map(|seen| &seen.status) {
        Some(Err(failure)) if view.activity == Activity::Unknown => {
            Some(reason_text(&failure.reason, state.language(), &paths, port))
        }
        _ => None,
    };
    // Only names: what can be done about it is in the details of the model.
    let also_loaded = rest.iter().filter_map(|view| {
        let name = view.name.as_deref().unwrap_or(texts.unknown);
        Some((texts.also_loaded)(name, view.program()?.name()))
    });

    rsx! {
        section {
            class: "server",
            aria_label: texts.server,
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            h2 { aria_hidden: "true", {texts.server} }
            // Read out when it changes. The seconds are outside on purpose.
            div { role: "status",
                p { class: "server-state {view.color()}", {view.word(texts, port)} }
                if let Some(name) = view.name.clone() {
                    p { class: "server-name", {name} }
                }
                if let Some(program) = view.program() {
                    p { class: "server-name hint", {(texts.in_program)(program.name())} }
                }
                if let Some(reason) = why_unknown {
                    p { class: "hint", {reason} }
                }
            }
            if let Some(since) = view.since {
                Elapsed { since }
            }
            if let Some(steps) = view.steps {
                p { class: "server-name hint", {(texts.steps)(steps.0, steps.1)} }
            }
            // Outside too: the time would be read out every minute.
            if view.context.is_some() || view.runs_since.is_some() {
                div { class: "runs",
                    if let Some(context) = view.context {
                        p { class: "hint", {(texts.with_context)(&state.language().context(context))} }
                    }
                    if let Some(since) = view.runs_since {
                        RunsFor { since }
                    }
                }
            }
            if let Some(end) = view.end() {
                EndButton { end, name: view.name.clone(), near: place }
            }
            div { role: "status", class: "also",
                for line in also_loaded {
                    p { class: "hint", {line} }
                }
                for program in unclear {
                    p { class: "hint", {(texts.maybe_loaded)(program.name())} }
                }
            }
            // The message or the question is above the list of models.
            if (matches!(view.activity, Activity::Failed | Activity::Ended) || server.consent.read().is_some())
                && screen() != Screen::Models
            {
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    onclick: move |_| screen.set(Screen::Models),
                    {texts.show}
                }
            }
        }
    }
}

/// Why the last start or stop did not work, above the list of models.
#[component]
pub fn ServerProblem() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let server = use_context::<ServerState>();
    let port = server.llama_port();
    let mut problem = server.problem;
    let has_room = Front::now().is_none();

    rsx! {
        // Always present, so screen readers announce a message that appears later.
        div { role: "status",
            if let Some(Problem { task, failure }) = problem.read().as_ref().filter(|_| has_room) {
                div { class: "notice",
                    div { class: "problem",
                        p {
                            strong { {problem_title(task, texts)} }
                            " "
                            if *task == Task::Remember {
                                {texts.why_not_remembered}
                            } else {
                                {reason_text(&failure.reason, language, &paths, port)}
                            }
                        }
                        if let Some(lines) = technical_lines(failure) {
                            details {
                                summary { tabindex: "0",
                                    if failure.log.is_empty() {
                                        {texts.technical_details}
                                    } else {
                                        {texts.last_log_lines}
                                    }
                                }
                                // Scrolls, so the keyboard must be able to reach it.
                                pre { class: "technical log", tabindex: "0", lang: "en", {lines} }
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| problem.set(None),
                        {texts.close}
                    }
                }
            }
        }
    }
}

fn problem_title(task: &Task, texts: &Texts) -> String {
    match task {
        Task::Start(Some(key)) => (texts.start_failed)(key),
        Task::Start(None) => format!("{}.", texts.server_failed),
        Task::Run(Some(key)) => (texts.run_failed)(key),
        Task::Run(None) => format!("{}.", texts.server_ended),
        Task::Stop => texts.stop_failed.to_owned(),
        Task::Unload => texts.unload_failed.to_owned(),
        Task::Remember => texts.not_remembered.to_owned(),
        Task::AfterTest => texts.test_left_something.to_owned(),
    }
}

/// What programs have said, for everybody who wants to know more.
pub fn technical_lines(failure: &Failure) -> Option<String> {
    if !failure.log.is_empty() {
        return Some(failure.log.join("\n"));
    }
    match &failure.reason {
        Reason::System(message)
        | Reason::ListUnreadable(message)
        | Reason::NotSelected(message) => Some(message.clone()),
        _ => None,
    }
}

/// What has happened and what helps.
pub fn reason_text(reason: &Reason, language: Language, paths: &Paths, port: u16) -> String {
    let texts = language.texts();
    match reason {
        Reason::NoAgent => texts.why_no_agent,
        Reason::AgentNotLoaded => texts.why_agent_not_loaded,
        Reason::System(_) => texts.why_system,
        Reason::Busy => texts.why_busy,
        Reason::NotLlamaCpp => texts.why_not_llama_cpp,
        Reason::FileMissing(path) => return (texts.why_file_missing)(&paths.short(path)),
        Reason::FileDamaged => texts.why_file_damaged,
        Reason::ListUnreadable(_) => texts.why_list_unreadable,
        Reason::NotInZshList => texts.why_not_in_zsh_list,
        Reason::ListDiffers(names) => return (texts.why_list_differs)(&names.join(", ")),
        Reason::OtherStateFile(path) => return (texts.why_other_state_file)(&paths.short(path)),
        Reason::NotSelected(_) => texts.why_not_selected,
        Reason::PortInUse => return (texts.why_port_in_use)(port),
        Reason::OutOfMemory => texts.why_out_of_memory,
        Reason::UnknownFlag(flag) => return (texts.why_unknown_flag)(flag),
        Reason::BadFlag { flag, .. } => return (texts.why_bad_flag)(flag),
        Reason::UnknownArchitecture(name) => return (texts.why_unknown_architecture)(name),
        Reason::NotLoaded => texts.why_not_loaded,
        Reason::Crashed => texts.why_crashed,
        Reason::Ended => texts.why_ended,
        Reason::TimedOut => texts.why_timed_out,
        Reason::WrongModel(alias) => return (texts.why_wrong_model)(alias),
        Reason::NotStopped => texts.why_not_stopped,
        Reason::LmsMissing(path) => return (texts.why_lms_missing)(&paths.short(path)),
        Reason::LmStudioNotStarted => texts.why_lm_studio_not_started,
        Reason::LmStudioUnclear => texts.why_lm_studio_unclear,
        Reason::UnknownToLmStudio(key) => return (texts.why_unknown_to_lm_studio)(key),
        Reason::LmStudioFailed => texts.why_lm_studio_failed,
        Reason::SmallerContext { wanted, found } => {
            return (texts.why_smaller_context)(
                &language.context(*wanted),
                &language.context(*found),
            );
        }
        Reason::NotUnloaded => texts.why_not_unloaded,
        Reason::Splash(problem) => return (texts.why_splash)(problem),
    }
    .to_owned()
}
