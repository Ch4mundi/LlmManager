//! The local llama-server: its state, starting and stopping, and what every screen shows of it.
//!
//! The state is asked for again and again instead of being remembered, because the terminal
//! commands use the same server.

#[cfg(test)]
pub mod tests;

use std::rc::Rc;
use std::time::{Duration, Instant};

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::i18n::Texts;
use llm_core::llama_server::{Cancel, Failure, LlamaServer, Outcome, Phase, Reason, State, Status};
use llm_core::paths::Paths;
use llm_core::registry::Entry;
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::{JoinError, spawn_blocking};
use tokio::time::sleep;

use crate::models::ModelsState;
use crate::state::{AppState, Screen};

/// Tells whether anybody can see the window. WebKit also counts a window that is completely
/// covered as hidden. The focus is a second way out, so the app never stays blind.
const WATCH_WINDOW: &str = r#"
    const tell = () => dioxus.send(document.visibilityState !== "hidden");
    document.addEventListener("visibilitychange", tell);
    window.addEventListener("focus", () => dioxus.send(true));
    tell();
    await new Promise(() => {});
"#;

/// Which server to use and how often to ask for its state. Tests put their own one here.
#[derive(Clone)]
pub struct ServerAccess {
    pub server: LlamaServer,
    pub interval: Duration,
}

/// The state at the last look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub status: Result<Status, Failure>,
    /// Start of the process while a model is loading
    pub loading_since: Option<Instant>,
}

impl Seen {
    fn new(mut status: Result<Status, Failure>, previous: Option<&Self>) -> Self {
        let mut loading_since = None;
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
        }
    }

    fn pid(&self) -> Option<u32> {
        self.status.as_ref().ok()?.pid
    }
}

/// What the app itself is doing with the server right now.
#[derive(Debug, Clone)]
pub enum Action {
    Start {
        key: String,
        /// `None` while the files and the list are checked
        phase: Option<Phase>,
        loading_since: Option<Instant>,
        cancel: Cancel,
    },
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    /// The key is unknown if somebody else has started the model and the log does not name it.
    Start(Option<String>),
    Stop,
}

/// An error that stays visible until it is closed or something runs again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub task: Task,
    pub failure: Failure,
}

#[derive(Clone, Copy)]
pub struct ServerState {
    server: Signal<LlamaServer>,
    pub seen: Signal<Option<Seen>>,
    pub action: Signal<Option<Action>>,
    pub problem: Signal<Option<Problem>>,
    /// Key of a model that is too big: starting it needs a second click.
    pub question: Signal<Option<String>>,
    /// Changes when an action begins or ends. A look that began before shows an old state.
    changes: Signal<u64>,
}

impl ServerState {
    /// Call inside a component, because the signals belong to the component that creates them.
    pub fn new(server: LlamaServer) -> Self {
        Self {
            server: Signal::new(server),
            seen: Signal::new(None),
            action: Signal::new(None),
            problem: Signal::new(None),
            question: Signal::new(None),
            changes: Signal::new(0),
        }
    }

    pub fn port(self) -> u16 {
        self.server.read().port()
    }

    /// Looks at the server while the window is visible. Each look waits for the one before.
    pub fn use_watcher(self, interval: Duration) {
        let mut visible = use_signal(|| true);
        use_future(move || async move {
            let mut window = document::eval(WATCH_WINDOW);
            while let Ok(is_visible) = window.recv::<bool>().await {
                debug!("window visible: {is_visible}");
                visible.set(is_visible);
            }
        });
        use_future(move || async move {
            loop {
                if *visible.peek() && self.action.peek().is_none() {
                    self.look().await;
                }
                sleep(interval).await;
            }
        });
    }

    async fn look(self) {
        let changes = *self.changes.peek();
        let server = self.server.peek().clone();
        let status = spawn_blocking(move || server.status()).await;
        if *self.changes.peek() == changes {
            self.show(status);
        }
    }

