//! Tests of models: the one place that runs them, what a test is doing right now, and all results.
//!
//! Nothing here belongs to a component. A test goes on while another screen is open, while the window
//! is closed and while the screen is locked. The page only draws what is in the signals.

mod queue;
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
use llm_core::compare::Order;
use llm_core::control::{Cancel, Occupant, Plan, Target};
use llm_core::i18n::Texts;
use llm_core::model::Model;
use llm_core::registry::Entry;
use llm_core::results::{self, Results};
use llm_core::trial;
use llm_core::trial::{
    Ending, Options, Part, Progress, QueueCancel, Report, Rest, Surroundings, Tested, TrialError,
};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::spawn_blocking;
use tokio::time::timeout_at;

use self::queue::Queue;
#[cfg(test)]
pub use self::queue::Running;
use self::queue::is_own;
pub use self::queue::{Before, Turn};
pub use self::view::{
    CancelButtons, LastTest, NotRead, TestNote, TestPanel, TestResult, TestStatus, Waiting, brief,
    program_name, speed_text, technical, time, what_it_does,
};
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

/// A test that is going on, or several of them in one go
#[derive(Debug, Clone)]
pub struct Testing {
    pub model_id: String,
    pub key: String,
    /// `None` until the test has said something
    pub now: Option<Progress>,
    pub since: Instant,
    /// Happens as soon as the test has ended.
    next: Option<Next>,
    cancel: Cancel,
    /// Only for the tests that were started on the Tests screen, also if it is a single one
    pub in_queue: Option<InQueue>,
    /// Nothing is left to do, not even to stop the model.
    is_over: Arc<AtomicBool>,
}

/// The place of a test among several ones
#[derive(Debug, Clone)]
pub struct InQueue {
    /// Starts at 0
    pub number: usize,
    pub of: usize,
    /// What happens between the tests
    pub pause: Option<Pause>,
    cancel: QueueCancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pause {
    /// The next test does not begin yet.
    Rests(Rest),
    /// All tests are over. The model that ran before starts again.
    StartsFormer,
}

impl Testing {
    fn new(model: &Model, entry: &Entry) -> Self {
        Self {
            model_id: model.id.clone(),
            key: entry.key.clone(),
            now: None,
            since: Instant::now(),
            next: None,
            cancel: Cancel::default(),
            in_queue: None,
            is_over: Arc::default(),
        }
    }

    /// Also cancels all tests that come after it.
    pub fn cancel(&self) {
        match &self.in_queue {
            Some(queue) => queue.cancel.cancel_all(),
            None => self.cancel.cancel(),
        }
    }

