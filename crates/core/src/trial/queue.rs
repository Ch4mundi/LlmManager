//! Several whole tests, one after the other, so that nobody has to sit next to them.
//!
//! Everything that needs the user's yes is asked before the first start, see [`Control::questions`].
//! What only comes up later leaves one model out, and the next one has its turn. Afterwards, the
//! model that ran before runs again.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::control::{Control, Failure, Occupant, Outcome, Phase, Plan, Reason, Status, Undo};
use crate::llama_server;
use crate::lm_studio;
use crate::mac;
use crate::memory::Estimate;
use crate::model::Model;
use crate::registry::Entry;
use crate::system::Room;

use super::conditions::Heat;
use super::server::Server;
use super::{Cancel, Ending, LOOK_EVERY, Options, Progress, Tested, TrialError};

/// One of the models to test
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub entry: Entry,
    /// With the context of the entry
    pub need: Estimate,
    pub model: Model,
    /// What the user has said yes to for this one. Anything else that is in its way leaves it out.
    pub agreed: Vec<Occupant>,
}

impl Item {
    fn plan(&self) -> Plan<'_> {
        Plan {
            entry: &self.entry,
            need: self.need,
            asks_first: false,
        }
    }
}

/// Why the next test does not begin yet
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rest {
    /// The model before it has not given everything back, or other programs need a lot right now.
    Memory,
    Heat,
}

/// How the test of one model has ended
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub tested: Tested,
    /// The Mac did not get cool in time, so the test began on a warm one.
    pub began_warm: bool,
}

impl From<Ending> for Turn {
    fn from(ending: Ending) -> Self {
        Self {
            tested: ending.into(),
            began_warm: false,
        }
    }
}

/// What a queue is doing. The numbers start at 0.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    Rests {
        number: usize,
        why: Rest,
    },
    Tests {
        number: usize,
        now: Progress,
    },
    Ended {
        number: usize,
        turn: Box<Turn>,
    },
    /// All tests are over, and the model from before starts again.
    StartsFormer(Phase),
}

/// What has become of the model that ran before the first test
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Former {
    /// There was none, or it never had to make room.
    AsBefore,
    Started,
    /// Somebody has started or stopped something in the meantime, and knows better what should run.
    LeftAlone,
    /// It had to make room, but nobody knows how it was started.
    Unknown,
    NotStarted(Failure),
}

/// Ends one test of a queue, or all of them.
#[derive(Debug, Clone, Default)]
pub struct QueueCancel(Arc<Mutex<Cancelled>>);

#[derive(Debug, Default)]
struct Cancelled {
    all: bool,
    /// Something else is going to be started, so the model from before does not come back.
    gives_way: bool,
    current: Option<(usize, Cancel)>,
    /// Cancelled before it has begun: the window already shows it while the one before is cleared up.
    early: Option<usize>,
}

impl QueueCancel {
    fn state(&self) -> MutexGuard<'_, Cancelled> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next one begins then. Does nothing if this one has just ended by itself.
    pub fn cancel_one(&self, number: usize) {
        let mut state = self.state();
        match &state.current {
            Some((at, cancel)) if *at == number => cancel.cancel(),
            Some((at, _)) if *at > number => {}
            _ => state.early = Some(number),
        }
    }

    pub fn cancel_all(&self) {
        let mut state = self.state();
        state.all = true;
        if let Some((_, cancel)) = &state.current {
            cancel.cancel();
        }
    }

    /// Ends everything, and leaves the memory free for something else.
    pub fn give_way(&self) {
        self.state().gives_way = true;
        self.cancel_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.state().all
    }

    fn gives_way(&self) -> bool {
        self.state().gives_way
    }

    /// Whether this one is cancelled, but maybe not the others
    pub fn is_one_cancelled(&self, number: usize) -> bool {
        let state = self.state();
        let mut current = state.current.iter();
        state.all
            || state.early == Some(number)
            || current.any(|(at, cancel)| *at == number && cancel.is_cancelled())
    }

    /// `None` if there is no next one any more
    fn begin(&self, number: usize) -> Option<Cancel> {
        let mut state = self.state();
        if state.all {
            return None;
        }
        let cancel = Cancel::default();
        if state.early == Some(number) {
            cancel.cancel();
        }
        state.current = Some((number, cancel.clone()));
        Some(cancel)
    }
}

/// A model that the app or `llm-start` has started. Starts of the app replace it without a question.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Own {
    LlamaServer {
        pid: u32,
    },
    LmStudio {
        identifier: Option<String>,
        context: Option<u64>,
    },
    Splash {
        pid: u32,
    },
}

