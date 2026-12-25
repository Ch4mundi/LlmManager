//! The list of downloads and the commands of the user. One download runs, the others wait.
//!
//! Everything here runs on one thread, except comparing checksums. So there is never a command in
//! the middle of a write, and the list has only one owner.

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::watch;
use tokio::task::{self, JoinHandle};
use tokio::time;

use super::job::{Job, Stop, clean_up, look};
use super::journal::{Entry, Journal, Stage};
use super::place::Root;
use super::transfer::Live;
use super::{Download, Id, Order, Phase, Problem, Setup, State};
use crate::hugging_face::Pieces;
use crate::model::Format;

/// The speed is the average of this time.
const SPEED_TIME: Duration = Duration::from_secs(30);
/// With less, the first number would be a random one.
const LEAST_SPEED_TIME: Duration = Duration::from_secs(3);
/// Without a connection, the Mac may fall asleep after this time. It goes on when it wakes up.
const AWAKE_WITHOUT_CONNECTION: Duration = Duration::from_secs(10 * 60);

pub(super) enum Message {
    Add(Box<Order>, Sender<Result<Id, Problem>>),
    Resume(Id, Sender<Result<(), Problem>>),
    Pause(Id),
    Cancel(Id),
    Settle(Id),
    /// From the job with this number
    Ended(u64, Result<(), Stop>),
    Quit,
}

/// What a download does if it does not run. The one that runs counts as waiting. Is not kept after a
/// restart.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Waiting,
    Paused(Option<Problem>),
    Failed(Problem),
    Done,
}

impl Status {
    /// After a start of the app, nothing is loaded unasked. Only what is loaded and checked gets its
    /// final names.
    fn first(entry: &Entry) -> Self {
        match entry.stage {
            Stage::New | Stage::Begun => Self::Paused(None),
            Stage::Placing => Self::Waiting,
            Stage::Done => Self::Done,
        }
    }

    fn phase(&self) -> Phase {
        match self {
            Self::Waiting => Phase::Waiting,
            Self::Paused(problem) => Phase::Paused(problem.clone()),
            Self::Failed(problem) => Phase::Failed(problem.clone()),
            Self::Done => Phase::Done,
        }
    }
}

fn describe(entry: &Entry, phase: Phase) -> Download {
    let size_bytes = entry.size_bytes();
    let path = match entry.format {
        Format::Gguf => entry.place(&entry.files[0]).path(),
        Format::Mlx => entry.repo.to_string(),
    };
    Download {
        id: entry.id,
        repo: entry.repo.clone(),
        format: entry.format,
        name: entry.name.clone(),
        quantization: entry.quantization.clone(),
        model_id: format!("lmstudio:{path}"),
        size_bytes,
        loaded_bytes: match phase {
            Phase::Done => size_bytes,
            _ => entry.loaded_bytes(),
        },
        phase,
        bytes_per_second: None,
        time_left: None,
        is_settled: entry.is_settled,
    }
}

/// What the window can show before the thread runs
pub(super) fn first_state(journal: &Journal) -> State {
    let entries = journal.entries.iter();
    State {
        downloads: entries
            .map(|entry| describe(entry, Status::first(entry).phase()))
            .collect(),
    }
}

/// The average speed of the last [`SPEED_TIME`]
#[derive(Debug, Default)]
struct Meter {
    /// Time and all bytes until then. The first one is a little older than the time that counts.
    samples: VecDeque<(Instant, u64)>,
}

impl Meter {
    fn add(&mut self, now: Instant, bytes: u64) {
        self.samples.push_back((now, bytes));
        let is_old = |sample: &(Instant, u64)| now.duration_since(sample.0) >= SPEED_TIME;
        while self.samples.get(1).is_some_and(is_old) {
            self.samples.pop_front();
        }
    }

    /// `None` until enough is known
    fn bytes_per_second(&self) -> Option<u64> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        let time = last.0.duration_since(first.0);
        if time < LEAST_SPEED_TIME {
            return None;
        }
        let bytes = last.1.saturating_sub(first.1);
        Some((bytes as f64 / time.as_secs_f64()) as u64)
    }
}

struct Running {
    id: Id,
    /// Tells a job from a former one of the same download.
    number: u64,
    task: JoinHandle<()>,
    live: Rc<Live>,
    meter: Meter,
    offline_since: Option<Instant>,
    awake: Option<Box<dyn Any>>,
}

