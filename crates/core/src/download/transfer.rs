//! Loads the missing blocks of one file over several connections.
//!
//! What arrives is written at once, so only some hundred KB are in memory. That is safe because an
//! unfinished block counts as missing: if the app is killed, it is loaded again from its start.
//! While the app runs, a broken connection goes on where it was, so a bad network cannot load the
//! same block forever. A pause notes how far the unfinished blocks are, see [`Live::keep`].
//!
//! No timer here trusts the clock that stands still while the Mac sleeps, see [`super::Mac::passed`].

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::ops::Range;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, Notify};
use tokio::task::JoinSet;
use tokio::time;

use super::journal::Journal;
use super::place::Root;
use super::{Id, LOOK_EVERY, Problem, Setup, Since};
use crate::hugging_face::{HuggingFaceError, Link, Piece, PieceError, Pieces, RepoId};

/// Hugging Face counts requests in windows of 5 minutes, so it never says more than that.
const LONGEST_BUSY: Duration = Duration::from_secs(60 * 60);
/// If other programs fill the disk, the download ends before there is nothing left for macOS.
const LAST_RESERVE_BYTES: u64 = 1_000_000_000;

/// If nothing has arrived for this long after a break, there is no connection at all.
const PATIENCE: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 2000 });

/// What happens right now. All of this is lost when the download is paused.
#[derive(Default)]
pub(super) struct Live {
    /// Since the start, also of blocks that are not finished
    pub received: Cell<u64>,
    /// Part of `received` that is not in the list yet
    pub unfinished: Cell<u64>,
    /// How many bytes from the start of a block are written, for the ones that something has
    /// arrived for
    begun: RefCell<BTreeMap<u64, u64>>,
    /// Number of the file that is loading, and the open `.part` file
    pub part: RefCell<Option<(usize, File)>>,
    last_data: Cell<Option<Instant>>,
    /// The last thing that went wrong since something has arrived
    trouble: RefCell<Option<HuggingFaceError>>,
    /// Until then, Hugging Face does not want any more questions.
    busy: Cell<Option<(Since, Duration)>>,
    /// Something arrives again after a time without any connection.
    recovered: Notify,
    pub is_checking: Cell<bool>,
    pub checked: Arc<AtomicU64>,
}

impl Live {
    /// `None` as long as at least one connection works. A single one that breaks is no news.
    pub fn no_connection(&self) -> Option<HuggingFaceError> {
        let last_data = self.last_data.get();
        let is_silent = last_data.is_none_or(|last| last.elapsed() > PATIENCE);
        self.trouble.borrow().clone().filter(|_| is_silent)
    }

    /// Notes in the list how far the unfinished blocks are, so that they go on from there. Only
    /// after the job has ended, because nothing may be written in the meantime.
    pub fn keep(&self, journal: &mut Journal, id: Id) -> Result<(), Problem> {
        let begun = self.begun.take();
        let Some((index, part)) = self.part.take().filter(|_| !begun.is_empty()) else {
            return Ok(());
        };
        // As in `Transfer::finish`: first the content, then the list
        part.sync_all()?;
        if let Some(entry) = journal.get_mut(id) {
            entry.files[index].note_begun(begun, entry.block_bytes);
            self.unfinished.set(0);
            journal.save()?;
        }
        Ok(())
    }

    fn receive(&self, bytes: u64) {
        self.received.set(self.received.get() + bytes);
        self.unfinished.set(self.unfinished.get() + bytes);
        // One connection that breaks again and again must not try faster because of the others.
        let last_data = self.last_data.replace(Some(Instant::now()));
        let was_silent = last_data.is_none_or(|last| last.elapsed() > PATIENCE);
        if self.trouble.take().is_some() && was_silent {
            self.recovered.notify_waiters();
        }
    }
}

/// Why a connection has ended
enum Break {
    /// Another try can help.
    Trouble(HuggingFaceError),
    Final(Problem),
}

impl<E: Into<Problem>> From<E> for Break {
    fn from(problem: E) -> Self {
        Self::Final(problem.into())
    }
}

