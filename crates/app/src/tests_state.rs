//! Tests of models: the one place that runs them, what a test is doing right now, and all results.
//!
//! Nothing here belongs to a component. A test goes on while another screen is open, while the window
//! is closed and while the screen is locked. The page only draws what is in the signals.

#[cfg(test)]
pub mod tests;
mod view;

use std::mem::discriminant;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::control::{Cancel, Occupant, Plan, Target};
use llm_core::i18n::Texts;
use llm_core::model::Model;
use llm_core::results::Results;
use llm_core::trial;
use llm_core::trial::{Ending, Options, Part, Progress, Report, Surroundings, Tested, TrialError};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::spawn_blocking;
use tokio::time::timeout_at;

pub use self::view::{LastTest, TestNote, TestPanel, TestStatus};
use crate::downloads::DownloadsState;
use crate::models::ModelsState;
use crate::server::{Consent, Host, Problem, ServerState, Task, View, Wish};
use crate::state::{AppState, Screen, signal, value};

/// How long the end of the app waits for the end of a test. The model needs a moment to stop.
const LAST_MOMENT: Duration = Duration::from_secs(8);

/// How the tests work. The tests of the app have less time, and a Mac that is always quiet.
#[derive(Clone)]
pub struct TestAccess {
    pub timing: trial::Timing,
    /// How often a number in the sidebar and in the menu bar changes at most, so an open menu stays
    /// calm
    pub calm: Duration,
    /// `None` for this Mac itself
    pub surroundings: Option<Surroundings>,
}

impl Default for TestAccess {
    fn default() -> Self {
        Self {
            timing: trial::Timing::default(),
            calm: Duration::from_secs(10),
            surroundings: None,
        }
    }
}

/// A model that the user wants to test
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestWish {
    pub wish: Wish,
    pub model: Model,
    /// Models of the app that have to make room and do not start again afterwards. A normal start does
    /// not ask for them, because its button already says that it switches.
    pub replaces: Vec<String>,
}

/// What the user wants to do although a test is running
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Start(Wish),
    Stop(Target),
}

/// A test that is going on
#[derive(Debug, Clone)]
pub struct Testing {
    pub model_id: String,
    pub key: String,
    /// `None` until the test has said something
    pub now: Option<Progress>,
    pub since: Instant,
    /// Happens as soon as the test has ended.
    pub next: Option<Next>,
    cancel: Cancel,
    /// Nothing is left to do, not even to stop the model.
    is_over: Arc<AtomicBool>,
}

impl Testing {
    fn new(wish: &TestWish) -> Self {
        Self {
            model_id: wish.model.id.clone(),
            key: wish.wish.entry.key.clone(),
            now: None,
            since: Instant::now(),
            next: None,
            cancel: Cancel::default(),
            is_over: Arc::default(),
        }
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Nobody can lose a result any more: it was cancelled, or everything is measured.
    pub fn is_ending(&self) -> bool {
        self.is_cancelled() || self.now == Some(Progress::Stopping)
    }
}

/// How the last test has ended, if it was not cancelled
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub model_id: String,
    pub key: String,
    pub how: How,
    /// The user has seen it in the details.
    is_seen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum How {
    Done {
        /// Why the result is only in memory
        not_stored: Option<String>,
    },
    TakenOver,
    Failed(TrialError),
}

/// What a test is doing, as far as it is shown outside of the details
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Begins,
    Starts,
    /// Without the step of a job
    Part(Part),
    Stops,
    Cancelling,
    Done,
    WithoutResult,
}

impl Stage {
    fn of(testing: &Testing) -> Self {
        if testing.is_cancelled() {
            return Self::Cancelling;
        }
        match testing.now {
            None => Self::Begins,
            Some(Progress::Starting(_)) => Self::Starts,
            Some(Progress::Testing(Part::Job {
                job, number, of, ..
            })) => Self::Part(Part::Job {
                job,
                number,
                of,
                step: 0,
            }),
            Some(Progress::Testing(part)) => Self::Part(part),
            Some(Progress::Stopping) => Self::Stops,
        }
    }

