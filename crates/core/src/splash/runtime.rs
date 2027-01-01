//! What every Splash writes about itself: who holds a port, and how far it is.
//!
//! For each port there are two files. They stay when Splash ends, so they only count as long as
//! Splash holds the lock on the first one and the process in it still exists.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Splash takes the lock first and then writes who it is. In between, the file is empty.
const READ_TRIES: usize = 5;
const READ_PAUSE: Duration = Duration::from_millis(10);

/// A Splash that runs, whoever has started it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub port: u16,
    /// `None` if it does not say who it is
    pub pid: Option<u32>,
    /// The name with which it was started, such as `unsloth/Qwen4-35B-A3B-GGUF:UD-IQ3_XXS`
    pub model: Option<String>,
}

/// How far a Splash is
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(super) struct Record {
    pub pid: u32,
    pub phase: String,
    pub warmup: Option<WarmUp>,
    pub failure: Option<Refusal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(super) struct WarmUp {
    pub steps_done: u64,
    pub steps: u64,
}

/// Why it did not start
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub(super) struct Refusal {
    pub kind: String,
    pub message: String,
    /// These three are only there if the memory is too small.
    pub required_bytes: Option<u64>,
    pub budget_bytes: Option<u64>,
    pub plan_context_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct Owner {
    pid: u32,
    model: Option<String>,
}

/// Every Splash that runs, in the order of the ports
pub(super) fn holders(folder: &Path) -> Vec<Holder> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut holders: Vec<Holder> = files
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            let port = name.strip_prefix("serve-")?.strip_suffix(".lock")?;
            holder(&file.path(), port.parse().ok()?)
        })
        .collect();
    holders.sort_by_key(|holder| holder.port);
    holders
}

fn holder(path: &Path, port: u16) -> Option<Holder> {
    let mut owner = read::<Owner>(path);
    for _ in 1..READ_TRIES {
        if owner.is_some() {
            break;
        }
        thread::sleep(READ_PAUSE);
        owner = read(path);
    }
    // The lock is only asked for if there is a reason: at the same moment, a Splash that starts
    // would believe that its port is taken.
    if owner.as_ref().is_some_and(|owner| !is_alive(owner.pid)) || !is_locked(path) {
        return None;
    }
    Some(Holder {
        port,
        pid: owner.as_ref().map(|owner| owner.pid),
        model: owner.and_then(|owner| owner.model),
    })
}

/// How far the Splash on this port is, or was before it ended
pub(super) fn record(folder: &Path, port: u16) -> Option<Record> {
    read(&folder.join(format!("serve-{port}.json")))
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Asks like Splash itself: shared, without waiting, and lets go at once.
fn is_locked(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    match file.try_lock_shared() {
        Ok(()) => {
            // Closing the file would free it too, but only when no child has a copy of it.
            let _ = file.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        // If in doubt, something runs.
        Err(TryLockError::Error(_)) => true,
    }
}

/// What Splash writes about a model that it has prepared
#[derive(Deserialize)]
struct Prepared {
    files: BTreeMap<String, Linked>,
}

#[derive(Deserialize)]
struct Linked {
    path: PathBuf,
}

/// The files of each prepared model that a Splash holds at the moment. The folder keeps models for long
/// after their last use, but only those in use are locked. `None` if one of them cannot be read.
pub(super) fn used_models(folder: &Path) -> Option<Vec<Vec<PathBuf>>> {
    let models = fs::read_dir(folder).into_iter().flatten().flatten();
    // Held by an installation, not by a server
    let is_new = |name: &OsStr| name.to_string_lossy().starts_with("installing-");
    let models = models.filter(|model| !is_new(&model.file_name()));
    let records = models.map(|model| model.path().join("model.json"));
    let used = records.filter(|record| is_locked_by_any(record));
    used.map(|record| {
        let prepared: Prepared = read(&record)?;
        Some(prepared.files.into_values().map(|file| file.path).collect())
    })
    .collect()
}

/// Every server has a shared lock on the model that it uses, so only the other kind tells it. It is
/// gone again at once, and Splash waits for it when it takes its own.
fn is_locked_by_any(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(_) => true,
    }
}

/// SIGTERM, after which Splash finishes its answers and ends
pub(super) fn ask_to_stop(pid: u32) -> Result<(), Errno> {
    let pid = i32::try_from(pid).ok().and_then(Pid::from_raw);
    match kill_process(pid.ok_or(Errno::SRCH)?, Signal::TERM) {
        // It has just ended by itself.
        Err(Errno::SRCH) => Ok(()),
        result => result,
    }
}

pub(super) fn is_alive(pid: u32) -> bool {
    let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
        return false;
    };
    match test_kill_process(pid) {
        Ok(()) => true,
        // It belongs to somebody else.
        Err(error) => error == Errno::PERM,
    }
}
