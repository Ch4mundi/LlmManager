//! Tests the model that is running: its speed, a long text, ten questions with tools, and three
//! small jobs.
//!
//! Everything is measured in the same way for llama-server, LM Studio and Splash: with the clock of the
//! app, on the stream of the answer. What the servers say about their own speed is only kept for
//! comparison, because LM Studio says nothing there that could be compared.
//!
//! [`Control::test`] is the whole test: it starts the model if necessary, stops it again, and stores
//! the result. [`Control::try_model`] starts and stops nothing. If the model is stopped or replaced
//! while it is tested, there is an error and no result, because half of a result would look like a bad
//! one.
//!
//! Both wait for all answers, which takes some minutes, so call them in `spawn_blocking`.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::control::{self, Cancel, Control, Lock};
use crate::hugging_face::Date;
use crate::mac;
use crate::model::{Format, Model};
use crate::registry::{Entry, Runner};

mod chat;
mod conditions;
mod jobs;
mod load;
mod queue;
mod server;
mod speed;
#[cfg(test)]
mod tests;
mod tools;
mod whole;

pub use conditions::{Around, Conditions, Doubt, Heat, Moment, Power, PowerHint, Surroundings};
pub use jobs::{Job, JobProblem, JobResult};
pub use load::{Busiest, Load, Process, Work};
pub use queue::{Former, Item, News, QueueCancel, Rest, Turn};
pub use speed::LongText;
pub use tools::{Case, CaseOutcome, CaseResult};
pub use whole::{Ending, Progress, Tested};

use chat::{Chat, Reply, Wish};
use server::{Look, Server};

/// The version of all questions and of the rules for right answers. Results with different versions
/// cannot be compared.
pub const QUESTIONS: u32 = 1;

/// How soon a cancellation is noticed while a program is asked for something
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// A question that waits for longer than this before llama-server works on it had to wait for the
/// question of another program.
const QUEUED: Duration = Duration::from_secs(2);

/// Why there is no result. Has no text for the user, because that depends on the language.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TrialError {
    #[error("the model is not running")]
    NotRunning,
    #[error("the model is not ready yet")]
    NotReady,
    #[error("another test is running")]
    Busy,
    /// The test would only have measured how long it has to wait.
    #[error("another program uses the model all the time")]
    InUse,

    #[error("the model was stopped during the test")]
    Stopped,
    #[error("another model was started during the test, or the same one again")]
    Replaced,
    #[error("the model crashed during the test")]
    Crashed,

    #[error("the model does not answer any more")]
    Silent,
    #[error("the connection to the model was lost in the middle of an answer")]
    Broken,
    #[error("the server refuses a question ({code}): {message}")]
    Refused { code: u16, message: String },
    #[error("the answer ended with an error: {0}")]
    Failed(String),
    /// Even the short text does not fit.
    #[error("the context of the model is too small for the test")]
    ContextTooSmall,
    /// Splash only finds out with the question whether its memory is enough.
    #[error("the memory is not enough for a question: {0}")]
    OutOfMemory(String),
    #[error("the server gives an unknown answer: {0}")]
    Unclear(String),
    #[error("{0}")]
    System(String),
}

impl From<io::Error> for TrialError {
    fn from(error: io::Error) -> Self {
        Self::System(error.to_string())
    }
}

/// Why a part of the test has ended before its end
#[derive(Debug, Clone, PartialEq)]
enum Stop {
    Cancelled,
    Error(TrialError),
}

impl From<TrialError> for Stop {
    fn from(error: TrialError) -> Self {
        Self::Error(error)
    }
}

/// What the test is doing. Nothing here is an estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// A short answer that does not count, because the first one after a start is slower
    WarmUp,
    /// About 3,000 tokens
    ShortText,
    /// About 19,000 tokens
    LongText,
    /// The second one to the long text
    NextQuestion,
    Tool {
        case: Case,
        /// Starts at 1
        number: usize,
        of: usize,
    },
    Job {
        job: Job,
        /// Starts at 1, and so does `step`
        number: usize,
        of: usize,
        /// The answer that the model is working on. Nobody knows how many it needs.
        step: u64,
    },
    /// Another program uses the model. The part from before goes on as soon as it is done.
    WaitingForOthers,
    /// A warm Mac is slower, so the next question about the speed waits.
    CoolingDown,
}

impl Part {
    /// Somebody measures how long it takes.
    fn is_about_speed(self) -> bool {
        matches!(self, Self::ShortText | Self::LongText | Self::NextQuestion)
    }
}

