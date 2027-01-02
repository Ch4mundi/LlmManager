//! Several tests in one go. The core runs them on a thread of its own, so a page that macOS has put to
//! sleep changes nothing. Here is what is asked before, and what has become of each model.

use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::control::Occupant;
use llm_core::model::Model;
use llm_core::registry::Entry;
use llm_core::trial::{
    self, Ending, Former, Item, News, PowerHint, Program, QueueCancel, Subject, TrialError,
};
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::spawn_blocking;

use super::{InQueue, Line, Pause, Place, Stage, Testing, TestsState};
use crate::models::ListState;
use crate::server::{Host, Problem, Task, View, Wish};
use crate::tests::{id_of, new_id};

/// A model of the app that runs while the tests are prepared, and that makes room for them
#[derive(Debug, Clone, PartialEq)]
pub struct Running {
    pub name: String,
    /// How it is started again. `None` if nobody knows it.
    pub entry: Option<Entry>,
}

/// What has to be answered before the first test begins, so nobody has to sit next to them
#[derive(Debug, Clone, PartialEq)]
pub struct Before {
    /// In the order of the tests
    pub wishes: Vec<(Wish, Model)>,
    /// What is in the way of each of them
    pub occupants: Vec<Vec<Occupant>>,
    pub former: Option<Running>,
    pub power: Vec<PowerHint>,
    /// How long all of them take together
    pub minutes: RangeInclusive<u64>,
}

impl Before {
    /// The model that would have to make room, unless only that one is tested
    pub fn makes_room(&self) -> Option<&Running> {
        let former = self.former.as_ref()?;
        let is_it = |(wish, _): &(Wish, Model)| Some(&wish.entry) == former.entry.as_ref();
        (!self.wishes.iter().all(is_it)).then_some(former)
    }

    fn needs_answer(&self) -> bool {
        let is_too_big = |(wish, _): &(Wish, Model)| wish.too_big.is_some();
        !self.power.is_empty()
            || self.makes_room().is_some()
            || self.wishes.iter().any(is_too_big)
            || self.occupants.iter().any(|occupants| !occupants.is_empty())
    }
}

/// The tests that were started in one go, while they run and afterwards
#[derive(Debug, Clone, PartialEq)]
pub struct Queue {
    pub turns: Vec<Turn>,
    pub(super) former: Option<Running>,
    /// What has become of the model that ran before. `None` until all tests are over.
    pub outcome: Option<Former>,
    /// The user has cancelled all of them, so nobody needs a message.
    pub is_cancelled: bool,
    /// The user has seen how they have ended.
    pub(super) is_seen: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub key: String,
    /// `None` until it is over
    pub ended: Option<trial::Turn>,
}

impl Turn {
    pub fn has_result(&self) -> bool {
        let ending = self.ended.as_ref().map(|turn| &turn.tested.ending);
        matches!(ending, Some(Ending::Done { .. }))
    }
}

impl Queue {
    fn new(before: &Before) -> Self {
        let turn = |(wish, _): &(Wish, Model)| Turn {
            key: wish.entry.key.clone(),
            ended: None,
        };
        Self {
            turns: before.wishes.iter().map(turn).collect(),
            former: before.former.clone(),
            outcome: None,
            is_cancelled: false,
            is_seen: false,
        }
    }

    pub fn is_over(&self) -> bool {
        self.outcome.is_some()
    }

    pub fn with_result(&self) -> usize {
        self.turns.iter().filter(|turn| turn.has_result()).count()
    }

    pub fn former_key(&self) -> Option<String> {
        self.former.as_ref().map(|former| former.name.clone())
    }

    /// What the sidebar and the menu bar show afterwards, until somebody has seen it
    pub(super) fn line(&self) -> Option<Line> {
        if !self.is_over() || self.is_seen {
            return None;
        }
        let (stage, key) = match &self.turns[..] {
            [turn] if turn.has_result() => (Stage::Done, turn.key.clone()),
            [turn] => (Stage::WithoutResult, turn.key.clone()),
            turns => {
                let with_result = self.with_result();
                let of = turns.len();
                (Stage::AllDone { with_result, of }, String::new())
            }
        };
        Some(Line {
            place: Place::TestsScreen,
            key,
            stage,
            position: None,
        })
    }
}

