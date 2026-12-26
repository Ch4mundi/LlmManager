//! How busy other programs keep the processor while the model answers a question about its speed.
//!
//! # What can be seen
//!
//! - **All cores together**: everything counts, also what belongs to macOS or to another user.
//! - **Single programs**: only those of the user who has started the app. So the sum is exact, but the
//!   busiest program can only be one of them. The window server or a backup are never named.
//! - **The GPU**: not at all. There is no documented way to ask for it, and it would only say that the
//!   model uses it.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::conditions::Surroundings;
use crate::mac;

/// In less time, a single step of a counter would look like much work.
const SHORTEST: Duration = Duration::from_millis(500);

/// What other programs have used of the processor, in percent of one core like in Activity Monitor.
/// So a Mac with ten cores can have up to 1000.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Load {
    pub percent: u32,
    /// `None` if the program belongs to somebody else
    #[serde(default)]
    pub busiest: Option<Busiest>,
}

/// All processes of one program together
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Busiest {
    /// Of the app or the file, without its folder
    pub name: String,
    pub percent: u32,
}

/// What the processor has done until one moment
#[derive(Debug, Clone, Default)]
pub struct Work {
    /// When this was. The start of the clock does not matter.
    pub at: Duration,
    /// How long all cores together have worked, for whomever. `None` if macOS does not say it
    pub all: Option<Duration>,
    pub processes: Vec<Process>,
}

#[derive(Debug, Clone)]
pub struct Process {
    pub pid: u32,
    /// Tells it from a later one with the same number
    pub started: u64,
    pub name: Arc<str>,
    /// How long it has worked since its start
    pub used: Duration,
}

/// Asks macOS. Remembers the names, because they never change and are half of the effort.
pub(super) struct Meter {
    origin: Instant,
    ticks: Option<mac::Ticks>,
    all: Duration,
    names: HashMap<(u32, u64), Arc<str>>,
}

impl Meter {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            ticks: None,
            all: Duration::ZERO,
            names: HashMap::new(),
        }
    }

    /// Takes about 1 ms with 800 processes. The first look takes 10 ms, because of the names.
    pub fn read(&mut self) -> Work {
        let mut names = HashMap::new();
        let processes = mac::pids().into_iter().filter_map(|pid| {
            let time = mac::processor_time(pid)?;
            let id = (pid, time.started);
            let name = match self.names.remove(&id) {
                Some(name) => name,
                None => name(&mac::program(pid)?).into(),
            };
            names.insert(id, name.clone());
            Some(Process {
                pid,
                started: time.started,
                name,
                used: time.used,
            })
        });
        let processes = processes.collect();
        // Without those that have ended
        self.names = names;
        let ticks = mac::ticks();
        if let Some((now, before)) = ticks.zip(self.ticks) {
            self.all += now.since(before);
        }
        self.ticks = ticks.or(self.ticks);
        Work {
            at: self.origin.elapsed(),
            all: ticks.map(|_| self.all),
            processes,
        }
    }
}

/// The app that a program belongs to, because `Browser Helper (Renderer)` says little.
fn name(program: &Path) -> String {
    let parts = program.iter().filter_map(|part| part.to_str());
    let app = parts.into_iter().find_map(|part| part.strip_suffix(".app"));
    let file = || program.file_name().unwrap_or_default().to_string_lossy();
    app.map_or_else(|| file().into_owned(), str::to_owned)
}

/// The sum of several looks
struct Tally<'a> {
    ours: &'a HashSet<u32>,
    first: Work,
    last: Work,
    by_us: Duration,
    by_others: HashMap<Arc<str>, Duration>,
}

impl<'a> Tally<'a> {
    fn new(ours: &'a HashSet<u32>, first: Work) -> Self {
        Self {
            ours,
            last: first.clone(),
            first,
            by_us: Duration::ZERO,
            by_others: HashMap::new(),
        }
    }

    fn add(&mut self, work: Work) {
        let id = |process: &Process| (process.pid, process.started);
        let last = self.last.processes.iter();
        let before: HashMap<_, _> = last.map(|process| (id(process), process.used)).collect();
        for process in &work.processes {
            // One that was not there at the last look has done all of its work since then.
            let before = before.get(&id(process)).copied().unwrap_or_default();
            let used = process.used.saturating_sub(before);
            if self.ours.contains(&process.pid) {
                self.by_us += used;
            } else {
                *self.by_others.entry(process.name.clone()).or_default() += used;
            }
        }
        self.last = work;
    }

    fn load(self) -> Option<Load> {
        let time = self.last.at.saturating_sub(self.first.at);
        if time < SHORTEST {
            return None;
        }
        let percent =
            |used: Duration| (used.as_secs_f64() / time.as_secs_f64() * 100.0).round() as u32;
        let all = self.last.all?.saturating_sub(self.first.all?);
        let busiest = self.by_others.into_iter().max_by_key(|(_, used)| *used);
        let busiest = busiest.map(|(name, used)| Busiest {
            name: name.to_string(),
            percent: percent(used),
        });
        Some(Load {
            percent: percent(all.saturating_sub(self.by_us)),
            busiest: busiest.filter(|busiest| busiest.percent > 0),
        })
    }
}

/// Does the work and adds up what everybody but the processes in `ours` does meanwhile. The looks in
/// between only find programs that have ended before the last one. They are on a thread of their own,
/// so they do not delay a measurement.
pub(super) fn during<T>(
    surroundings: &Surroundings,
    ours: &HashSet<u32>,
    every: Duration,
    work: impl FnOnce() -> T,
) -> (T, Option<Load>) {
    let first = surroundings.work();
    if first.all.is_none() {
        return (work(), None);
    }
    let tally = Mutex::new(Tally::new(ours, first));
    let add = || {
        let work = surroundings.work();
        tally
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .add(work);
    };
    let (running, ended) = channel::<()>();
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            let ended = ended;
            // Ends as soon as the work does, because nothing is ever sent.
            while ended.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                add();
            }
        });
        let _running = running;
        work()
    });
    add();
    let tally = tally.into_inner().unwrap_or_else(PoisonError::into_inner);
    (result, tally.load())
}

