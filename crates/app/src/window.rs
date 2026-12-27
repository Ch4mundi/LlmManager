//! Opening and closing the window, and the way out of the app.
//!
//! Closing only hides the window, because the icon in the menu bar stays. Quitting ends the app but
//! not the models: they belong to launchd and LM Studio. Whatever would be lost or left behind by
//! quitting is asked for first, always in the window.

use std::rc::Rc;
use std::time::Duration;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::i18n::Texts;
use tokio::time::sleep;

use crate::downloads::DownloadsState;
use crate::menu::Action;
use crate::models::{ModelsState, RemovalState};
use crate::server::{Action as Running, End, Place as Focus, ServerState, Views, focus, focus_on};
use crate::state::{AppState, Screen, signal, value};
use crate::tests_state::{Place, TestsState};

/// Tells whether anybody can see the window. WebKit also counts a window that is completely
/// covered as hidden. The focus is a second way out, so the app never stays blind.
const WATCH_WINDOW: &str = r#"
    const tell = () => dioxus.send(document.visibilityState !== "hidden");
    document.addEventListener("visibilitychange", tell);
    window.addEventListener("focus", () => dioxus.send(true));
    tell();
    await new Promise(() => {});
"#;

/// Between two looks whether LM Studio is done with a load that was cancelled
const LATE_LOAD_POLL: Duration = Duration::from_millis(500);

/// What the user sees of the app after its start
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opening {
    Window,
    /// Only the icon in the menu bar, because the app was opened after the login
    MenuBar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Also brings it to the front.
    Show,
    Hide,
    /// Ends the app at once.
    Quit,
}

/// What carries out the orders. Tests only write them down.
#[derive(Clone)]
pub struct Window {
    opening: Opening,
    carry_out: Rc<dyn Fn(Order)>,
}

impl Window {
    pub fn new(opening: Opening, carry_out: impl Fn(Order) + 'static) -> Self {
        Self {
            opening,
            carry_out: Rc::new(carry_out),
        }
    }
}

/// Shown in the window, above everything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// Not really a question: what closing the window means, before the first time
    StaysInMenuBar,
    /// The form has changes that are not saved.
    Unsaved,
    /// The app is starting the model with this key.
    Loading(String),
    /// The model with this key is being tested. `None` if several are, one after the other: one
    /// question is enough for all of them.
    Testing(Option<String>),
    /// This version of a model is being downloaded.
    Downloading(String),
    /// This model would go on running. `None` if it has no name.
    Stays(Option<String>),
}