impl TestsState {
    /// Tests all of these, one after the other. Asks first if something speaks against it.
    pub fn prepare(mut self, wishes: Vec<(Wish, Model)>) {
        if wishes.is_empty() || self.server.is_busy() || *self.is_preparing.peek() {
            return;
        }
        self.is_preparing.set(true);
        self.before.set(None);
        let former = self.running();
        // Else the model would be stopped for another test and started again for its own.
        let is_running = |wish: &Wish| {
            let entry = former.as_ref().and_then(|former| former.entry.as_ref());
            entry == Some(&wish.entry)
        };
        let (mut first, others): (Vec<_>, Vec<_>) =
            wishes.into_iter().partition(|(wish, _)| is_running(wish));
        first.extend(others);
        let wishes = first;

        let minutes = {
            let results = self.results.peek();
            let programs = wishes
                .iter()
                .map(|(wish, model)| (model, Program::of(&wish.entry.runner)));
            results.usual_minutes(programs)
        };
        let items = items(&wishes, &[]);
        let (control, options) = (self.server.control(), self.options());
        // Not `spawn`: the task would end together with the page that has the button.
        spawn_forever(async move {
            let look =
                spawn_blocking(move || (control.questions(&items), options.surroundings.look()));
            let look = look.await;
            self.is_preparing.set(false);
            let (occupants, around) = match look {
                Ok(look) => look,
                Err(error) => return error!("nobody knows what is in the way: {error}"),
            };
            let before = Before {
                wishes,
                occupants,
                former,
                power: around.power_hints(),
                minutes,
            };
            if before.needs_answer() {
                info!("several tests need a yes: {:?}", before.occupants);
                self.before.set(Some(before));
            } else {
                self.begin(before);
            }
        });
    }

    /// The user has said yes to everything.
    pub fn agree_to_all(mut self) {
        if self.server.is_busy() {
            return;
        }
        let before = self.before.write().take();
        if let Some(before) = before {
            self.begin(before);
        }
    }

    pub fn close_question(mut self) {
        self.before.set(None);
    }

    /// The user has read how the tests have ended.
    pub fn close_summary(mut self) {
        self.queue.set(None);
        self.show_outside();
    }