    pub fn text(self, texts: &Texts) -> String {
        match self {
            Self::Begins => texts.test_begins,
            Self::Starts => texts.test_starts,
            Self::Part(Part::Job { number, of, .. }) => return (texts.test_job)(number, of),
            Self::Part(part) => return (texts.test_part)(part),
            Self::Stops => texts.test_stops,
            Self::Cancelling => texts.test_cancelling,
            Self::Done => texts.test_done,
            Self::WithoutResult => texts.test_without_result,
        }
        .to_owned()
    }

    fn has_ended(self) -> bool {
        matches!(self, Self::Done | Self::WithoutResult)
    }

    /// Only a number has changed.
    fn is_same_kind(self, other: Self) -> bool {
        match (self, other) {
            (Self::Part(one), Self::Part(other)) => discriminant(&one) == discriminant(&other),
            (one, other) => one == other,
        }
    }
}

/// What the sidebar and the menu bar show of a test
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub model_id: String,
    pub key: String,
    pub stage: Stage,
}

impl Line {
    /// `Test von qwen3.6: Werkzeug-Aufruf 4 von 10`
    pub fn text(&self, texts: &Texts) -> String {
        let stage = self.stage.text(texts);
        if self.stage.has_ended() {
            format!("{stage}: {}", self.key)
        } else {
            (texts.test_line)(&self.key, &stage)
        }
    }

    fn is_same_kind(&self, other: &Self) -> bool {
        self.model_id == other.model_id && self.stage.is_same_kind(other.stage)
    }
}

#[derive(Clone, Copy)]
pub struct TestsState {
    app: AppState,
    server: ServerState,
    models: ModelsState,
    downloads: DownloadsState,
    access: CopyValue<TestAccess>,
    pub results: Signal<Results>,
    /// Why the stored results are not there
    pub not_read: Signal<Option<String>>,
    /// Results that are only in memory
    unsaved: CopyValue<Vec<Report>>,
    pub ended: Signal<Option<Ended>>,
    /// Changes less often than the test, see [`TestAccess::calm`].
    pub outside: Signal<Option<Line>>,
    outside_changed: CopyValue<Instant>,
}

impl TestsState {
    /// Reads the results, but tests nothing.
    pub fn new(
        app: AppState,
        server: ServerState,
        models: ModelsState,
        downloads: DownloadsState,
        access: TestAccess,
    ) -> Self {
        let state = Self {
            app,
            server,
            models,
            downloads,
            access: value(access),
            results: signal(Results::default()),
            not_read: signal(None),
            unsaved: value(Vec::new()),
            ended: signal(None),
            outside: signal(None),
            outside_changed: value(Instant::now()),
        };
        spawn_forever(state.read_results());
        state
    }

    /// Whoever looks at the details of the tested model needs no line that leads there.
    pub fn use_followers(self, visible: ReadSignal<bool>) {
        let mut ended = self.ended;
        use_effect(move || {
            let is_new = |ended: &Ended| !ended.is_seen && self.shows_details_of(&ended.model_id);
            let is_seen = visible() && ended.read().as_ref().is_some_and(is_new);
            if is_seen {
                if let Some(ended) = ended.write().as_mut() {
                    ended.is_seen = true;
                }
                self.show_outside();
            }
        });
    }

    /// Whether the details of this model are open
    pub fn shows_details_of(self, model_id: &str) -> bool {
        (self.app.screen)() == Screen::Models
            && self.models.selected_id().as_deref() == Some(model_id)
    }

    /// The model that is tested, or that was
    pub fn model_id(self) -> Option<String> {
        let testing = self.server.test.peek();
        let testing = testing.as_ref().map(|testing| testing.model_id.clone());
        testing.or_else(|| Some(self.ended.peek().as_ref()?.model_id.clone()))
    }