pub(super) struct Engine {
    setup: Rc<Setup>,
    journal: Rc<RefCell<Journal>>,
    statuses: BTreeMap<Id, Status>,
    /// At least. The number of a download that was cancelled must not mean another one.
    next_id: Id,
    /// The ones that the user has started or continued since the start of the app
    asked: BTreeSet<Id>,
    running: Option<Running>,
    jobs: u64,
    /// For the messages of the jobs
    own: UnboundedSender<Message>,
    inbox: UnboundedReceiver<Message>,
    state: watch::Sender<State>,
}

impl Engine {
    pub fn new(
        setup: Setup,
        journal: Journal,
        own: UnboundedSender<Message>,
        inbox: UnboundedReceiver<Message>,
        state: watch::Sender<State>,
    ) -> Self {
        let entries = journal.entries.iter();
        let statuses = entries.map(|entry| (entry.id, Status::first(entry)));
        Self {
            setup: Rc::new(setup),
            statuses: statuses.collect(),
            journal: Rc::new(RefCell::new(journal)),
            next_id: Id(0),
            asked: BTreeSet::new(),
            running: None,
            jobs: 0,
            own,
            inbox,
            state,
        }
    }

    pub async fn run(mut self) {
        loop {
            self.start_next();
            self.tell();
            let message = if self.running.is_some() {
                let time = self.setup.options.tell_every;
                time::timeout(time, self.inbox.recv()).await
            } else {
                Ok(self.inbox.recv().await)
            };
            match message {
                Ok(Some(Message::Quit) | None) => break,
                Ok(Some(message)) => self.handle(message).await,
                Err(_) => {}
            }
        }
        self.stop().await;
    }

    async fn handle(&mut self, message: Message) {
        match message {
            // Whoever gets the answer already finds the change in the state.
            Message::Add(order, reply) => {
                let result = self.add(&order);
                self.tell();
                let _ = reply.send(result);
            }
            Message::Resume(id, reply) => {
                let result = self.resume(id);
                self.tell();
                let _ = reply.send(result);
            }
            Message::Pause(id) => {
                if self.running.as_ref().is_some_and(|job| job.id == id) {
                    self.stop().await;
                    self.statuses.insert(id, Status::Paused(None));
                } else if self.statuses.get(&id) == Some(&Status::Waiting) {
                    self.statuses.insert(id, Status::Paused(None));
                }
            }
            Message::Cancel(id) => {
                if self.running.as_ref().is_some_and(|job| job.id == id) {
                    self.stop().await;
                    self.statuses.insert(id, Status::Paused(None));
                }
                if let Err(problem) = self.remove(id) {
                    self.statuses.insert(id, Status::Failed(problem));
                }
            }
            Message::Settle(id) => {
                let mut journal = self.journal.borrow_mut();
                let entry = journal.get_mut(id);
                if let Some(entry) = entry.filter(|entry| entry.stage == Stage::Done) {
                    entry.is_settled = true;
                    // If this fails, the next start looks again and finds the entry in the list.
                    let _ = journal.save();
                }
            }
            Message::Ended(number, result) => {
                // Without the condition, the end of a job that was stopped at the same moment
                // would count for the next one.
                if self
                    .running
                    .as_ref()
                    .is_some_and(|job| job.number == number)
                    && let Some(job) = self.running.take()
                {
                    self.keep(&job);
                    self.end(job.id, result);
                }
            }
            Message::Quit => {}
        }
    }

    fn add(&mut self, order: &Order) -> Result<Id, Problem> {
        let mut journal = self.journal.borrow_mut();
        let id = journal.next_id().max(self.next_id);
        let entry = Entry::new(id, order, self.setup.options.block_bytes);
        let entry = entry.map_err(Problem::NotPossible)?;
        let paths = |entry: &Entry| {
            let places = entry.files.iter().map(|file| entry.place(file).path());
            places
                .map(|path| path.to_ascii_lowercase())
                .collect::<Vec<_>>()
        };
        let wanted = paths(&entry);
        let unfinished = |known: &&Entry| known.stage != Stage::Done;
        let mut others = journal.entries.iter().filter(unfinished);
        if let Some(other) = others.find(|known| paths(known).iter().any(|p| wanted.contains(p))) {
            return Err(Problem::AlreadyListed(other.id));
        }
        let root = Root::open(&self.setup.models, true)?;
        let named = look(&root, &entry)?;
        let files = entry.files.iter().zip(named);
        let rest = files.map(|(file, named)| if named { 0 } else { file.size_bytes });
        self.check_disk(&root, &journal, rest.sum())?;

        journal.entries.push(entry);
        if let Err(error) = journal.save() {
            journal.entries.pop();
            return Err(error.into());
        }
        self.next_id = Id(id.0 + 1);
        self.statuses.insert(id, Status::Waiting);
        self.asked.insert(id);
        Ok(id)
    }