    fn show(mut self, status: Result<Result<Status, Failure>, JoinError>) {
        let status = status.unwrap_or_else(|error| Err(crashed(&error)));
        let seen = Seen::new(status, self.seen.peek().as_ref());
        // Without a change, nothing has to be drawn again.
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

    /// Starts the model, whatever is running now. Does nothing while something else is going on,
    /// so a double click starts it only once.
    pub fn start(mut self, entry: Entry) {
        if self.action.peek().is_some() {
            return;
        }
        let cancel = Cancel::default();
        self.begin(Action::Start {
            key: entry.key.clone(),
            phase: None,
            loading_since: None,
            cancel: cancel.clone(),
        });
        let server = self.server.peek().clone();
        // Not `spawn`: the task would end together with the details that have the button.
        spawn_forever(async move {
            let key = entry.key.clone();
            info!("start of {key}");
            let (sender, mut phases) = unbounded_channel();
            let work = server.clone();
            let start = spawn_blocking(move || {
                work.start(&entry, &cancel, &|phase| {
                    // Fails only if the window is gone, and then nobody needs to know.
                    let _ = sender.send(phase);
                })
            });
            // Ends together with the start, because the sender is gone then.
            while let Some(new) = phases.recv().await {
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
                        Phase::Waiting { until } => *loading_since = Some(until),
                        Phase::StoppingOther | Phase::CleaningUp => {}
                    }
                }
            }
            let result = start.await.unwrap_or_else(|error| Err(crashed(&error)));
            let problem = match result {
                Ok(outcome) => {
                    match outcome {
                        Outcome::Ready => info!("{key} is ready"),
                        Outcome::Cancelled => info!("start of {key} cancelled"),
                        Outcome::TakenOver => info!("start of {key} ended by someone else"),
                    }
                    None
                }
                Err(failure) => {
                    error!("start of {key} failed: {failure}");
                    Some(Problem {
                        task: Task::Start(Some(key)),
                        failure,
                    })
                }
            };
            self.finish(server, problem).await;
        });
    }

    pub fn stop(mut self) {
        if self.action.peek().is_some() {
            return;
        }
        self.begin(Action::Stop);
        let server = self.server.peek().clone();
        spawn_forever(async move {
            info!("stop");
            let work = server.clone();
            let stopped = spawn_blocking(move || work.stop()).await;
            let stopped = stopped.unwrap_or_else(|error| Err(crashed(&error)));
            let problem = stopped.err().map(|failure| {
                error!("stop failed: {failure}");
                Problem {
                    task: Task::Stop,
                    failure,
                }
            });
            self.finish(server, problem).await;
        });
    }

    pub fn cancel(mut self) {
        if let Some(Action::Start { cancel, .. }) = self.action.write().as_ref() {
            cancel.cancel();
        }
    }

    fn begin(&mut self, action: Action) {
        *self.changes.write() += 1;
        self.question.set(None);
        self.problem.set(None);
        self.action.set(Some(action));
    }

    /// The new state is read before the action counts as finished, so the old one never appears
    /// in between.
    async fn finish(mut self, server: LlamaServer, problem: Option<Problem>) {
        let status = spawn_blocking(move || server.status()).await;
        *self.changes.write() += 1;
        self.show(status);
        // The app knows better why its own start failed than a look at the log.
        if problem.is_some() {
            self.problem.set(problem);
        }
        self.action.set(None);
    }

    /// Everything the window shows about the server, from the last look and the own action.
    pub fn view(self, entries: &[&Entry]) -> View {
        let seen = self.seen.read();
        let status = seen.as_ref().map(|seen| &seen.status);
        let mut view = match status {
            None => View::new(Activity::Checking),
            Some(Err(_)) => View::new(Activity::Unknown),
            Some(Ok(status)) => {
                let entry = status.entry(entries.iter().copied());
                let alias = match &status.state {
                    State::Ready { alias } => Some(alias.clone()),
                    _ => None,
                };
                let key = entry.map(|entry| entry.key.clone());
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
                View {
                    name: key.clone().or(alias).filter(|_| runs),
                    key: key.filter(|_| runs),
                    since: seen.as_ref().and_then(|seen| seen.loading_since),
                    ..View::new(activity)
                }
            }
        };
        if view.activity == Activity::Stopped
            && let Some(problem) = self.problem.read().as_ref()
            && let Task::Start(key) = &problem.task
        {
            view.activity = Activity::Failed;
            view.name = key.clone();
        }
        match self.action.read().as_ref() {
            None => view,
            Some(Action::Stop) => View {
                activity: Activity::Stopping,
                is_own: true,
                since: None,
                ..view
            },
            Some(Action::Start {
                key,
                phase,
                loading_since,
                cancel,
            }) => View {
                activity: match phase {
                    _ if cancel.is_cancelled() => Activity::Cancelling,
                    Some(Phase::StoppingOther) => Activity::Switching,
                    Some(Phase::Waiting { .. }) => Activity::Waiting,
                    Some(Phase::CleaningUp) => Activity::Stopping,
                    Some(Phase::Loading) | None => Activity::Loading,
                },
                name: Some(key.clone()),
                key: Some(key.clone()),
                // Everything else is short.
                since: loading_since.filter(|_| {
                    matches!(phase, Some(Phase::Loading | Phase::Waiting { .. }))
                        && !cancel.is_cancelled()
                }),
                is_own: true,
            },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Checking,
    Unknown,
    Stopped,
    Failed,
    Loading,
    Switching,
    /// Until launchd allows the next start
    Waiting,
    Stopping,
    Cancelling,
    Running,
    Silent,
    Crashed,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub activity: Activity,
    /// Key of the running entry, or the alias if there is no entry for it
    pub name: Option<String>,
    pub key: Option<String>,
    /// Start of loading, or the end of the wait
    pub since: Option<Instant>,
    /// The app itself is starting or stopping something. Until that ends, nothing else can start.
    pub is_own: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Stop,
    Cancel,
}

impl View {
    fn new(activity: Activity) -> Self {
        Self {
            activity,
            name: None,
            key: None,
            since: None,
            is_own: false,
        }
    }

    pub fn word(&self, texts: &Texts, port: u16) -> String {
        match self.activity {
            Activity::Checking => texts.server_checking,
            Activity::Unknown => texts.server_unknown,
            Activity::Stopped => texts.server_stopped,
            Activity::Failed => texts.server_failed,
            Activity::Loading => texts.server_loading,
            Activity::Switching | Activity::Waiting => texts.server_switching,
            Activity::Stopping => texts.server_stopping,
            Activity::Cancelling => texts.server_cancelling,
            Activity::Running => texts.server_running,
            Activity::Silent => texts.server_silent,
            Activity::Crashed => texts.server_crashed,
            Activity::Other => return (texts.server_other)(port),
        }
        .to_owned()
    }

    /// Only the color of a dot. The word next to it says the same.
    fn color(&self) -> &'static str {
        match self.activity {
            Activity::Running => "on",
            Activity::Loading | Activity::Switching | Activity::Waiting => "working",
            Activity::Stopping | Activity::Cancelling => "working",
            Activity::Unknown | Activity::Failed | Activity::Silent | Activity::Crashed => "bad",
            Activity::Checking | Activity::Stopped | Activity::Other => "off",
        }
    }

    /// Something of llama-server is there that a start would replace.
    pub fn runs(&self) -> bool {
        matches!(
            self.activity,
            Activity::Loading | Activity::Running | Activity::Silent | Activity::Crashed
        )
    }

    /// How it can be ended right now.
    pub fn end(&self) -> Option<End> {
        match self.activity {
            Activity::Loading | Activity::Switching | Activity::Waiting if self.is_own => {
                Some(End::Cancel)
            }
            _ if self.runs() => Some(End::Stop),
            _ => None,
        }
    }
}