/// How fast the model has answered one question. Everything is measured by the app, except for the
/// numbers of tokens and the last two fields.
///
/// `None` always means that nobody knows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Speed {
    /// From sending the question to the first token of any kind: thinking, text or a call of a tool
    pub first_token_seconds: Option<f64>,
    /// Of the whole question, with everything that came from the cache
    pub prompt_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    /// Without what came from the cache
    pub prompt_per_second: Option<f64>,
    /// With the thinking
    pub answer_tokens: u64,
    /// `false`: the server has not said how many tokens there were, so the pieces were counted. That
    /// is usually the same.
    pub is_counted_by_server: bool,
    /// In how many pieces the answer has arrived. If there are far fewer than tokens, the speed is
    /// less exact.
    pub pieces: u64,
    /// All tokens after the first one, by the time between the first and the last one. `None` if the
    /// answer was too short
    pub answer_per_second: Option<f64>,
    /// Although it was asked not to, if it can do that
    pub has_thought: bool,
    /// Only for comparison. LM Studio does not say it
    pub server_prompt_per_second: Option<f64>,
    pub server_answer_per_second: Option<f64>,
}

/// The program that has run the model
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Program {
    LlamaServer,
    LmStudio,
    Splash,
}

/// What was tested, as it was at that time. The entry can be changed or removed later, and so can the
/// file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    pub key: String,
    /// As in the list of models
    pub name: String,
    pub program: Program,
    /// Version of llama.cpp or of Splash, or the engine of LM Studio with its version, if they say it
    pub engine: Option<String>,
    pub format: Format,
    /// The folder for MLX. Together with the size and the quantization, this says which model it is.
    pub file: PathBuf,
    /// Of the model itself, without a projector or a draft model
    pub size_bytes: u64,
    pub quantization: Option<String>,
    /// With which it was running, as far as the server says it
    pub context: u64,
    /// What the entry asks for, if the server has given the model something else, for example because
    /// it shares the context between conversations. Else the entry would look as if it was never
    /// tested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_context: Option<u64>,
    #[serde(default)]
    pub flags: Vec<String>,
}

impl Program {
    /// The one that runs such an entry
    pub fn of(runner: &Runner) -> Self {
        match runner {
            Runner::LlamaCpp { .. } => Self::LlamaServer,
            Runner::LmStudio { .. } => Self::LmStudio,
            Runner::Splash { .. } => Self::Splash,
        }
    }
}

impl Subject {
    fn new(entry: &Entry, model: &Model) -> Self {
        let file = match &entry.runner {
            Runner::LlamaCpp { file } | Runner::Splash { file } => file.clone(),
            Runner::LmStudio { .. } => model.location().map(PathBuf::from).unwrap_or_default(),
        };
        Self {
            key: entry.key.clone(),
            name: model.name.clone(),
            program: Program::of(&entry.runner),
            engine: None,
            format: model.format,
            file,
            size_bytes: model.file_bytes(),
            quantization: model.quantization.clone(),
            context: entry.context,
            asked_context: None,
            flags: entry.extra_flags.clone(),
        }
    }

    /// Whether this is the same model, whatever its key is by now, and with whichever context it was
    /// running.
    pub fn is(&self, model: &Model) -> bool {
        model.location() == Some(&self.file)
            && model.file_bytes() == self.size_bytes
            && model.quantization == self.quantization
    }
}

/// The result of a whole test. It can be stored as one line of JSON.
///
/// A field that is added later has to be an `Option` or to have a default, so that the results from
/// before stay readable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// See [`QUESTIONS`]
    pub questions: u32,
    /// Seconds since 1970
    pub started_at: u64,
    /// How long the whole test has taken
    pub seconds: f64,
    pub subject: Subject,
    pub short_text: Speed,
    pub long_text: LongText,
    pub cases: Vec<CaseResult>,
    /// Empty if the context of the model is too small for them
    #[serde(default)]
    pub jobs: Vec<JobResult>,
    #[serde(default)]
    pub conditions: Conditions,
}

impl Report {
    /// The day of the test, as the clock of this Mac shows it
    pub fn date(&self) -> Option<Date> {
        mac::local_date(self.started_at)
    }

    /// Hour and minute, as the clock of this Mac shows them
    pub fn time_of_day(&self) -> Option<(u8, u8)> {
        mac::local_time(self.started_at)
    }

    /// How many of the questions with tools are right
    pub fn passed(&self) -> usize {
        let passed = |result: &&CaseResult| result.outcome == CaseOutcome::Passed;
        self.cases.iter().filter(passed).count()
    }