    fn resume(&mut self, id: Id) -> Result<(), Problem> {
        let can_go_on = matches!(
            self.statuses.get(&id),
            Some(Status::Paused(_) | Status::Failed(_))
        );
        if !can_go_on {
            return Ok(());
        }
        let journal = self.journal.borrow();
        let Some(entry) = journal.get(id) else {
            return Ok(());
        };
        let root = Root::open(&self.setup.models, entry.stage == Stage::New)?;
        if entry.rest_bytes() > 0 {
            self.check_disk(&root, &journal, entry.rest_bytes())?;
        }
        self.statuses.insert(id, Status::Waiting);
        self.asked.insert(id);
        Ok(())
    }

    /// Whether there is room for `rest` bytes and for everything that runs or waits
    fn check_disk(&self, root: &Root, journal: &Journal, rest: u64) -> Result<(), Problem> {
        let waiting = journal.entries.iter().filter(|entry| {
            let is_running = self.running.as_ref().is_some_and(|job| job.id == entry.id);
            is_running || self.statuses.get(&entry.id) == Some(&Status::Waiting)
        });
        let waiting: u64 = waiting.map(Entry::rest_bytes).sum();
        let needed = rest + waiting + self.setup.options.reserve_bytes;
        let free = (self.setup.mac.free_bytes)(root.path())?;
        if free < needed {
            return Err(Problem::DiskFull { needed, free });
        }
        Ok(())
    }

    /// Deletes what was loaded, but not the files of a finished download.
    fn remove(&mut self, id: Id) -> Result<(), Problem> {
        let mut journal = self.journal.borrow_mut();
        let Some(entry) = journal.get(id) else {
            return Ok(());
        };
        if matches!(entry.stage, Stage::Begun | Stage::Placing) {
            match Root::open(&self.setup.models, false) {
                Ok(root) => clean_up(&root, entry)?,
                // Without the folder, there is nothing to delete.
                Err(Problem::NoFolder(_)) => {}
                Err(problem) => return Err(problem),
            }
        }
        journal.entries.retain(|entry| entry.id != id);
        self.statuses.remove(&id);
        // If this fails, the download is there again after the next start, but without its files.
        let _ = journal.save();
        Ok(())
    }

    fn start_next(&mut self) {
        if self.running.is_some() {
            return;
        }
        let journal = self.journal.borrow();
        let is_waiting = |entry: &&Entry| self.statuses.get(&entry.id) == Some(&Status::Waiting);
        let Some(id) = journal
            .entries
            .iter()
            .find(is_waiting)
            .map(|entry| entry.id)
        else {
            return;
        };
        drop(journal);
        let pieces = match Pieces::new(&self.setup.hugging_face) {
            Ok(pieces) => Rc::new(pieces),
            Err(error) => {
                self.statuses.insert(id, Status::Failed(error.into()));
                return;
            }
        };
        let live = Rc::new(Live::default());
        let job = Job {
            setup: Rc::clone(&self.setup),
            pieces,
            journal: Rc::clone(&self.journal),
            live: Rc::clone(&live),
            id,
            may_load: self.asked.contains(&id),
        };
        self.jobs += 1;
        let (number, own) = (self.jobs, self.own.clone());
        let task = task::spawn_local(async move {
            let result = job.run().await;
            let _ = own.send(Message::Ended(number, result));
        });
        self.running = Some(Running {
            id,
            number,
            task,
            live,
            meter: Meter::default(),
            offline_since: None,
            awake: None,
        });
    }

    /// Afterwards, nothing is written any more.
    async fn stop(&mut self) {
        if let Some(mut job) = self.running.take() {
            job.task.abort();
            let _ = (&mut job.task).await;
            self.keep(&job);
        }
    }

    /// Finished blocks are in the list already. This adds what there is of the others.
    fn keep(&self, job: &Running) {
        // If this fails, only these blocks are loaded again.
        let _ = job.live.keep(&mut self.journal.borrow_mut(), job.id);
    }