pub(super) struct Transfer {
    pub setup: Rc<Setup>,
    pub pieces: Rc<Pieces>,
    pub journal: Rc<RefCell<Journal>>,
    pub live: Rc<Live>,
    pub root: Root,
    pub id: Id,
    /// Number of the file in the download
    pub index: usize,
    pub repo: RepoId,
    pub sha: String,
    pub path: String,
    pub size_bytes: u64,
    pub block_bytes: u64,
    /// Open file with the name `.part`
    pub part: File,
    /// Blocks that nobody has begun, in their order
    pub missing: RefCell<VecDeque<u64>>,
    /// How many bytes from their start are on the disk already
    pub begun: BTreeMap<u64, u64>,
    /// Leads directly to the content, with the time from which on it is valid. Whoever asks for a
    /// new one keeps it locked, so the others wait for the answer.
    pub link: Mutex<Option<(Link, Since)>>,
}

impl Transfer {
    /// Ends when all blocks are safe on the disk. If it is dropped before, nothing is written any
    /// more.
    pub async fn load(self: Rc<Self>) -> Result<(), Problem> {
        let count = self.setup.options.connections;
        let count = count.clamp(1, self.missing.borrow().len().max(1));
        let mut lines = JoinSet::new();
        for _ in 0..count {
            lines.spawn_local(Rc::clone(&self).line());
        }
        while let Some(result) = lines.join_next().await {
            result.map_err(|error| Problem::System(error.to_string()))??;
        }
        Ok(())
    }

    /// One connection. Only begins a new block when the one before is safe on the disk.
    async fn line(self: Rc<Self>) -> Result<(), Problem> {
        loop {
            let next = self.missing.borrow_mut().pop_front();
            let Some(block) = next else {
                return Ok(());
            };
            let block_start = block * self.block_bytes;
            let end = (block_start + self.block_bytes).min(self.size_bytes);
            let start = block_start + self.begun.get(&block).copied().unwrap_or(0);
            let mut position = start;
            let mut failures = 0;
            while position < end {
                match self.piece(&mut position, end, &mut failures).await {
                    Ok(()) => {}
                    Err(Break::Final(problem)) => return Err(problem),
                    Err(Break::Trouble(trouble)) => {
                        *self.live.trouble.borrow_mut() = Some(trouble);
                        self.wait(failures).await;
                        failures += 1;
                    }
                }
            }
            self.finish(block, end - start)?;
        }
    }

    /// Goes on at `position` until the block is complete or the connection breaks.
    async fn piece(&self, position: &mut u64, end: u64, failures: &mut u32) -> Result<(), Break> {
        let mut piece = self.ask(*position..end).await?;
        loop {
            let next = self.in_time(piece.next()).await;
            let Some(bytes) = next.map_err(|error| self.sort(error))? else {
                return Ok(());
            };
            let bytes = bytes.as_ref();
            (self.setup.mac.write)(&self.part, bytes, *position)?;
            let block = *position / self.block_bytes;
            *position += bytes.len() as u64;
            let written = *position - block * self.block_bytes;
            self.live.begun.borrow_mut().insert(block, written);
            *failures = 0;
            self.live.receive(bytes.len() as u64);
        }
    }

    /// A link that is refused can be too old. Whatever is wrong with it, only a new one tells
    /// whether it is the end.
    async fn ask(&self, range: Range<u64>) -> Result<Piece, Break> {
        let mut refused = None;
        loop {
            let mut known = self.link.lock().await;
            let is_useless = |(link, since): &(Link, Since)| {
                refused.as_ref() == Some(link) || self.is_too_old(since)
            };
            if known.as_ref().is_some_and(is_useless) {
                *known = None;
            }
            let Some((link, _)) = known.clone() else {
                let (piece, since) = self.ask_at_start(range).await?;
                *known = Some((piece.link(), since));
                return Ok(piece);
            };
            // The others may use it at the same time.
            drop(known);
            let answer = self.pieces.get(&link, range.clone(), self.size_bytes);
            match self.in_time(answer).await.map_err(|error| self.sort(error)) {
                Err(Break::Final(_)) => refused = Some(link),
                answer => return answer,
            }
        }
    }