#[cfg(test)]
mod tests {
    use super::super::conditions::Around;
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn process(pid: u32, name: &str, seconds: u32) -> Process {
        Process {
            pid,
            started: 1,
            name: name.into(),
            used: SECOND * seconds,
        }
    }

    fn work(at: u32, all: u32, processes: &[(u32, &str, u32)]) -> Work {
        let processes = processes.iter();
        Work {
            at: SECOND * at,
            all: Some(SECOND * all),
            processes: processes
                .map(|&(pid, name, seconds)| process(pid, name, seconds))
                .collect(),
        }
    }

    /// The load if this is what the looks see one after the other
    fn seen(looks: Vec<Work>) -> Option<Load> {
        let ours = HashSet::from([1, 2]);
        let mut looks = looks.into_iter();
        let mut tally = Tally::new(&ours, looks.next().unwrap());
        looks.for_each(|work| tally.add(work));
        tally.load()
    }

    fn load(percent: u32, busiest: Option<(&str, u32)>) -> Option<Load> {
        let busiest = busiest.map(|(name, percent)| Busiest {
            name: name.to_owned(),
            percent,
        });
        Some(Load { percent, busiest })
    }

    #[test]
    fn everybody_else_counts() {
        // In 10 seconds: the server and the app 14, the browser 6 + 3, the editor 7, and 5 seconds
        // of programs that cannot be read
        let before = work(
            100,
            1000,
            &[
                (1, "llama-server", 50),
                (2, "LlmManager", 5),
                (3, "Browser", 70),
                (4, "Browser", 0),
                (5, "Editor", 400),
            ],
        );
        let after = work(
            110,
            1035,
            &[
                (1, "llama-server", 60),
                (2, "LlmManager", 9),
                (3, "Browser", 76),
                (4, "Browser", 3),
                (5, "Editor", 407),
            ],
        );
        assert_eq!(seen(vec![before, after]), load(210, Some(("Browser", 90))));
    }

    #[test]
    fn a_program_that_has_ended_is_found_in_between() {
        let looks = vec![
            work(0, 0, &[(3, "Browser", 70)]),
            // Started and still running, then gone
            work(2, 18, &[(3, "Browser", 71), (9, "compiler", 16)]),
            work(4, 19, &[(3, "Browser", 72)]),
        ];
        assert_eq!(seen(looks), load(475, Some(("compiler", 400))));
        // Another process with the same number starts at zero.
        let mut again = work(4, 4, &[(9, "compiler", 3)]);
        again.processes[0].started = 2;
        let looks = vec![work(0, 0, &[(9, "compiler", 50)]), again];
        assert_eq!(seen(looks), load(100, Some(("compiler", 75))));
    }

    #[test]
    fn unknown_is_not_nothing() {
        let silent = Work {
            all: None,
            ..work(10, 0, &[])
        };
        assert_eq!(seen(vec![work(0, 0, &[]), silent]), None);
        assert_eq!(seen(vec![work(0, 0, &[]), work(0, 0, &[])]), None);
        // Everything was done by programs that belong to others.
        assert_eq!(
            seen(vec![work(0, 0, &[]), work(2, 6, &[])]),
            load(300, None)
        );
        // The counters of the cores have larger steps than those of a process.
        let more = work(2, 1, &[(1, "llama-server", 2)]);
        assert_eq!(seen(vec![work(0, 0, &[]), more]), load(0, None));

        let unknown = Surroundings::new(Around::default);
        let nothing = during(&unknown, &HashSet::new(), SECOND, || "done");
        assert_eq!(nothing, ("done", None));
    }

    #[test]
    fn names_are_short_and_have_no_folder() {
        let name = |path: &str| name(Path::new(path));
        let helper =
            "/Applications/Some Browser.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper";
        assert_eq!(name(helper), "Some Browser");
        assert_eq!(name("/some/folder/.cargo/bin/cargo"), "cargo");
        assert_eq!(name("/usr/libexec/something"), "something");
    }

    #[test]
    fn this_mac_answers() {
        let meter = Mutex::new(Meter::new());
        let surroundings =
            Surroundings::new(Around::default).with_work(move || meter.lock().unwrap().read());
        let own = HashSet::from([std::process::id()]);
        let work = || {
            let start = Instant::now();
            while start.elapsed() < SHORTEST * 2 {
                std::hint::spin_loop();
            }
        };
        let (_, with) = during(&surroundings, &own, SHORTEST / 2, work);
        let (_, without) = during(&surroundings, &HashSet::new(), SHORTEST / 2, work);
        let cores = thread::available_parallelism().unwrap().get() as u32;
        let (with, without) = (with.unwrap(), without.unwrap());
        // Only finds a wrong unit. On a Mac with too much to do, time passes between the look at the
        // work and the look at the clock.
        assert!(with.percent <= cores * 300, "{with:?}");
        // This process has worked all the time, however busy the other ones are.
        assert!(without.percent >= 50, "{without:?}");
        assert!(without.busiest.is_some());
    }

    #[test]
    #[ignore = "measures how long a look takes"]
    fn a_look_costs_next_to_nothing() {
        let mut meter = Meter::new();
        for _ in 0..5 {
            let start = Instant::now();
            let work = meter.read();
            println!(
                "{:?} for {} processes",
                start.elapsed(),
                work.processes.len()
            );
        }
    }
}
