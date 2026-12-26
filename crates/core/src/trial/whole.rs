//! A test from one click to the stored result: starts the model if it does not run, tests it, and
//! leaves the Mac as it was.

use crate::control::{Control, Failure, Occupant, Outcome, Phase, Plan};
use crate::mac;
use crate::model::Model;
use crate::results;

use super::server::Server;
use super::{Cancel, Options, Part, Report, Stop, TrialError};

/// What a whole test is doing
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Only if the model did not run
    Starting(Phase),
    Testing(Part),
    /// There is a result, or there will be none. The model that the test has started is stopped.
    Stopping,
}

/// How a whole test has ended
#[derive(Debug, Clone, PartialEq)]
pub struct Tested {
    pub ending: Ending,
    /// The model could not be stopped, or the one that was used last could not be selected again.
    /// Everything else has worked.
    pub left: Option<Failure>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Ending {
    Done {
        report: Box<Report>,
        /// Why the result could not be stored. It is gone when the app ends.
        not_stored: Option<String>,
    },
    Cancelled,
    /// Nothing was changed: all of this needs the user's yes first.
    Asks(Vec<Occupant>),
    /// Somebody else started or stopped something while the model was starting.
    TakenOver,
    /// Only in a queue: somebody else has started a model since the queue began, so this one was not
    /// started at all.
    Occupied,
    NotStarted(Failure),
    Failed(TrialError),
}

impl From<Ending> for Tested {
    fn from(ending: Ending) -> Self {
        Self { ending, left: None }
    }
}

impl From<Stop> for Ending {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Cancelled => Self::Cancelled,
            Stop::Error(error) => Self::Failed(error),
        }
    }
}

impl Control {
    /// Tests the model of the plan and stores the result, but only that of a complete test.
    ///
    /// If the model does not run, it is started like in [`Control::start`], with the same questions,
    /// and stopped afterwards, whatever has happened to the test. The model that was used last is
    /// selected again then, so `llm-start` and `llama-serve` do not notice the test. Another model
    /// that had to make room is not started again. A model that ran before goes on running.
    ///
    /// What somebody else starts or stops in the meantime stays like that.
    pub fn test(
        &self,
        plan: Plan,
        model: &Model,
        agreed: &[Occupant],
        options: &Options,
        cancel: &Cancel,
        progress: &dyn Fn(Progress),
    ) -> Tested {
        // Before the start, so a second copy of the app does not load a model for nothing.
        let _lock = match self.lock_trial() {
            Ok(lock) => lock,
            Err(error) => return Ending::Failed(error).into(),
        };
        let _awake = mac::stay_awake("a model is being tested");
        self.test_locked(plan, model, agreed, options, cancel, progress)
    }

    /// The same for whoever has the lock of all tests already.
    pub(super) fn test_locked(
        &self,
        plan: Plan,
        model: &Model,
        agreed: &[Occupant],
        options: &Options,
        cancel: &Cancel,
        progress: &dyn Fn(Progress),
    ) -> Tested {
        let undo = match Server::find(self, plan.entry) {
            Ok(_) => None,
            // Somebody has just started it, and waits for it.
            Err(TrialError::NotReady) => return Ending::Failed(TrialError::NotReady).into(),
            // The start itself says best what is wrong.
            Err(_) => {
                let progress = |phase| progress(Progress::Starting(phase));
                match self.start_to_undo(plan, agreed, cancel, &progress) {
                    Ok(started) => match started.outcome {
                        Outcome::Ready => started.undo,
                        Outcome::Asks(occupants) => return Ending::Asks(occupants).into(),
                        Outcome::Cancelled => return Ending::Cancelled.into(),
                        Outcome::TakenOver | Outcome::Stopped => return Ending::TakenOver.into(),
                    },
                    Err(failure) => return Ending::NotStarted(failure).into(),
                }
            }
        };
        let testing = |part| progress(Progress::Testing(part));
        let ending = match self.try_locked(plan.entry, model, options, cancel, &testing) {
            Ok(mut report) => {
                // A model that ran before can be older than the last change of the entry.
                let subject = &mut report.subject;
                if undo.is_some() && subject.context != plan.entry.context {
                    subject.asked_context = Some(plan.entry.context);
                }
                // Before the model is stopped, which can take a while or fail.
                let not_stored = results::add(self.paths(), &report).err();
                Ending::Done {
                    report: Box::new(report),
                    not_stored: not_stored.map(|error| error.to_string()),
                }
            }
            Err(stop) => stop.into(),
        };
        let left = undo.and_then(|undo| {
            progress(Progress::Stopping);
            self.take_back(&undo).err()
        });
        Tested { ending, left }
    }
}