    /// The next one goes on.
    fn cancel_one(&self) {
        match &self.in_queue {
            Some(queue) => queue.cancel.cancel_one(queue.number),
            None => self.cancel.cancel(),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        match &self.in_queue {
            Some(queue) => queue.cancel.is_one_cancelled(queue.number),
            None => self.cancel.is_cancelled(),
        }
    }

    /// Nobody can lose a result any more: everything is cancelled or measured.
    pub fn is_ending(&self) -> bool {
        let is_last = match &self.in_queue {
            Some(queue) if queue.cancel.is_cancelled() => return true,
            Some(queue) if queue.pause == Some(Pause::StartsFormer) => return true,
            Some(queue) => queue.number + 1 >= queue.of,
            None => true,
        };
        is_last && (self.is_cancelled() || self.now == Some(Progress::Stopping))
    }

    /// Does something else afterwards. The model from before would only be in its way.
    pub fn then(&mut self, next: Next) {
        match &self.in_queue {
            Some(queue) => queue.cancel.give_way(),
            None if !self.is_ending() => self.cancel.cancel(),
            None => {}
        }
        self.next = Some(next);
    }

    pub fn next(&self) -> Option<&Next> {
        self.next.as_ref()
    }

    pub fn into_next(self) -> Option<Next> {
        self.next
    }

    /// For a question that would end it. `None` for several tests: until the answer comes, another
    /// one can have its turn.
    pub fn name(&self) -> Option<String> {
        let is_one = self.position().is_none();
        is_one.then(|| self.key.clone())
    }

    /// `2 of 5`, only if there is more than one
    pub fn position(&self) -> Option<(usize, usize)> {
        let queue = self.in_queue.as_ref()?;
        (queue.of > 1).then_some((queue.number + 1, queue.of))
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

/// The model from before, but only while it starts again
fn former_of(testing: &Testing, queue: Option<&Queue>) -> Option<String> {
    let starts = testing.in_queue.as_ref()?.pause == Some(Pause::StartsFormer);
    queue.filter(|_| starts)?.former_key()
}

/// What a test is doing, as far as it is shown outside of the details
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Begins,
    /// Between two tests
    Rests(Rest),
    Starts,
    /// Without the step of a job
    Part(Part),
    Stops,
    Cancelling,
    /// After several tests
    StartsFormer,
    Done,
    WithoutResult,
    /// All of them have ended. Some have a result.
    AllDone {
        with_result: usize,
        of: usize,
    },
}

impl Stage {
    fn of(testing: &Testing) -> Self {
        let pause = testing.in_queue.as_ref().and_then(|queue| queue.pause);
        if pause == Some(Pause::StartsFormer) {
            return Self::StartsFormer;
        }
        if testing.is_cancelled() {
            return Self::Cancelling;
        }
        if let Some(Pause::Rests(why)) = pause {
            return Self::Rests(why);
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
            Self::Rests(Rest::Memory) => texts.waits_for_memory,
            Self::Rests(Rest::Heat) => texts.waits_for_cool_mac,
            Self::StartsFormer => texts.starts_former,
            Self::AllDone { with_result, of } => return (texts.tests_done)(with_result, of),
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

    /// Nothing went wrong.
    pub fn is_good(self) -> bool {
        match self {
            Self::AllDone { with_result, of } => with_result == of,
            stage => stage == Self::Done,
        }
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
    /// Where the line leads
    pub place: Place,
    pub key: String,
    pub stage: Stage,
    /// See [`Testing::position`].
    pub position: Option<(usize, usize)>,
}

/// Where there is more about a test
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// The details of the model with this id
    Model(String),
    TestsScreen,
}

impl Line {
    /// `Test von qwen3.6: Werkzeug-Aufruf 4 von 10`, or `Test 2 von 5, qwen3.6: …`
    pub fn text(&self, texts: &Texts) -> String {
        let stage = self.stage.text(texts);
        match (self.stage, self.position) {
            (Stage::AllDone { .. }, _) => stage,
            (Stage::StartsFormer, _) => format!("{}: {stage}", self.key),
            (_, Some((number, of))) => {
                (texts.test_line_of)(&(texts.test_of)(number, of), &self.key, &stage)
            }
            (now, None) if now.has_ended() => format!("{stage}: {}", self.key),
            (_, None) => (texts.test_line)(&self.key, &stage),
        }
    }

    fn is_same_kind(&self, other: &Self) -> bool {
        let same = |line: &Self| (line.place.clone(), line.key.clone(), line.position);
        same(self) == same(other) && self.stage.is_same_kind(other.stage)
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
    /// The tests of the last queue, also while it runs
    pub queue: Signal<Option<Queue>>,
    /// What has to be answered before a queue begins
    pub before: Signal<Option<Before>>,
    /// Between a click and the question, or the first start
    pub is_preparing: Signal<bool>,
    /// How the last removal of a result has ended, with the message of the system if it has not worked
    pub removed: Signal<Option<Result<(), String>>>,
    /// What is chosen on the Tests screen, so it is still there after a look at another one
    pub order: Signal<Order>,
    pub chosen: Signal<Vec<String>>,
    pub opened: Signal<Option<String>>,
    pub is_comparing: Signal<bool>,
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
            queue: signal(None),
            before: signal(None),
            is_preparing: signal(false),
            removed: signal(None),
            order: signal(Order::default()),
            chosen: signal(Vec::new()),
            opened: signal(None),
            is_comparing: signal(false),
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
        self.use_queue_seen(visible);
    }

    /// Whether the page that this line leads to is open
    pub fn is_open(self, place: &Place) -> bool {
        match place {
            Place::Model(id) => self.shows_details_of(id),
            Place::TestsScreen => (self.app.screen)() == Screen::Tests && !(self.is_comparing)(),
        }
    }

    /// The model that ran before the tests, while it starts again
    pub fn starting_former(self) -> Option<String> {
        former_of(
            self.server.test.read().as_ref()?,
            self.queue.read().as_ref(),
        )
    }

    /// Whether the details of this model are open
    pub fn shows_details_of(self, model_id: &str) -> bool {
        (self.app.screen)() == Screen::Models
            && self.models.selected_id().as_deref() == Some(model_id)
    }

    /// Where there is more about the test that is running, or about the last one
    pub fn place(self) -> Option<Place> {
        Some(self.line()?.place)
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

    /// Ends the test, and all that would come after it.
    pub fn cancel(self) {
        let mut test = self.server.test;
        if let Some(testing) = test.write().as_mut() {
            info!("the test of {} is cancelled", testing.key);
            testing.cancel();
        }
        self.show_outside();
    }

    /// Ends the test of this model. The next one has its turn then.
    pub fn cancel_one(self) {
        let mut test = self.server.test;
        if let Some(testing) = test.write().as_mut() {
            info!("only the test of {} is cancelled", testing.key);
            testing.cancel_one();
        }
        self.show_outside();
    }

    fn start_after(mut self, wish: TestWish, agreed: Vec<Occupant>) {
        if self.server.is_busy() {
            return;
        }
        let testing = Testing::new(&wish.model, &wish.wish.entry);
        let (cancel, is_over) = (testing.cancel.clone(), Arc::clone(&testing.is_over));
        self.ended.set(None);
        self.queue.set(None);
        self.before.set(None);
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
            self.follow(news, |now| self.note(now)).await;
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

    /// Takes all news until there are no more, and shows them outside, but not too often.
    async fn follow<T>(self, mut news: UnboundedReceiver<T>, take: impl Fn(T)) {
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
            take(new);
            due = self.show_outside();
        }
    }

    fn note(self, now: Progress) {
        let mut test = self.server.test;
        let before = test.write().as_mut().and_then(|test| test.now.replace(now));
        let has_started = |now| matches!(now, Some(Progress::Starting(_)));
        if has_started(before) && !has_started(Some(now)) {
            self.server.look_now();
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
            // The second one only exists in a queue.
            Ending::TakenOver | Ending::Occupied => {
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

    /// Forgets one result. The user has been asked before.
    pub fn remove(mut self, report: Report) {
        self.removed.set(None);
        // Not `spawn`: the task would end together with the row of the result.
        spawn_forever(async move {
            let name = report.subject.key.clone();
            self.unsaved.write().retain(|other| *other != report);
            let paths = self.server.paths();
            let removed = spawn_blocking(move || results::remove(&paths, &report)).await;
            let removed = match removed {
                Ok(removed) => removed.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            match &removed {
                Ok(_) => info!("a result of {name} is removed"),
                Err(error) => error!("a result of {name} cannot be removed: {error}"),
            }
            self.read_results().await;
            self.removed.set(Some(removed.map(|_| ())));
        });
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
            let former = former_of(testing, self.queue.peek().as_ref());
            return Some(Line {
                place: match testing.in_queue {
                    Some(_) => Place::TestsScreen,
                    None => Place::Model(testing.model_id.clone()),
                },
                position: testing.position().filter(|_| former.is_none()),
                key: former.unwrap_or_else(|| testing.key.clone()),
                stage: Stage::of(testing),
            });
        }
        if let Some(queue) = self.queue.peek().as_ref() {
            return queue.line();
        }
        let ended = self.ended.peek();
        let ended = ended.as_ref().filter(|ended| !ended.is_seen)?;
        Some(Line {
            place: Place::Model(ended.model_id.clone()),
            key: ended.key.clone(),
            stage: match ended.how {
                How::Done { .. } => Stage::Done,
                How::TakenOver | How::Failed(_) => Stage::WithoutResult,
            },
            position: None,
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

    /// A deleted model cannot be tested any more. Its results stay.
    pub fn forget(mut self, model: &Model, entries: &[Entry]) {
        let gone = crate::tests::rows_of(model, entries, &self.results.peek());
        if self.chosen.peek().iter().any(|id| gone.contains(id)) {
            self.chosen.write().retain(|id| !gone.contains(id));
        }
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