    /// How many of the jobs are done
    pub fn jobs_done(&self) -> usize {
        let done = |result: &&JobResult| result.outcome == CaseOutcome::Passed;
        self.jobs.iter().filter(done).count()
    }

    /// Whether the model has thought in the questions about the speed, because it cannot stop it
    pub fn thinks_always(&self) -> bool {
        self.short_text.has_thought
            || matches!(&self.long_text, LongText::Read { first, next, .. }
                if first.has_thought || next.has_thought)
    }

    /// What makes it hard to compare with others
    pub fn doubts(&self) -> Vec<Doubt> {
        self.conditions.doubts()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// From a question to its first token. A slow model needs some minutes for a long text.
    pub first_token: Duration,
    /// Between two tokens. LM Studio may send a call of a tool only when it is complete.
    pub next_token: Duration,
    /// Between two looks at a server
    pub poll: Duration,
    /// After a lost connection, until the model counts as still running
    pub sure: Duration,
    /// After a lost connection, until the state of the server has to be clear
    pub settle: Duration,
    /// How long the test waits for other programs that use the model
    pub others: Duration,
    /// Between two looks at the memory and the heat
    pub conditions: Duration,
    /// How long the Mac has to be cool without a break before a question about the speed. macOS says
    /// so a little too early.
    pub cool: Duration,
    /// How long the test waits for that before it goes on anyway
    pub cooling: Duration,
    /// How long the next test waits after the one before, for free memory and a cool Mac
    pub between: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            first_token: Duration::from_secs(15 * 60),
            next_token: Duration::from_secs(5 * 60),
            poll: Duration::from_millis(250),
            sure: Duration::from_secs(1),
            settle: Duration::from_secs(10),
            others: Duration::from_secs(5 * 60),
            conditions: Duration::from_secs(2),
            cool: Duration::from_secs(30),
            cooling: Duration::from_secs(3 * 60),
            between: Duration::from_secs(5 * 60),
        }
    }
}

/// What a test needs besides the model
#[derive(Debug, Clone)]
pub struct Options {
    pub surroundings: Surroundings,
    pub timing: Timing,
}

/// A test that is running
struct Run<'a> {
    control: &'a Control,
    server: Server,
    chat: Chat,
    context: u64,
    cancel: &'a Cancel,
    progress: &'a dyn Fn(Part),
    part: Cell<Part>,
    /// Whether another program has used the model. `None` as long as the server does not say it
    had_other_request: Cell<Option<bool>>,
    surroundings: &'a Surroundings,
    /// Whether the Mac was still warm before a question about the speed. `None` if it does not say
    /// how hot it is
    started_warm: Cell<Option<bool>>,
    /// The most that other programs did during a question about the speed
    others: RefCell<Option<Load>>,
}

impl Control {
    /// Tests the model of the entry, which has to be running already. `model` is what the scanner has
    /// found for it. Returns `None` if the user has cancelled it, at most a second later.
    ///
    /// Does not hold the lock of [`Control::start`], so the user can stop the model at any time. That
    /// ends the test with [`TrialError::Stopped`].
    pub fn try_model(
        &self,
        entry: &Entry,
        model: &Model,
        options: &Options,
        cancel: &Cancel,
        progress: &dyn Fn(Part),
    ) -> Result<Option<Report>, TrialError> {
        let _lock = self.lock_trial()?;
        let _awake = mac::stay_awake("a model is being tested");
        match self.try_locked(entry, model, options, cancel, progress) {
            Ok(report) => Ok(Some(report)),
            Err(Stop::Cancelled) => Ok(None),
            Err(Stop::Error(error)) => Err(error),
        }
    }

    /// Held for a whole queue of tests, so nothing else works with the models until its end.
    pub(crate) fn lock_trial(&self) -> Result<Lock, TrialError> {
        let path = self.paths().trial_lock();
        let lock = control::lock_file(&path);
        let lock =
            lock.map_err(|error| TrialError::System(format!("{}: {error}", path.display())))?;
        lock.ok_or(TrialError::Busy)
    }