fn running(status: &Status) -> Vec<Own> {
    let mut running = Vec::new();
    if let Ok(llama) = &status.llama
        && llama.state != llama_server::State::Other
        && let Some(pid) = llama.pid
    {
        running.push(Own::LlamaServer { pid });
    }
    if let lm_studio::State::Running { loaded, .. } = &status.others.lm_studio {
        let own = loaded.iter().filter(|instance| instance.is_own());
        running.extend(own.map(|instance| Own::LmStudio {
            identifier: instance.identifier.clone(),
            context: instance.context,
        }));
    }
    let splash = status.splash.as_ref().ok().and_then(|splash| splash.pid);
    running.extend(splash.map(|pid| Own::Splash { pid }));
    running
}

impl Control {
    /// What the start of each of these would ask now. Changes nothing, and an empty list means that
    /// nothing is in the way.
    pub fn questions(&self, items: &[Item]) -> Vec<Vec<Occupant>> {
        let status = self.status();
        let question = |item: &Item| {
            // A model that runs already needs neither a start nor a yes.
            let is_there = Server::find(self, &item.entry).is_ok();
            let asked = (!is_there).then(|| self.not_agreed(&status, item.plan(), &[]));
            match asked.flatten() {
                Some(Outcome::Asks(occupants)) => occupants,
                _ => Vec::new(),
            }
        };
        items.iter().map(question).collect()
    }

    /// Tests all of them like [`Control::test`], one after the other. Whatever happens to one of them,
    /// the next one has its turn.
    ///
    /// `former` is the model of the app that runs now, if it is known how it is started. If it had to
    /// make room, it is started again at the end, also after a cancellation, but not if somebody else
    /// has started or stopped something in the meantime.
    pub fn test_all(
        &self,
        items: &[Item],
        former: Option<&Entry>,
        options: &Options,
        cancel: &QueueCancel,
        news: &dyn Fn(News),
    ) -> Former {
        let left_out = |number, ending: Ending| {
            let turn = Box::new(ending.into());
            news(News::Ended { number, turn });
        };
        // For all of them, so a second copy of the app does not begin a test in between.
        let _lock = match self.lock_trial() {
            Ok(lock) => lock,
            Err(error) => {
                (0..items.len()).for_each(|at| left_out(at, Ending::Failed(error.clone())));
                return Former::AsBefore;
            }
        };
        let _awake = mac::stay_awake("several models are being tested");
        let mut items = items.to_vec();
        let mut round = Round {
            control: self,
            options,
            news,
            known: running(&self.status()),
            has_tested: false,
            made_room: false,
            touched: false,
        };
        for number in 0..items.len() {
            let Some(cancel) = cancel.begin(number) else {
                left_out(number, Ending::Cancelled);
                continue;
            };
            let turn = round.turn(number, &items[number], &cancel);
            let status = self.status();
            round.after(&status, &turn.tested);
            // A yes to end a model does not count for the same one if somebody loads it again.
            let there = status.occupants(&items[number].entry.runner);
            let is_there = |occupant: &Occupant| there.iter().any(|other| other.is_same(occupant));
            for item in &mut items {
                item.agreed.retain(|occupant| {
                    let can_end = matches!(occupant, Occupant::LmStudio(_) | Occupant::Splash(_));
                    !can_end || is_there(occupant)
                });
            }
            let turn = Box::new(turn);
            news(News::Ended { number, turn });
        }

        round.look();
        if !round.made_room {
            return Former::AsBefore;
        }
        if round.touched || cancel.gives_way() {
            return Former::LeftAlone;
        }
        let Some(former) = former else {
            return Former::Unknown;
        };
        let agreed = items.iter().flat_map(|item| item.agreed.iter().cloned());
        self.start_former(former, &agreed.collect::<Vec<Occupant>>(), news)
    }

    fn start_former(&self, former: &Entry, agreed: &[Occupant], news: &dyn Fn(News)) -> Former {
        let progress = |phase| news(News::StartsFormer(phase));
        loop {
            // Nobody has to agree to its memory again: it was running before.
            let started = self.start_to_undo(former.into(), agreed, &Cancel::default(), &progress);
            return match started {
                // Most likely a second copy of the app. Whatever it starts is there afterwards.
                Err(failure) if failure.reason == Reason::Busy => {
                    thread::sleep(self.lm_studio().timing().poll);
                    if !running(&self.status()).is_empty() {
                        return Former::LeftAlone;
                    }
                    continue;
                }
                Err(failure) => Former::NotStarted(failure),
                Ok(started) => match started.outcome {
                    Outcome::Ready => match started.undo {
                        Some(Undo::LlamaServer(running)) => match self.llama().keep(&running) {
                            Ok(()) => Former::Started,
                            Err(failure) => Former::NotStarted(failure),
                        },
                        _ => Former::Started,
                    },
                    // Something new is in the way, and nobody has agreed to end it.
                    Outcome::Asks(_)
                    | Outcome::TakenOver
                    | Outcome::Stopped
                    | Outcome::Cancelled => Former::LeftAlone,
                },
            };
        }
    }
}