/// Stops or cancels, whatever fits. The same button in the sidebar and in the details.
#[component]
pub fn EndButton(end: End, name: Option<String>, near: Place) -> Element {
    let texts = use_context::<AppState>().texts();
    let server = use_context::<ServerState>();
    let (label, stop) = match end {
        End::Stop => (texts.stop, true),
        End::Cancel => (texts.cancel, false),
    };
    // "Stop" alone says too little without the lines around it.
    let spoken = name.filter(|_| stop).map(|name| (texts.stop_key)(&name));

    rsx! {
        button {
            r#type: "button",
            class: "button",
            tabindex: "0",
            aria_label: spoken,
            onclick: move |_| {
                focus(near);
                if stop { server.stop() } else { server.cancel() }
            },
            {label}
        }
    }
}

/// Counts the seconds since a time in the past, or down to one that is still to come. Not read
/// out by VoiceOver, which would never be quiet again.
#[component]
pub fn Elapsed(since: Instant) -> Element {
    let mut seconds = use_signal(|| distance(since));
    // The time can change to the one of another process.
    let since = use_memo(use_reactive!(|since| since));
    use_future(move || async move {
        loop {
            seconds.set(distance(*since.peek()));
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

    let port = server.port();
    let view = server.view(&models.list.read().entries());
    let why_unknown = match server.seen.read().as_ref().map(|seen| &seen.status) {
        Some(Err(failure)) => Some(reason_text(&failure.reason, texts, &paths, port)),
        _ => None,
    };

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
                if let Some(reason) = why_unknown {
                    p { class: "hint", {reason} }
                }
            }
            if let Some(since) = view.since {
                Elapsed { since }
            }
            if let Some(end) = view.end() {
                EndButton { end, name: view.name.clone(), near: place }
            }
            if view.activity == Activity::Failed && screen() != Screen::Models {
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
    let texts = use_context::<AppState>().texts();
    let paths = use_context::<Paths>();
    let server = use_context::<ServerState>();
    let port = server.port();
    let mut problem = server.problem;

    rsx! {
        // Always present, so screen readers announce a message that appears later.
        div { role: "status",
            if let Some(Problem { task, failure }) = problem.read().as_ref() {
                div { class: "notice",
                    div { class: "problem",
                        p {
                            strong { {problem_title(task, texts)} }
                            " "
                            {reason_text(&failure.reason, texts, &paths, port)}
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
        Task::Stop => texts.stop_failed.to_owned(),
    }
}

/// What programs have said, for everybody who wants to know more.
fn technical_lines(failure: &Failure) -> Option<String> {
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
pub fn reason_text(reason: &Reason, texts: &Texts, paths: &Paths, port: u16) -> String {
    match reason {
        Reason::NoAgent => texts.why_no_agent,
        Reason::AgentNotLoaded => texts.why_agent_not_loaded,
        Reason::System(_) => texts.why_system,
        Reason::Busy => texts.why_busy,
        Reason::NotLlamaCpp => texts.mlx_soon,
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
    }
    .to_owned()
}