/// The app is about to quit. What the user has agreed to on the way out
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Leaving {
    discards_changes: bool,
    ends_test: bool,
    pauses_downloads: bool,
    /// What happens to the model that is starting
    start: Option<Start>,
    /// The model that runs has to be stopped before.
    stops_model: bool,
    has_stopped: bool,
    leaves_model: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Start {
    Cancel,
    /// Quits as soon as the model with this key is ready.
    Finish(String),
}

/// The next step on the way out
#[derive(Debug, PartialEq)]
enum Step {
    Ask(Question),
    Stop(llm_core::control::Target),
    /// Something that is going on has to end first.
    Wait,
    /// The same, but nobody says when it has ended.
    WaitForLateLoad,
    /// Something has gone wrong that the user should see.
    Stay,
    Quit,
}

#[derive(Clone, Copy)]
pub struct WindowState {
    window: CopyValue<Window>,
    app: AppState,
    server: ServerState,
    models: ModelsState,
    downloads: DownloadsState,
    tests: TestsState,
    removal: RemovalState,
    pub is_open: Signal<bool>,
    /// What the page says: the window can also be in the Dock or behind another one.
    pub is_shown: Signal<bool>,
    /// Without the icon in the menu bar, a hidden window would be too easy to lose.
    pub has_icon: Signal<bool>,
    pub question: Signal<Option<Question>>,
    leaving: Signal<Option<Leaving>>,
    /// The start or stop that is going on was chosen in the menu bar.
    is_from_menu: CopyValue<bool>,
    is_waiting: CopyValue<bool>,
}

impl WindowState {
    pub fn new(
        window: Window,
        app: AppState,
        server: ServerState,
        models: ModelsState,
        downloads: DownloadsState,
        tests: TestsState,
        removal: RemovalState,
    ) -> Self {
        let is_open = window.opening == Opening::Window;
        Self {
            window: value(window),
            app,
            server,
            models,
            downloads,
            tests,
            removal,
            is_open: signal(is_open),
            is_shown: signal(is_open),
            has_icon: signal(false),
            question: signal(None),
            leaving: signal(None),
            is_from_menu: value(false),
            is_waiting: value(false),
        }
    }

    /// Whether somebody can see the window
    pub fn use_visible(self) -> ReadSignal<bool> {
        let mut is_shown = self.is_shown;
        use_future(move || async move {
            let mut page = document::eval(WATCH_WINDOW);
            while let Ok(is_visible) = page.recv::<bool>().await {
                debug!("window visible: {is_visible}");
                if is_visible != *is_shown.peek() {
                    is_shown.set(is_visible);
                }
            }
        });
        // The page only learns some time later that its window was closed.
        use_memo(move || (self.is_open)() && is_shown()).into()
    }

    /// The same for this moment. Nothing is drawn again when it changes.
    pub fn is_seen(self) -> bool {
        *self.is_open.peek() && *self.is_shown.peek()
    }

    /// Goes on with quitting when something has ended, and opens the window when a start or stop
    /// needs an answer.
    pub fn use_followers(self) {
        // Not the list, which changes several times per second.
        let downloads = use_memo(move || {
            let downloads = self.downloads;
            (downloads.active_name(), downloads.is_writing())
        });
        // Not every step of it
        let test = use_memo(move || self.is_tested());
        use_effect(move || {
            // Everything that `proceed` depends on. It must not be run again by its own changes.
            let _ = (self.leaving.read(), self.server.action.read(), test.read());
            let _ = (self.server.seen.read(), self.server.others.read());
            let _ = (self.models.editing.form.read(), self.question.read());
            let _ = (self.models.editing.is_busy(), downloads.read());
            let _ = self.removal.is_busy();
            self.proceed();
        });
        use_effect(move || {
            let asks = self.server.consent.read().is_some();
            let is_busy = self.server.action.read().is_some();
            self.follow(asks, is_busy);
        });
    }

    fn follow(mut self, asks: bool, is_busy: bool) {
        if asks && (*self.is_from_menu.peek() || !*self.is_open.peek()) {
            self.show_models();
        }
        if !is_busy {
            self.is_from_menu.set(false);
        }
    }

    fn order(self, order: Order) {
        info!("window: {order:?}");
        // Not while the value is borrowed: an order can lead to the next event at once.
        let window = self.window.peek().clone();
        (window.carry_out)(order);
    }

    /// Key of the model that is tested, or `None` for several ones, and whether the test is about to
    /// end
    fn is_tested(self) -> Option<(Option<String>, bool)> {
        let test = self.server.test.read();
        let test = test.as_ref()?;
        Some((test.name(), test.is_ending()))
    }

    fn views(self) -> Views {
        self.server.views(&self.models.list.read().entries())
    }

    /// Whether [`WindowMessage`] has something to say.
    pub fn has_message(self) -> bool {
        self.question.read().is_some() || self.leaving.read().is_some()
    }

    pub fn open(mut self) {
        if !*self.is_open.peek() {
            self.is_open.set(true);
        }
        self.order(Order::Show);
        self.server.look_now();
    }

    /// Opens the screen that has the questions and messages about the server.
    fn show_models(self) {
        self.go_to(Screen::Models);
        self.open();
    }

    fn go_to(self, screen: Screen) {
        let mut current = self.app.screen;
        if *current.peek() != screen {
            current.set(screen);
        }
    }

    /// The red button or Cmd+W. Returns whether the window is closed now.
    pub fn close(mut self) -> bool {
        if !*self.has_icon.peek() {
            self.quit(false);
            return false;
        }
        let question = self.question.peek().clone();
        match question {
            Some(Question::StaysInMenuBar) => {
                self.question.set(None);
                self.app.learn_menu_bar();
            }
            // Whoever closes the window with the question does not want to quit.
            Some(_) => self.stay(),
            None if !self.app.knows_menu_bar() => {
                self.question.set(Some(Question::StaysInMenuBar));
                return false;
            }
            None => {}
        }
        self.is_open.set(false);
        self.order(Order::Hide);
        true
    }

    /// Quits, or asks first. `stops_model`: the model that runs should not stay.
    pub fn quit(mut self, stops_model: bool) {
        info!("quit");
        self.question.set(None);
        self.leaving.set(Some(Leaving {
            stops_model,
            ..Leaving::default()
        }));
        // Now and not in the next round, so nothing can keep a simple Cmd+Q from working.
        self.proceed();
    }

    /// The user does not want to quit any more.
    pub fn stay(mut self) {
        let question = self.question.write().take();
        match question {
            Some(Question::StaysInMenuBar) => self.app.learn_menu_bar(),
            Some(Question::Stays(_)) => self.app.learn_model_stays(),
            _ => {}
        }
        if self.leaving.peek().is_some() {
            info!("does not quit");
            self.leaving.set(None);
        }
    }

    /// The answer to a question on the way out
    fn agree(mut self, change: impl FnOnce(&mut Leaving)) {
        let question = self.question.write().take();
        if let Some(Question::Stays(_)) = question {
            self.app.learn_model_stays();
        }
        if let Some(leaving) = self.leaving.write().as_mut() {
            change(leaving);
        }
        self.proceed();
    }

    /// Takes the next steps on the way out, up to the first one that needs time or an answer.
    fn proceed(mut self) {
        loop {
            let Some(leaving) = self.leaving.peek().clone() else {
                return;
            };
            let question = self.question.peek().clone();
            if let Some(question) = question.filter(|q| *q != Question::StaysInMenuBar) {
                return self.check(&question);
            }
            match self.next(&leaving) {
                Step::Ask(question) => {
                    // Only one question about the changes at a time
                    self.models.editing.stop_asking();
                    if question == Question::Unsaved {
                        self.go_to(Screen::Models);
                    }
                    self.question.set(Some(question));
                    return self.open();
                }
                Step::Stop(target) => {
                    self.change(|leaving| leaving.has_stopped = true);
                    self.server.stop(target);
                }
                Step::Wait => return,
                Step::WaitForLateLoad => return self.look_again_later(),
                Step::Stay => {
                    self.leaving.set(None);
                    return self.show_models();
                }
                Step::Quit => {
                    self.downloads.end();
                    if let Some(Start::Finish(_)) = leaving.start {
                        self.app.learn_model_stays();
                    }
                    self.leaving.set(None);
                    return self.order(Order::Quit);
                }
            }
        }
    }

    fn change(mut self, change: impl FnOnce(&mut Leaving)) {
        if let Some(leaving) = self.leaving.write().as_mut() {
            change(leaving);
        }
    }

    fn next(self, leaving: &Leaving) -> Step {
        let editing = self.models.editing;
        if editing.is_busy() || self.downloads.is_writing() || self.removal.is_busy() {
            return Step::Wait;
        }
        if editing.is_unsaved() && !leaving.discards_changes {
            return Step::Ask(Question::Unsaved);
        }

        let test = self.is_tested();
        if let Some((key, false)) = &test
            && !leaving.ends_test
        {
            return Step::Ask(Question::Testing(key.clone()));
        }
        let starting = match self.server.action.read().as_ref() {
            None => None,
            Some(Running::Stop(_)) => return Step::Wait,
            Some(Running::Start { cancel, .. }) if cancel.is_cancelled() => return Step::Wait,
            Some(Running::Start { entry, .. }) => Some(entry.key.clone()),
        };
        if let (Some(key), None) = (&starting, &leaving.start) {
            return Step::Ask(Question::Loading(key.clone()));
        }
        // Before anything that takes time, so the last question does not come minutes later.
        if let Some(name) = self
            .downloads
            .active_name()
            .filter(|_| !leaving.pauses_downloads)
        {
            return Step::Ask(Question::Downloading(name));
        }
        if starting.is_some() || test.is_some() {
            return Step::Wait;
        }
        let has_acted = leaving.start.is_some() || leaving.has_stopped || leaving.ends_test;
        let is_unhappy =
            self.server.problem.peek().is_some() || self.server.consent.peek().is_some();
        if has_acted && is_unhappy {
            return Step::Stay;
        }
        // Without the app, nobody would unload the model. Afterwards, the app has to look again first,
        // or it would ask what to do with a model that is gone.
        if *self.is_waiting.peek() || self.server.may_show_late_load() {
            return Step::WaitForLateLoad;
        }

        let views = self.views();
        let Some((name, target)) = views.stays() else {
            return Step::Quit;
        };
        if leaving.stops_model && !leaving.has_stopped {
            return Step::Stop(target);
        }
        let is_agreed = leaving.leaves_model
            || leaving.has_stopped
            || matches!(leaving.start, Some(Start::Finish(_)));
        if is_agreed || self.app.knows_model_stays() {
            return Step::Quit;
        }
        Step::Ask(Question::Stays(name.map(str::to_owned)))
    }

    /// The world goes on while the question is open. It never quits without a click then, but it
    /// must not offer what is not possible any more either.
    fn check(mut self, question: &Question) {
        let is_starting = |key: &str| {
            let action = self.server.action.read();
            matches!(action.as_ref(), Some(Running::Start { entry, cancel, .. })
                if entry.key == key && !cancel.is_cancelled())
        };
        let running = self
            .views()
            .stays()
            .map(|(name, _)| Question::Stays(name.map(str::to_owned)));
        let downloading = self.downloads.active_name().map(Question::Downloading);
        let is_valid = match question {
            Question::StaysInMenuBar => true,
            Question::Downloading(_) => downloading.as_ref() == Some(question),
            Question::Unsaved => self.models.editing.is_unsaved(),
            Question::Testing(key) => self.is_tested() == Some((key.clone(), false)),
            Question::Loading(key) => is_starting(key),
            Question::Stays(_) => running.as_ref() == Some(question),
        };
        if is_valid {
            return;
        }
        let was_busy = matches!(question, Question::Loading(_) | Question::Testing(_));
        if was_busy && running.is_some() {
            return self.question.set(running);
        }
        // The next one of the queue
        if matches!(question, Question::Downloading(_)) && downloading.is_some() {
            return self.question.set(downloading);
        }
        self.question.set(None);
        self.leaving.set(None);
    }

    fn look_again_later(mut self) {
        if self.is_waiting.replace(true) {
            return;
        }
        info!("LM Studio may still finish a load that was cancelled");
        // Not `spawn`: this is no task of the component that happens to be active.
        spawn_forever(async move {
            loop {
                sleep(LATE_LOAD_POLL).await;
                if self.leaving.peek().is_none() {
                    break;
                }
                if self.server.control().late_load_left().is_none() {
                    self.server.refresh().await;
                    break;
                }
            }
            self.is_waiting.set(false);
            self.proceed();
        });
    }

    /// What a click in one of the menus does.
    pub fn carry_out(mut self, action: Action) {
        info!("menu: {action:?}");
        match action {
            Action::Start(key) => self.start(&key),
            Action::End => match self.views().main.end() {
                Some(End::Stop(target)) => {
                    self.is_from_menu.set(true);
                    self.server.stop(target);
                    self.follow_now();
                }
                Some(End::Cancel) => self.server.cancel(),
                None => info!("nothing to stop"),
            },
            Action::Open => self.open(),
            Action::Show => self.show_models(),
            Action::Downloads => {
                self.go_to(Screen::Find);
                self.open();
            }
            Action::Test => match self.tests.place() {
                Some(Place::Model(id)) => {
                    self.models.select(&id);
                    self.show_models();
                }
                Some(Place::TestsScreen) | None => {
                    let mut is_comparing = self.tests.is_comparing;
                    is_comparing.set(false);
                    self.go_to(Screen::Tests);
                    self.open();
                }
            },
            Action::Settings => {
                self.go_to(Screen::Settings);
                self.open();
            }
            Action::Close => {
                self.close();
            }
            Action::Quit => self.quit(false),
            Action::StopAndQuit => self.quit(true),
        }
    }

    fn start(mut self, key: &str) {
        let views = self.views();
        let Some(wish) = self.models.wish(key) else {
            return;
        };
        if self.server.runs(&wish.entry) || !views.can_start(&wish.entry) {
            return;
        }
        self.is_from_menu.set(true);
        self.server.start(wish);
        self.follow_now();
    }

    /// Some questions are there at once: whether to unload a model of somebody else, or to end a test.
    fn follow_now(self) {
        let asks = self.server.consent.peek().is_some();
        self.follow(asks, self.server.action.peek().is_some());
    }
}

/// What a button in the message does
type Answer = (&'static str, fn(WindowState));

/// Text and buttons. The first button changes nothing, like Escape.
fn message(
    question: Option<&Question>,
    leaving: Option<&Leaving>,
    texts: &Texts,
) -> Option<(String, Vec<Answer>)> {
    let stay: Answer = (texts.dont_quit, WindowState::stay);
    Some(match (question, leaving) {
        (Some(Question::StaysInMenuBar), _) => (
            texts.stays_in_menu_bar.to_owned(),
            vec![
                (texts.cancel, WindowState::stay),
                (texts.quit, |window| {
                    window.stay();
                    window.quit(false);
                }),
                (texts.close_window, |window| {
                    window.close();
                }),
            ],
        ),
        (Some(Question::Unsaved), _) => (
            format!("{} {}", texts.unsaved_question, texts.lost_by_quitting),
            vec![
                (texts.keep_editing, WindowState::stay),
                (texts.discard_and_quit, |window| {
                    window.agree(|leaving| leaving.discards_changes = true);
                }),
            ],
        ),
        (Some(Question::Loading(key)), _) => (
            (texts.quit_while_loading)(key),
            vec![
                stay,
                (texts.cancel_and_quit, |window| {
                    window.server.cancel();
                    window.agree(|leaving| leaving.start = Some(Start::Cancel));
                }),
                (texts.quit_when_ready, WindowState::finish_start),
            ],
        ),
        (Some(Question::Testing(key)), _) => {
            let (text, button) = match key {
                Some(key) => ((texts.quit_while_testing)(key), texts.end_test_and_quit),
                None => (texts.quit_while_queue.to_owned(), texts.end_queue_and_quit),
            };
            let end: Answer = (button, |window| {
                window.tests.cancel();
                window.agree(|leaving| leaving.ends_test = true);
            });
            (text, vec![stay, end])
        }
        (Some(Question::Downloading(name)), _) => (
            (texts.quit_while_downloading)(name),
            vec![
                stay,
                (texts.pause_and_quit, |window| {
                    window.agree(|leaving| leaving.pauses_downloads = true);
                }),
            ],
        ),
        (Some(Question::Stays(name)), _) => (
            (texts.quit_while_running)(name.as_deref().unwrap_or(texts.the_model)),
            vec![
                stay,
                (texts.stop_and_quit, |window| {
                    window.agree(|leaving| leaving.stops_model = true);
                }),
                (texts.quit, |window| {
                    window.agree(|leaving| leaving.leaves_model = true);
                }),
            ],
        ),
        (None, Some(leaving)) => {
            let text = match &leaving.start {
                Some(Start::Finish(key)) => (texts.quits_after_start)(key),
                _ => texts.quits_soon.to_owned(),
            };
            (text, vec![stay])
        }
        (None, None) => return None,
    })
}

impl WindowState {
    fn finish_start(self) {
        let question = self.question.peek().clone();
        if let Some(Question::Loading(key)) = question {
            self.agree(|leaving| leaving.start = Some(Start::Finish(key)));
        }
    }
}

/// Above every screen: what closing the window means, and the questions on the way out.
#[component]
pub fn WindowMessage() -> Element {
    let texts = use_context::<AppState>().texts();
    let window = use_context::<WindowState>();
    let mut place: Focus = use_signal(|| None);
    let question = window.question.read();
    let message = message(question.as_ref(), window.leaving.read().as_ref(), texts);

    rsx! {
        // Gets the keyboard focus when the question disappears.
        div { tabindex: "-1", onmounted: move |event| place.set(Some(event.data())),
            if let Some((text, answers)) = message {
                div {
                    // Another question is another box, so VoiceOver reads it too.
                    key: "{text}",
                    id: "window-message",
                    class: "notice question",
                    role: "group",
                    aria_labelledby: "window-question",
                    tabindex: "-1",
                    onkeydown: move |event| {
                        if event.key() == Key::Escape {
                            focus(place);
                            window.stay();
                        }
                    },
                    onmounted: move |event| focus_on(event.data()),
                    p { id: "window-question", {text} }
                    div { class: "buttons",
                        for (label , answer) in answers {
                            button {
                                key: "{label}",
                                r#type: "button",
                                class: "button",
                                tabindex: "0",
                                onclick: move |_| {
                                    focus(place);
                                    answer(window);
                                },
                                {label}
                            }
                        }
                    }
                }
            }
        }
    }
}