/// The tests of a queue, and what it remembers between them
struct Round<'a> {
    control: &'a Control,
    options: &'a Options,
    news: &'a dyn Fn(News),
    /// What may be running without that anybody has touched something: what ran before the first test,
    /// as long as it does
    known: Vec<Own>,
    /// Some memory was used, and the Mac may be warm.
    has_tested: bool,
    /// A test has ended what ran before.
    made_room: bool,
    /// Somebody else has started or stopped something.
    touched: bool,
}

impl Round<'_> {
    fn turn(&mut self, number: usize, item: &Item, cancel: &Cancel) -> Turn {
        let news = self.news;
        let began_warm =
            self.has_tested && self.rest(item, cancel, &|why| news(News::Rests { number, why }));
        if cancel.is_cancelled() {
            return Ending::Cancelled.into();
        }
        // `Control::start` replaces what the app or `llm-start` has started. Nobody has agreed to that
        // for a model that is new.
        if self.look() && Server::find(self.control, &item.entry).is_err() {
            return Ending::Occupied.into();
        }
        let mut options = self.options.clone();
        if began_warm {
            // It has waited for long enough.
            options.timing.cooling = Duration::ZERO;
        }
        let progress = |now| news(News::Tests { number, now });
        let tested = self.control.test_locked(
            item.plan(),
            &item.model,
            &item.agreed,
            &options,
            cancel,
            &progress,
        );
        Turn { tested, began_warm }
    }

    /// Waits until the model before has given its memory back and the Mac is cool, but not forever. The
    /// test itself makes sure that it stays cool. Says whether it is still warm.
    fn rest(&self, item: &Item, cancel: &Cancel, progress: &dyn Fn(Rest)) -> bool {
        let (memory, timing) = (self.control.memory(), self.options.timing);
        self.control.wait_for_memory();
        // LM Studio and Ollama write down every question, so they are only asked once.
        let leaving = self.control.status().leaving();
        // With a yes for it, there was not enough from the beginning.
        let is_apps = |occupant: &Occupant| matches!(occupant, Occupant::OtherApps(_));
        let is_agreed = item.agreed.iter().any(is_apps);
        let mut shown = None;
        let start = Instant::now();
        loop {
            let heat = self.options.surroundings.look().heat;
            let is_warm = heat.is_some_and(|heat| heat > Heat::Normal);
            let room = memory.sample().room_for(item.need, leaving);
            let why = if !is_agreed && matches!(room, Room::Short(_)) {
                Rest::Memory
            } else if is_warm {
                Rest::Heat
            } else {
                return false;
            };
            if shown.replace(why) != Some(why) {
                progress(why);
            }
            if cancel.is_cancelled() || start.elapsed() >= timing.between {
                return is_warm;
            }
            let looked = Instant::now();
            while looked.elapsed() < timing.conditions && !cancel.is_cancelled() {
                thread::sleep(LOOK_EVERY.min(timing.conditions));
            }
        }
    }

    /// Whether somebody has started a model since the first test began. Also notes it, and whether
    /// somebody has stopped one.
    fn look(&mut self) -> bool {
        let running = running(&self.control.status());
        let is_new = !running.iter().all(|own| self.known.contains(own));
        let is_gone = !self.known.iter().all(|own| running.contains(own));
        self.touched |= is_new || is_gone;
        self.known.retain(|own| running.contains(own));
        is_new
    }

    fn after(&mut self, status: &Status, tested: &Tested) {
        let running = running(status);
        self.has_tested |= !matches!(tested.ending, Ending::Occupied | Ending::Asks(_));
        self.made_room |= !self.known.iter().all(|own| running.contains(own));
        self.known.retain(|own| running.contains(own));
        if tested.left.is_some() {
            // The test itself could not stop it.
            self.known = running;
        }
        self.touched |= matches!(
            tested.ending,
            Ending::TakenOver | Ending::Failed(TrialError::Stopped | TrialError::Replaced)
        );
    }
}