    /// The rows of the models that have a result from these tests, as far as it is still there
    pub fn compared_after(self, queue: &Queue) -> Vec<String> {
        let results = self.results.read();
        let known: Vec<String> = results
            .reports
            .iter()
            .map(|report| id_of(&report.subject))
            .collect();
        let mut ids = Vec::new();
        for turn in &queue.turns {
            if let Some(ended) = &turn.ended
                && let Ending::Done { report, .. } = &ended.tested.ending
            {
                let id = id_of(&report.subject);
                // Two entries can stand for the same settings.
                if known.contains(&id) && !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        ids
    }

    /// Chooses exactly these rows and shows them next to each other.
    pub fn compare(mut self, ids: Vec<String>) {
        self.chosen.set(ids);
        self.is_comparing.set(true);
    }

    fn begin(mut self, before: Before) {
        if self.server.is_busy() {
            return;
        }
        let Some((first, model)) = before.wishes.first() else {
            return;
        };
        // Nobody has agreed to stop a model that was started since the question.
        if self.running() != before.former {
            return self.prepare(before.wishes);
        }
        let cancel = QueueCancel::default();
        let testing = Testing {
            in_queue: Some(InQueue {
                number: 0,
                of: before.wishes.len(),
                pause: None,
                cancel: cancel.clone(),
            }),
            ..Testing::new(model, &first.entry)
        };
        let is_over = Arc::clone(&testing.is_over);
        self.ended.set(None);
        self.before.set(None);
        self.queue.set(Some(Queue::new(&before)));
        self.server.begin_test(testing);
        self.show_outside();
        let (control, options) = (self.server.control(), self.options());
        spawn_forever(async move {
            info!("{} tests in one go", before.wishes.len());
            let (sender, news) = unbounded_channel();
            let items = items(&before.wishes, &before.occupants);
            let former = before.former.as_ref();
            let former = former.and_then(|former| former.entry.clone());
            let tests = spawn_blocking(move || {
                let tell = |news| {
                    // Fails only if the window is gone, and then nobody needs to know.
                    let _ = sender.send(news);
                };
                let former = control.test_all(&items, former.as_ref(), &options, &cancel, &tell);
                is_over.store(true, Ordering::Release);
                former
            });
            // Ends together with the tests, because the sender is gone then.
            self.follow(news, |news| self.take(&before.wishes, news))
                .await;
            let former = tests.await.map_err(|error| error.to_string());
            self.finish_queue(former).await;
        });
    }

    fn take(mut self, wishes: &[(Wish, Model)], news: News) {
        match news {
            News::Rests { number, why } => {
                debug!("the next test waits: {why:?}");
                self.pause(number, Some(Pause::Rests(why)));
            }
            News::Tests { number, now } => {
                self.pause(number, None);
                self.note(now);
            }
            News::StartsFormer(_) => self.pause(wishes.len() - 1, Some(Pause::StartsFormer)),
            News::Ended { number, turn } => {
                let key = wishes.get(number).map(|(wish, _)| wish.entry.key.clone());
                let key = key.unwrap_or_default();
                if let Some(failure) = &turn.tested.left {
                    error!("test of {key} has left something: {failure}");
                }
                match &turn.tested.ending {
                    Ending::Done { report, not_stored } => {
                        info!("test of {key} finished after {:.0} s", report.seconds);
                        if let Some(error) = not_stored {
                            error!("the result of the test is not stored: {error}");
                            self.unsaved.write().push(report.as_ref().clone());
                        }
                        self.keep_chosen(&key, &report.subject);
                        spawn_forever(self.read_results());
                    }
                    ending => warn!("test of {key} has no result: {ending:?}"),
                }
                if let Some(queue) = self.queue.write().as_mut()
                    && let Some(own) = queue.turns.get_mut(number)
                {
                    own.ended = Some(*turn);
                }
                self.server.look_now();
                if let Some((wish, model)) = wishes.get(number + 1) {
                    self.next(number + 1, wish, model);
                }
            }
        }
    }

    fn pause(self, number: usize, pause: Option<Pause>) {
        let mut test = self.server.test;
        let is_new = {
            let test = test.peek();
            let queue = test.as_ref().and_then(|test| test.in_queue.as_ref());
            queue.is_some_and(|queue| queue.number == number && queue.pause != pause)
        };
        if is_new
            && let Some(test) = test.write().as_mut()
            && let Some(queue) = test.in_queue.as_mut()
        {
            queue.pause = pause;
            if pause == Some(Pause::StartsFormer) {
                test.since = Instant::now();
            }
        }
    }

    /// A chosen model without a result has one now. It stays chosen, so all of them can be compared.
    fn keep_chosen(self, key: &str, subject: &Subject) {
        let mut chosen = self.chosen;
        let new = new_id(key);
        if chosen.peek().contains(&new) {
            let mut chosen = chosen.write();
            chosen.retain(|id| *id != new);
            chosen.push(id_of(subject));
        }
    }

    fn next(self, number: usize, wish: &Wish, model: &Model) {
        let mut test = self.server.test;
        if let Some(testing) = test.write().as_mut()
            && let Some(queue) = testing.in_queue.as_mut()
        {
            (queue.number, queue.pause) = (number, None);
            testing.model_id.clone_from(&model.id);
            testing.key.clone_from(&wish.entry.key);
            testing.now = None;
            testing.since = Instant::now();
        }
    }

    /// `former` is an error if the tests have ended by a mistake of the app itself.
    async fn finish_queue(mut self, former: Result<Former, String>) {
        self.read_results().await;
        self.server.refresh().await;
        let is_cancelled = self.server.test.peek().as_ref().is_some_and(|test| {
            let queue = test.in_queue.as_ref();
            queue.is_some_and(|queue| queue.cancel.is_cancelled())
        });
        let mut problem = None;
        if let Some(queue) = self.queue.write().as_mut() {
            let outcome = former.unwrap_or_else(|error| {
                error!("the tests have ended by themselves: {error}");
                for turn in queue.turns.iter_mut().filter(|turn| turn.ended.is_none()) {
                    let error = TrialError::System(error.clone());
                    turn.ended = Some(Ending::Failed(error).into());
                }
                Former::LeftAlone
            });
            problem = problem_after(queue, &outcome);
            info!(
                "{} of {} tests have a result, and the model from before: {outcome:?}",
                queue.with_result(),
                queue.turns.len()
            );
            queue.outcome = Some(outcome);
            queue.is_cancelled = is_cancelled;
            queue.is_seen |= is_cancelled;
        }
        // A single one that was cancelled has nothing to tell.
        if is_cancelled
            && self
                .queue
                .peek()
                .as_ref()
                .is_some_and(|q| q.turns.len() == 1)
        {
            self.queue.set(None);
        }
        self.server.end_test(None, problem);
        self.show_outside();
    }

    /// Whoever looks at the Tests screen needs no line that leads there.
    pub(super) fn use_queue_seen(self, visible: ReadSignal<bool>) {
        let mut queue = self.queue;
        use_effect(move || {
            let is_new = |queue: &Queue| queue.is_over() && !queue.is_seen;
            let is_here = visible() && self.is_open(&Place::TestsScreen);
            if is_here && queue.read().as_ref().is_some_and(is_new) {
                if let Some(queue) = queue.write().as_mut() {
                    queue.is_seen = true;
                }
                self.show_outside();
            }
        });
    }

    /// The model of the app that runs now
    fn running(self) -> Option<Running> {
        let list = self.models.list.peek();
        let views = self.server.views(&list.entries());
        let mut all = std::iter::once(&views.main).chain(&views.rest);
        let view = all.find(|view| view.runs() && is_own(view))?;
        let entry = match &view.host {
            Host::LmStudio(Some(instance)) => {
                let entry = match (&view.entry, &*list, &instance.key) {
                    (Some(entry), ..) => Some(entry.clone()),
                    (None, ListState::Open(list), Some(key)) => Some(list.lm_studio_entry(key, 0)),
                    _ => None,
                };
                let context = instance.context;
                let entry = entry.zip(context);
                let entry = entry.map(|(entry, context)| Entry { context, ..entry });
                entry.filter(|entry| Some(entry.model_name()) == instance.identifier)
            }
            _ => view.entry.clone(),
        };
        let name = view
            .name
            .clone()
            .or_else(|| Some(entry.as_ref()?.key.clone()));
        Some(Running {
            name: name.unwrap_or_else(|| self.app.texts().the_model.to_owned()),
            entry,
        })
    }
}

/// Those of others are asked for anyway.
pub(super) fn is_own(view: &View) -> bool {
    match &view.host {
        Host::LlamaServer => true,
        Host::LmStudio(instance) => instance.as_ref().is_some_and(|i| i.is_own()),
        Host::Splash(holder) => holder.is_none(),
        Host::Ollama(_) => false,
    }
}

fn items(wishes: &[(Wish, Model)], agreed: &[Vec<Occupant>]) -> Vec<Item> {
    let item = |(at, (wish, model)): (usize, &(Wish, Model))| Item {
        entry: wish.entry.clone(),
        need: wish.need,
        model: model.clone(),
        agreed: agreed.get(at).cloned().unwrap_or_default(),
    };
    wishes.iter().enumerate().map(item).collect()
}

/// The list of models shows these with everything that the programs have said.
fn problem_after(queue: &Queue, outcome: &Former) -> Option<Problem> {
    if let Former::NotStarted(failure) = outcome {
        error!("the model from before does not start: {failure}");
        return Some(Problem {
            task: Task::Start(queue.former_key()),
            failure: failure.clone(),
        });
    }
    let turns = queue.turns.iter().filter_map(|turn| turn.ended.as_ref());
    let mut left = turns.filter_map(|turn| turn.tested.left.clone());
    left.next().map(|failure| Problem {
        task: Task::AfterTest,
        failure,
    })
}