    fn try_locked(
        &self,
        entry: &Entry,
        model: &Model,
        options: &Options,
        cancel: &Cancel,
        progress: &dyn Fn(Part),
    ) -> Result<Report, Stop> {
        let started_at = SystemTime::now().duration_since(UNIX_EPOCH);
        let start = Instant::now();
        let server = {
            let (control, entry) = (self.clone(), entry.clone());
            unless_cancelled(cancel, move || Server::find(&control, &entry))??
        };
        let port = server.port(self);
        let about = {
            let server = server.clone();
            unless_cancelled(cancel, move || server.about(port))?
        };
        let mut subject = Subject::new(entry, model);
        // The entry can have been changed since the start of the model.
        subject.context = about.context.unwrap_or(subject.context);
        let model_name = server.model_name(self, entry);
        let mut run = Run {
            control: self,
            server,
            chat: Chat {
                port,
                model: model_name,
                switch: about.switch,
                timing: options.timing,
            },
            context: subject.context,
            cancel,
            progress,
            part: Cell::new(Part::WarmUp),
            had_other_request: Cell::new(None),
            surroundings: &options.surroundings,
            started_warm: Cell::new(None),
            others: RefCell::default(),
        };

        let memory = self.memory();
        let every = options.timing.conditions;
        let server = run.server.clone();
        let work = || run.all(about.engine);
        let (result, mut conditions) = conditions::watch(
            memory,
            &options.surroundings,
            every,
            || server.memory(),
            work,
        );
        let (engine, short_text, long_text, cases, jobs) = result?;
        conditions.had_other_request = run.had_other_request.get();
        conditions.started_warm = run.started_warm.get();
        conditions.others = run.others.take();
        subject.engine = engine;
        Ok(Report {
            questions: QUESTIONS,
            started_at: started_at.map_or(0, |time| time.as_secs()),
            seconds: chat::rounded(start.elapsed().as_secs_f64()),
            subject,
            short_text,
            long_text,
            cases,
            jobs,
            conditions,
        })
    }
}

type Parts = (
    Option<String>,
    Speed,
    LongText,
    Vec<CaseResult>,
    Vec<JobResult>,
);