    /// Asks Hugging Face itself, which leads to a new link.
    async fn ask_at_start(&self, range: Range<u64>) -> Result<(Piece, Since), Break> {
        if let Some(wait) = self.busy() {
            let wait = Some(wait);
            return Err(Break::Trouble(HuggingFaceError::TooManyRequests { wait }));
        }
        let since = self.setup.mac.start_clock();
        let start = self.pieces.start(&self.repo, &self.sha, &self.path)?;
        let answer = self.pieces.get(&start, range, self.size_bytes);
        let piece = self.in_time(answer).await;
        Ok((piece.map_err(|error| self.sort(error))?, since))
    }

    fn is_too_old(&self, since: &Since) -> bool {
        let mac = &self.setup.mac;
        mac.was_put_back(since) || mac.passed(since) > self.setup.options.link_age
    }

    /// Whether another try can help
    fn sort(&self, error: PieceError) -> Break {
        use HuggingFaceError::{Offline, Server, TooManyRequests};
        match error {
            PieceError::OtherSize => Break::Final(Problem::OtherSize(self.path.clone())),
            PieceError::HuggingFace(error) => {
                if let TooManyRequests { wait: Some(wait) } = error {
                    let since = self.setup.mac.start_clock();
                    self.live.busy.set(Some((since, wait.min(LONGEST_BUSY))));
                }
                match error {
                    Offline | Server(_) | TooManyRequests { .. } => Break::Trouble(error),
                    error => Break::Final(Problem::HuggingFace(error)),
                }
            }
        }
    }

    /// How long Hugging Face still wants to be left alone
    fn busy(&self) -> Option<Duration> {
        let (since, wait) = self.live.busy.get()?;
        let rest = wait.checked_sub(self.setup.mac.passed(&since))?;
        (!rest.is_zero()).then_some(rest)
    }

    /// Ends a question that nobody answers. After the Mac has slept, no connection works any more,
    /// and this notices it at once.
    async fn in_time<T>(
        &self,
        answer: impl Future<Output = Result<T, PieceError>>,
    ) -> Result<T, PieceError> {
        let silence = self.setup.options.silence;
        let since = self.setup.mac.start_clock();
        let mut answer = pin!(answer);
        loop {
            match time::timeout(LOOK_EVERY.min(silence), answer.as_mut()).await {
                Ok(answer) => return answer,
                Err(_) if self.setup.mac.passed(&since) >= silence => {
                    return Err(HuggingFaceError::Offline.into());
                }
                Err(_) => {}
            }
        }
    }

    /// Before the next try. Ends early if another connection works again.
    async fn wait(&self, failures: u32) {
        let options = &self.setup.options;
        let wait = options.first_wait.saturating_mul(1 << failures.min(16));
        let wait = wait.min(options.longest_wait);
        let since = self.setup.mac.start_clock();
        loop {
            let rest = wait.saturating_sub(self.setup.mac.passed(&since));
            let rest = rest.max(self.busy().unwrap_or_default());
            if rest.is_zero() {
                return;
            }
            let recovered = self.live.recovered.notified();
            let is_recovered = time::timeout(rest.min(LOOK_EVERY), recovered).await.is_ok();
            if is_recovered && self.busy().is_none() {
                return;
            }
        }
    }

    /// First the content has to be on the disk, then the list may say so. `bytes` is what was loaded
    /// of the block since the last pause.
    fn finish(&self, block: u64, bytes: u64) -> Result<(), Problem> {
        self.part.sync_all()?;
        let mut journal = self.journal.borrow_mut();
        let Some(entry) = journal.get_mut(self.id) else {
            return Err(Problem::System("the download is gone".to_owned()));
        };
        entry.files[self.index].blocks.insert(block);
        entry.files[self.index].begun.remove(&block);
        self.live.begun.borrow_mut().remove(&block);
        let rest = entry.rest_bytes();
        self.live.unfinished.set(self.live.unfinished.get() - bytes);
        journal.save()?;

        let free = (self.setup.mac.free_bytes)(self.root.path())?;
        if rest > 0 && free < rest + LAST_RESERVE_BYTES {
            return Err(Problem::DiskFull { needed: rest, free });
        }
        Ok(())
    }
}