    /// Also names the models that would have to make room now.
    pub fn wish(self, wish: Wish, model: Model) -> TestWish {
        let list = self.models.list.peek();
        let views = self.server.views(&list.entries());
        let entry = &wish.entry;
        let is_it = |view: &View| match &view.host {
            Host::LmStudio(_) => view.model_name.as_ref() == Some(&entry.model_name()),
            _ => view.entry.as_ref().is_some_and(|own| own.key == entry.key),
        };
        // Those of others are asked for anyway.
        let is_own = |view: &View| match &view.host {
            Host::LlamaServer => true,
            Host::LmStudio(instance) => instance.as_ref().is_some_and(|i| i.is_own()),
            Host::Ollama(_) => false,
        };
        let all = std::iter::once(&views.main).chain(&views.rest);
        let running: Vec<&View> = all.filter(|view| view.runs()).collect();
        let is_there = running.iter().any(|view| is_it(view));
        let others = running.into_iter().filter(|view| !is_there && is_own(view));
        let replaces = others.filter_map(|view| view.name.clone()).collect();
        TestWish {
            wish,
            model,
            replaces,
        }
    }

    /// Tests the model. Does nothing while something else is going on, so a double click tests it only
    /// once.
    pub fn start(self, wish: TestWish) {
        self.start_after(wish, Vec::new());
    }

    /// The user has said yes to the question above the list of models.
    pub fn agree(self) {
        let consent = self.server.consent.peek().clone();
        let Some(Consent::Test(wish, agreed)) = consent else {
            return self.server.agree();
        };
        let wish = TestWish {
            wish: Wish {
                too_big: None,
                ..wish.wish
            },
            replaces: Vec::new(),
            ..*wish
        };
        self.start_after(wish, agreed);
    }

    pub fn cancel(self) {
        let mut test = self.server.test;
        if let Some(testing) = test.write().as_mut() {
            info!("the test of {} is cancelled", testing.key);
            testing.cancel();
        }
        self.show_outside();
    }

    fn start_after(mut self, wish: TestWish, agreed: Vec<Occupant>) {
        if self.server.is_busy() {
            return;
        }
        let testing = Testing::new(&wish);
        let (cancel, is_over) = (testing.cancel.clone(), Arc::clone(&testing.is_over));
        self.ended.set(None);
        self.server.begin_test(testing);
        self.show_outside();
        let control = self.server.control();
        let options = self.options();
        // Not `spawn`: the task would end together with the details that have the button.
        spawn_forever(async move {
            let key = &wish.wish.entry.key;
            info!("test of {key}");
            let (sender, news) = unbounded_channel();
            let wanted = wish.clone();
            let test = spawn_blocking(move || {
                let plan = Plan {
                    entry: &wanted.wish.entry,
                    need: wanted.wish.need,
                    asks_first: wanted.wish.too_big.is_some() || !wanted.replaces.is_empty(),
                };
                let progress = |now| {
                    // Fails only if the window is gone, and then nobody needs to know.
                    let _ = sender.send(now);
                };
                let tested =
                    control.test(plan, &wanted.model, &agreed, &options, &cancel, &progress);
                is_over.store(true, Ordering::Release);
                tested
            });
            // Ends together with the test, because the sender is gone then.
            self.follow(news).await;
            let tested = test.await.unwrap_or_else(|error| Tested {
                ending: Ending::Failed(TrialError::System(error.to_string())),
                left: None,
            });
            self.finish(wish, tested).await;
        });
    }

    fn options(self) -> Options {
        let access = self.access.peek();
        let of_this_mac = || Surroundings::of_this_mac(self.downloads.activity());
        Options {
            surroundings: access.surroundings.clone().unwrap_or_else(of_this_mac),
            timing: access.timing,
        }
    }

    async fn follow(self, mut news: UnboundedReceiver<Progress>) {
        let mut test = self.server.test;
        // When the line outside may show the last number
        let mut due: Option<Instant> = None;
        loop {
            let new = match due {
                None => news.recv().await,
                Some(at) => match timeout_at(at.into(), news.recv()).await {
                    Ok(new) => new,
                    // The next news may be minutes away.
                    Err(_) => {
                        due = self.show_outside();
                        continue;
                    }
                },
            };
            let Some(new) = new else {
                return;
            };
            let before = test.write().as_mut().and_then(|test| test.now.replace(new));
            let has_started = |now| matches!(now, Some(Progress::Starting(_)));
            if has_started(before) && !has_started(Some(new)) {
                self.server.look_now();
            }
            due = self.show_outside();
        }
    }