impl Run<'_> {
    fn all(&mut self, engine: Option<String>) -> Result<Parts, Stop> {
        let first = self.warm_up()?;
        let engine = self.engine(engine, &first)?;
        let short_text = self.short_text()?;
        let long_text = self.long_text()?;
        let cases = self.all_cases()?;
        let jobs = self.all_jobs()?;
        // The last answer can come from a model that was started just before it.
        self.check()?;
        Ok((engine, short_text, long_text, cases, jobs))
    }

    fn begin(&self, part: Part) {
        self.part.set(part);
        (self.progress)(part);
    }

    /// The version, from wherever the server names it
    fn engine(&self, known: Option<String>, reply: &Reply) -> Result<Option<String>, Stop> {
        let found = match &self.server {
            Server::LlamaServer { .. } => {
                let build = reply.fingerprint.as_deref();
                return Ok(known.or_else(|| build.map(server::llama_engine)));
            }
            // Only its files say it.
            Server::Splash { .. } => return Ok(known),
            server @ Server::LmStudio { .. } => {
                let limit = self.chat.timing.next_token.min(Duration::from_secs(30));
                server.lm_studio_engine(self.chat.port, limit, self.cancel)
            }
        };
        if self.cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        Ok(found.or(known))
    }

    /// Every question goes through here. The same model has to be there before each of them, and
    /// nobody else may be using it.
    fn ask(&self, messages: &[Value], wish: Wish) -> Result<Reply, Stop> {
        self.check()?;
        self.wait_for_others()?;
        if self.part.get().is_about_speed() {
            self.wake()?;
        }
        let before = self.questions()?;
        let ask = || self.chat.ask(messages, wish, self.cancel);
        let reply = if self.part.get().is_about_speed() {
            self.with_a_look_at_others(ask)?
        } else {
            ask()
        };
        match reply {
            Ok(reply) => {
                // Somebody was faster between the look and the question.
                if reply.waited().is_some_and(|waited| waited > QUEUED) {
                    self.had_other_request.set(Some(true));
                }
                // Or somebody has asked something in the meantime.
                let others = |(before, after): (u64, u64)| after > before + 1;
                if before.zip(self.questions()?).is_some_and(others) {
                    self.had_other_request.set(Some(true));
                }
                Ok(reply)
            }
            Err(stop) => Err(self.why(stop)),
        }
    }

    fn questions(&self) -> Result<Option<u64>, Stop> {
        let (server, port) = (self.server.clone(), self.chat.port);
        unless_cancelled(self.cancel, move || server.questions(port))
    }

    fn why(&self, stop: Stop) -> Stop {
        match stop {
            Stop::Cancelled => Stop::Cancelled,
            Stop::Error(error) => self.explain(error),
        }
    }

    fn with_a_look_at_others<T>(&self, ask: impl FnOnce() -> T) -> Result<T, Stop> {
        let server = self.server.clone();
        let mut ours = unless_cancelled(self.cancel, move || server.processes())?;
        ours.insert(std::process::id());
        let every = self.chat.timing.conditions;
        let (reply, load) = load::during(self.surroundings, &ours, every, ask);
        let most = self.others.take().into_iter().chain(load);
        self.others.replace(most.max_by_key(|load| load.percent));
        Ok(reply)
    }

    fn look(&self) -> Result<Look, Stop> {
        let (server, control) = (self.server.clone(), self.control.clone());
        unless_cancelled(self.cancel, move || server.look(&control))
    }

    fn check(&self) -> Result<(), Stop> {
        match self.look()? {
            Look::Gone(error) => Err(error.into()),
            // If something is wrong, the question will show it.
            Look::There | Look::Unclear => Ok(()),
        }
    }

    /// Something went wrong. If the model was stopped, that is the reason, whatever the error says. A
    /// server that ends closes its connections first, so one look is not enough.
    fn explain(&self, error: TrialError) -> Stop {
        let timing = self.chat.timing;
        let start = Instant::now();
        let mut there_since = None;
        loop {
            match self.look() {
                Err(stop) => return stop,
                Ok(Look::Gone(reason)) => return reason.into(),
                Ok(Look::There) => {
                    let since = *there_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= timing.sure {
                        return error.into();
                    }
                }
                Ok(Look::Unclear) => there_since = None,
            }
            if start.elapsed() >= timing.settle {
                return error.into();
            }
            if let Err(stop) = self.pause() {
                return stop;
            }
        }
    }

    fn pause(&self) -> Result<(), Stop> {
        if self.cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        thread::sleep(self.chat.timing.poll);
        Ok(())
    }

    /// A Mac without a fan reads up to 17 % slower right after a long text (MacBook Air M5). So every
    /// question about the speed begins with a cool one, else the order of the tests would decide.
    fn cool_down(&self) -> Result<(), Stop> {
        let timing = self.chat.timing;
        let start = Instant::now();
        let mut cool_since = None;
        loop {
            let Some(heat) = self.surroundings.look().heat else {
                return Ok(());
            };
            let is_cool = heat == Heat::Normal;
            cool_since = is_cool.then(|| cool_since.unwrap_or_else(Instant::now));
            let is_ready = cool_since.is_some_and(|since| since.elapsed() >= timing.cool);
            if is_ready || start.elapsed() >= timing.cooling {
                let before = self.started_warm.get().unwrap_or(false);
                self.started_warm.set(Some(before || !is_cool));
                return Ok(());
            }
            if self.part.get() != Part::CoolingDown {
                self.begin(Part::CoolingDown);
            }
            let looked = Instant::now();
            while looked.elapsed() < timing.conditions {
                self.pause()?;
            }
        }
    }

    /// llama-server works on one question after the other. Without this, the time until another
    /// program has its answer would count for the model.
    fn wait_for_others(&self) -> Result<(), Stop> {
        let start = Instant::now();
        let mut looks = 0;
        loop {
            let (server, port) = (self.server.clone(), self.chat.port);
            let is_busy = unless_cancelled(self.cancel, move || server.is_busy(port))?;
            if let Some(is_busy) = is_busy {
                // The end of the question before can still be there at the first look.
                let is_other = is_busy && looks > 0;
                let before = self.had_other_request.get().unwrap_or(false);
                self.had_other_request.set(Some(before || is_other));
            }
            if is_busy != Some(true) {
                if looks > 1 {
                    // A long time may have passed.
                    self.check()?;
                    (self.progress)(self.part.get());
                }
                return Ok(());
            }
            if start.elapsed() >= self.chat.timing.others {
                return Err(TrialError::InUse.into());
            }
            if looks == 1 {
                (self.progress)(Part::WaitingForOthers);
            }
            looks += 1;
            self.pause()?;
        }
    }
}

/// Does something that waits for a program or a server, but not for longer than the user wants to
/// wait. What is left of it then ends by itself some seconds later.
fn unless_cancelled<T: Send + 'static>(
    cancel: &Cancel,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Stop> {
    let (sender, result) = channel();
    thread::spawn(move || sender.send(work()));
    loop {
        if cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        match result.recv_timeout(LOOK_EVERY) {
            Ok(result) => return Ok(result),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let message = "a question to the server has ended without a result";
                return Err(TrialError::System(message.to_owned()).into());
            }
        }
    }
}