    fn end(&mut self, id: Id, result: Result<(), Stop>) {
        let status = match result {
            Ok(()) => Status::Done,
            Err(Stop::NotAsked) => Status::Paused(None),
            Err(Stop::Problem(Problem::DiskFull { .. })) => {
                Status::Paused(Some(self.disk_full(id)))
            }
            Err(Stop::Problem(problem)) => Status::Failed(problem),
        };
        self.statuses.insert(id, status);
    }

    /// With the numbers that count for continuing it
    fn disk_full(&self, id: Id) -> Problem {
        let journal = self.journal.borrow();
        let rest = journal.get(id).map_or(0, Entry::rest_bytes);
        let free = (self.setup.mac.free_bytes)(&self.setup.models);
        Problem::DiskFull {
            needed: rest + self.setup.options.reserve_bytes,
            free: free.unwrap_or(0),
        }
    }

    /// Publishes the state if it has changed, and decides whether the Mac may sleep.
    fn tell(&mut self) {
        let now = Instant::now();
        let mut downloads = Vec::new();
        for entry in &self.journal.borrow().entries {
            let download = match &mut self.running {
                Some(job) if job.id == entry.id => {
                    let download = job.describe(entry, now);
                    let is_offline = matches!(download.phase, Phase::NoConnection(_));
                    let since = job.offline_since.filter(|_| is_offline).unwrap_or(now);
                    job.offline_since = is_offline.then_some(since);
                    if now.duration_since(since) > AWAKE_WITHOUT_CONNECTION {
                        job.awake = None;
                    } else if job.awake.is_none() {
                        job.awake = Some((self.setup.mac.stay_awake)());
                    }
                    download
                }
                _ => {
                    let status = self.statuses.get(&entry.id);
                    let phase = status.map_or(Phase::Paused(None), Status::phase);
                    describe(entry, phase)
                }
            };
            downloads.push(download);
        }
        let state = State { downloads };
        self.state.send_if_modified(|known| {
            let is_new = *known != state;
            if is_new {
                *known = state;
            }
            is_new
        });
    }
}

impl Running {
    fn describe(&mut self, entry: &Entry, now: Instant) -> Download {
        let live = &self.live;
        if live.is_checking.get() {
            let checked_bytes = live.checked.load(Ordering::Relaxed);
            return describe(entry, Phase::Checking { checked_bytes });
        }
        let phase = live
            .no_connection()
            .map_or(Phase::Loading, Phase::NoConnection);
        let mut download = describe(entry, phase);
        download.loaded_bytes += live.unfinished.get();
        if matches!(download.phase, Phase::NoConnection(_)) {
            self.meter = Meter::default();
            download.bytes_per_second = Some(0);
            return download;
        }
        self.meter.add(now, live.received.get());
        download.bytes_per_second = self.meter.bytes_per_second();
        let rest = download.size_bytes.saturating_sub(download.loaded_bytes);
        let speed = download.bytes_per_second.filter(|speed| *speed > 0);
        download.time_left = speed.map(|speed| Duration::from_secs(rest / speed));
        download
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speed after samples with seconds and bytes
    fn speed(samples: &[(u64, u64)]) -> Option<u64> {
        let start = Instant::now();
        let mut meter = Meter::default();
        for (seconds, bytes) in samples {
            meter.add(start + Duration::from_secs(*seconds), *bytes);
        }
        meter.bytes_per_second()
    }

    #[test]
    fn the_speed_is_an_average_of_the_last_30_seconds() {
        assert_eq!(speed(&[]), None);
        assert_eq!(speed(&[(0, 0)]), None);
        assert_eq!(speed(&[(0, 0), (0, 5000)]), None);
        assert_eq!(speed(&[(0, 0), (2, 5000)]), None);
        assert_eq!(speed(&[(0, 0), (4, 4000)]), Some(1000));
        assert_eq!(speed(&[(0, 500), (4, 500)]), Some(0));
        // A long time ago, it was much faster.
        let mut samples = vec![(0, 0), (10, 1_000_000)];
        samples.extend((11..=60).map(|second| (second, 1_000_000 + (second - 10) * 100)));
        assert_eq!(speed(&samples), Some(100));
        // Never negative
        assert_eq!(speed(&[(0, 5000), (4, 1000)]), Some(0));
    }
}