    /// The new state of the server is read before the test counts as finished, so the old one never
    /// appears in between.
    async fn finish(mut self, wish: TestWish, tested: Tested) {
        let key = wish.wish.entry.key.clone();
        let mut consent = None;
        let mut problem = None;
        let how = match tested.ending {
            Ending::Done { report, not_stored } => {
                info!("test of {key} finished after {:.0} s", report.seconds);
                if let Some(error) = &not_stored {
                    error!("the result of the test is not stored: {error}");
                    self.unsaved.write().push(*report);
                }
                self.read_results().await;
                Some(How::Done { not_stored })
            }
            Ending::Cancelled => {
                info!("test of {key} cancelled");
                None
            }
            Ending::Asks(occupants) => {
                info!("test of {key} needs a yes for {occupants:?}");
                consent = Some(Consent::Test(Box::new(wish.clone()), occupants));
                None
            }
            Ending::TakenOver => {
                info!("test of {key} ended by someone else");
                Some(How::TakenOver)
            }
            Ending::NotStarted(failure) => {
                error!("test of {key}: the start failed: {failure}");
                problem = Some(Problem {
                    task: Task::Start(Some(key.clone())),
                    failure,
                });
                None
            }
            Ending::Failed(error) => {
                error!("test of {key} failed: {error}");
                Some(How::Failed(error))
            }
        };
        if let Some(failure) = tested.left {
            error!("test of {key} has left something: {failure}");
            problem = Some(Problem {
                task: Task::AfterTest,
                failure,
            });
        }
        self.server.refresh().await;
        self.ended.set(how.map(|how| Ended {
            model_id: wish.model.id,
            key,
            how,
            is_seen: false,
        }));
        self.server.end_test(consent, problem);
        self.show_outside();
    }

    async fn read_results(mut self) {
        let paths = self.server.paths();
        let read = spawn_blocking(move || Results::load(&paths)).await;
        let read = match read {
            Ok(read) => read.map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        };
        let mut results = match read {
            Ok(results) => {
                if results.unreadable > 0 {
                    warn!("{} test results are not readable", results.unreadable);
                }
                self.not_read.set(None);
                results
            }
            Err(error) => {
                error!("test results: {error}");
                self.not_read.set(Some(error));
                Results::default()
            }
        };
        results.reports.extend(self.unsaved.peek().iter().cloned());
        self.results.set(results);
    }

    fn line(self) -> Option<Line> {
        if let Some(testing) = self.server.test.peek().as_ref() {
            return Some(Line {
                model_id: testing.model_id.clone(),
                key: testing.key.clone(),
                stage: Stage::of(testing),
            });
        }
        let ended = self.ended.peek();
        let ended = ended.as_ref().filter(|ended| !ended.is_seen)?;
        Some(Line {
            model_id: ended.model_id.clone(),
            key: ended.key.clone(),
            stage: match ended.how {
                How::Done { .. } => Stage::Done,
                How::TakenOver | How::Failed(_) => Stage::WithoutResult,
            },
        })
    }

    /// Shows at once what the test is doing, but a new number only from time to time. Returns when to
    /// try it again.
    fn show_outside(mut self) -> Option<Instant> {
        let line = self.line();
        let due = {
            let shown = self.outside.peek();
            if *shown == line {
                return None;
            }
            let both = shown.as_ref().zip(line.as_ref());
            let only_number = both.is_some_and(|(shown, line)| shown.is_same_kind(line));
            let due = *self.outside_changed.peek() + self.access.peek().calm;
            only_number
                .then_some(due)
                .filter(|due| *due > Instant::now())
        };
        if due.is_none() {
            self.outside_changed.set(Instant::now());
            self.outside.set(line);
        }
        due
    }

    /// The user has read why there is no result.
    pub fn close_note(mut self) {
        self.ended.set(None);
        self.show_outside();
    }

    /// Ends the test and stops its model. Only for the moment when macOS ends the app without asking it:
    /// no task runs any more, so this waits by itself.
    pub fn end(self) {
        let is_over = {
            let testing = self.server.test.peek();
            let Some(testing) = testing.as_ref() else {
                return;
            };
            testing.cancel();
            Arc::clone(&testing.is_over)
        };
        let start = Instant::now();
        while !is_over.load(Ordering::Acquire) && start.elapsed() < LAST_MOMENT {
            thread::sleep(Duration::from_millis(20));
        }
        info!("test ended together with the app");
    }
}
