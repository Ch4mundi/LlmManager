//! The programs that are open, how much memory each one uses, and closing those that nobody needs at
//! the moment, so a model has more room.
//!
//! Which ones those are is up to the user. This module only knows what must never be in the list:
//! macOS itself, this app, and whatever holds a model. And it proposes the apps in the Dock, because
//! they can ask whether to save something, and LM Studio while it has no model.
//!
//! Nothing is ever forced. An app is asked to quit as if by its own menu, and a program without one
//! gets SIGTERM. What does not want to end stays open, and the result says so.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};

use crate::control::Status;
use crate::lm_studio;
use crate::mac;
pub use crate::mac::OpenApp;
use crate::system::{Memory, is_lm_studio};

/// Closing something smaller in the background is not worth a line in the list.
const WORTH_CLOSING: u64 = 50_000_000;

/// Everything that runs in them would end too, so they are only closed if the user says so.
const TERMINALS: [&str; 9] = [
    "com.apple.Terminal",
    "com.github.wez.wezterm",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "co.zeit.hyper",
    "dev.warp.Warp-Stable",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "org.tabby",
];

/// Without a model it is only in the way, and the app opens it again for the next one.
const LM_STUDIO: &str = "ai.elementlabs.lmstudio";

/// Programs that hold a model, whoever has started them
const SERVERS: [&str; 2] = ["llama-server", "splash"];

/// A process of this user
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// Tells it from a later one with the same number
    pub started: u64,
    /// For which process it works, if macOS says so
    pub responsible: Option<u32>,
    pub path: PathBuf,
    /// As Activity Monitor shows it
    pub footprint: u64,
}

/// What runs at one moment
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// This app
    pub own: u32,
    pub processes: Vec<Process>,
    /// Who has started whom, also for processes of others
    pub parents: BTreeMap<u32, u32>,
    pub apps: Vec<OpenApp>,
}

impl Snapshot {
    /// Takes some milliseconds.
    pub fn of_this_mac() -> Self {
        let pids = mac::pids();
        let process = |&pid: &u32| {
            Some(Process {
                pid,
                // Both are only answered for processes of this user.
                started: mac::processor_time(pid)?.started,
                footprint: mac::process(pid)?.footprint,
                responsible: mac::responsible(pid),
                path: mac::program(pid)?,
            })
        };
        let parent = |&pid: &u32| Some((pid, mac::parent(pid)?));
        Self {
            own: std::process::id(),
            processes: pids.iter().filter_map(process).collect(),
            parents: pids.iter().filter_map(parent).collect(),
            apps: mac::open_apps(),
        }
    }

    fn process(&self, pid: u32) -> Option<&Process> {
        self.processes.iter().find(|process| process.pid == pid)
    }

    fn runs(&self, target: &Target) -> bool {
        self.process(target.pid)
            .is_some_and(|process| process.started == target.started)
    }

    /// The process itself, the one that has started it, and so on
    fn line(&self, pid: u32) -> Vec<u32> {
        let mut line = vec![pid];
        let mut last = pid;
        while let Some(&parent) = self.parents.get(&last) {
            // 1 is launchd. And the processes were not all looked at in the same moment.
            if parent <= 1 || line.contains(&parent) {
                break;
            }
            line.push(parent);
            last = parent;
        }
        line
    }

    /// The program to which a process belongs. `None` if it is a part of macOS.
    fn owner(&self, process: &Process) -> Option<Owner> {
        self.owner_by_line(process.pid).or_else(|| {
            // Parts of macOS that work for an app, such as the pages of Safari. For all others,
            // this says too much: a program started in a terminal can outlive it.
            let responsible = process
                .responsible
                .filter(|_| is_part_of_macos(&process.path));
            self.owner_by_line(responsible?)
        })
    }

    fn owner_by_line(&self, pid: u32) -> Option<Owner> {
        let line = self.line(pid);
        let known = line.iter().filter_map(|&pid| self.process(pid));
        // The nearest app: an editor that was started in a terminal is one of its own.
        let app = known.clone().find_map(|process| {
            if let Some(bundle) = outer_bundle(&process.path) {
                return self.may_close(bundle).then(|| Owner::App(bundle.into()));
            }
            let mut apps = self.apps.iter();
            let is_it = |app: &OpenApp| app.pid == process.pid && app.is_in_dock;
            apps.any(is_it).then_some(Owner::Process(process.pid))
        });
        app.or_else(|| {
            let mut foreign = known.filter(|process| !is_part_of_macos(&process.path));
            foreign.next_back().map(|first| Owner::Process(first.pid))
        })
    }

    /// Apps of macOS only count if the user has opened them: Safari, but neither the Finder nor what
    /// draws the menu bar.
    fn may_close(&self, bundle: &Path) -> bool {
        !is_part_of_macos(bundle)
            || !bundle.starts_with("/System/Library")
                && self.apps_in(bundle).any(|app| app.is_in_dock)
    }

    fn apps_in(&self, bundle: &Path) -> impl Iterator<Item = &OpenApp> {
        let is_inside = move |app: &&OpenApp| {
            let inner = app.bundle.as_deref();
            inner.is_some_and(|inner| inner.starts_with(bundle))
        };
        self.apps.iter().filter(is_inside)
    }

    /// Everything that could be closed, also if it is not worth it
    fn programs(&self, keep: &Keep) -> Vec<Program> {
        let mut groups: BTreeMap<Owner, Vec<&Process>> = BTreeMap::new();
        for process in &self.processes {
            if let Some(owner) = self.owner(process) {
                groups.entry(owner).or_default().push(process);
            }
        }
        // Without the terminal in which it was started, this app would end too.
        for pid in self.line(self.own) {
            if let Some(owner) = self.owner_by_line(pid) {
                groups.remove(&owner);
            }
        }

        let mut programs: BTreeMap<String, Program> = BTreeMap::new();
        for (owner, processes) in groups {
            if processes.iter().any(|process| keep.needs(process)) {
                continue;
            }
            let program = self.program(&owner, &processes);
            // Several copies of the same program cannot be told apart in the list.
            if let Some(same) = programs.get_mut(&program.id) {
                same.footprint += program.footprint;
                same.targets.extend(program.targets);
            } else {
                programs.insert(program.id.clone(), program);
            }
        }
        programs.into_values().collect()
    }

    fn program(&self, owner: &Owner, processes: &[&Process]) -> Program {
        let apps: Vec<&OpenApp> = match owner {
            Owner::App(bundle) => self.apps_in(bundle).collect(),
            Owner::Process(pid) => self.apps.iter().filter(|app| app.pid == *pid).collect(),
        };
        let path = match owner {
            Owner::App(bundle) => bundle.clone(),
            Owner::Process(pid) => self
                .process(*pid)
                .map_or_else(PathBuf::new, |process| process.path.clone()),
        };
        // An app can have others inside, which only help it.
        let main = apps.iter().find(|app| match owner {
            Owner::App(bundle) => app.bundle.as_ref() == Some(bundle),
            Owner::Process(_) => true,
        });
        let id = main.and_then(|app| app.id.clone());
        let id = id.unwrap_or_else(|| path.to_string_lossy().into_owned());
        let name = main.and_then(|app| app.name.clone()).or_else(|| {
            let name = match owner {
                Owner::App(_) => path.file_stem(),
                Owner::Process(_) => path.file_name(),
            };
            name.map(|name| name.to_string_lossy().into_owned())
        });
        let is_in_dock = apps.iter().any(|app| app.is_in_dock);

        // Whoever can be asked like a user would do it is asked like that. Extensions cannot.
        let can_quit = |app: &&&OpenApp| match is_in_dock {
            true => app.is_in_dock,
            false => {
                let bundle = app.bundle.as_deref().and_then(Path::extension);
                bundle.is_some_and(|ending| ending == "app")
            }
        };
        let target = |pid: u32, by_menu| {
            let started = self.process(pid)?.started;
            Some(Target {
                pid,
                started,
                by_menu,
            })
        };
        let quits = apps.iter().filter(can_quit);
        let mut targets: Vec<Target> = quits.filter_map(|app| target(app.pid, true)).collect();
        if targets.is_empty() {
            let own = processes
                .iter()
                .filter(|process| !is_part_of_macos(&process.path));
            targets = own
                .filter_map(|process| target(process.pid, false))
                .collect();
        }

        Program {
            is_proposed: is_in_dock && !TERMINALS.contains(&id.as_str()) || id == LM_STUDIO,
            id,
            name: name.unwrap_or_default(),
            path: matches!(owner, Owner::Process(_)).then_some(path),
            footprint: processes.iter().map(|process| process.footprint).sum(),
            is_in_dock,
            targets,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    /// The bundle around everything
    App(PathBuf),
    /// The first process of a program without a bundle
    Process(u32),
}

/// `/Applications/Editor.app` for everything inside of it
fn outer_bundle(path: &Path) -> Option<&Path> {
    let is_app = |path: &&Path| path.extension().is_some_and(|ending| ending == "app");
    path.ancestors().filter(is_app).last()
}

/// Everything that comes with macOS or with the tools of Xcode
fn is_part_of_macos(path: &Path) -> bool {
    const OWN: [&str; 6] = [
        "/System",
        "/usr",
        "/bin",
        "/sbin",
        "/Library/Apple",
        "/Library/Developer",
    ];
    /// Where the user can install something too
    const FOREIGN: [&str; 2] = ["/System/Volumes/Data", "/usr/local"];
    let is_in = |folders: &[&str]| folders.iter().any(|folder| path.starts_with(folder));
    is_in(&OWN) && !is_in(&FOREIGN)
}

/// What stays open, whatever the user would like: a model that is in use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keep {
    pids: Vec<u32>,
    lm_studio: bool,
    ollama: bool,
}

impl Keep {
    /// `is_busy`: the app is starting, stopping or testing a model right now.
    pub fn new(status: &Status, is_busy: bool) -> Self {
        let llama = status.llama.iter().filter_map(|llama| llama.pid);
        let splash = status.splash.iter().flat_map(|splash| {
            let others = splash.others.iter().filter_map(|other| other.pid);
            others.chain(splash.pid)
        });
        // Without an answer, something may be loaded.
        let lm_studio = match &status.others.lm_studio {
            lm_studio::State::Closed => false,
            lm_studio::State::Running { loaded, .. } => !loaded.is_empty(),
            lm_studio::State::Silent | lm_studio::State::Unclear => true,
        };
        let ollama = status.others.ollama.as_ref();
        Self {
            pids: llama.chain(splash).collect(),
            lm_studio: lm_studio || is_busy,
            ollama: ollama.is_none_or(|loaded| !loaded.is_empty()),
        }
    }

    fn needs(&self, process: &Process) -> bool {
        let name = process.path.file_name().and_then(|name| name.to_str());
        let is_ollama = || {
            let mut parts = process.path.iter();
            name == Some("ollama") || parts.any(|part| part == "Ollama.app")
        };
        self.pids.contains(&process.pid)
            || name.is_some_and(|name| SERVERS.contains(&name))
            || self.lm_studio && is_lm_studio(&process.path)
            || self.ollama && is_ollama()
    }
}

/// A program with all of its processes
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Stays the same when it is opened again
    pub id: String,
    pub name: String,
    /// Only for a program without a bundle, whose name alone can say too little: `python3`
    pub path: Option<PathBuf>,
    /// Of all processes together. Not exactly what comes back: a part of it can be compressed.
    pub footprint: u64,
    /// The others can hardly be seen, and nobody knows what depends on them.
    pub is_in_dock: bool,
    /// A good choice as long as the user has not said anything else
    pub is_proposed: bool,
    /// The processes that are asked. All others of the program end with them.
    targets: Vec<Target>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Target {
    pid: u32,
    started: u64,
    /// Like "Quit" in the menu, or else with a signal
    by_menu: bool,
}

/// How a process is asked to end
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Like "Quit" in its menu
    Quit(u32),
    /// SIGTERM
    Terminate(u32),
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub poll: Duration,
    /// How long a program has to end. After that, it is probably asking the user something.
    pub patience: Duration,
    /// Until the memory is free and launchd has started again what it always starts
    pub settle: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(250),
            patience: Duration::from_secs(15),
            settle: Duration::from_secs(1),
        }
    }
}

/// What has become of it
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Closed {
    pub closed: usize,
    /// Names of the programs that did not end, or that were there again at once
    pub still_open: Vec<String>,
    /// "Memory Used" in Activity Monitor, before and after. `None` if macOS does not say it, or if
    /// nothing was closed
    pub used: Option<(u64, u64)>,
}

/// The programs of this Mac. Tests have their own ones.
#[derive(Clone)]
pub struct OpenPrograms {
    look: Arc<dyn Fn() -> Snapshot + Send + Sync>,
    ask: Arc<dyn Fn(Request) -> bool + Send + Sync>,
    timing: Timing,
}

impl OpenPrograms {
    pub fn of_this_mac() -> Self {
        Self::new(Snapshot::of_this_mac, ask, Timing::default())
    }

    /// `ask` says whether the request has arrived, not whether the program ends.
    pub fn new(
        look: impl Fn() -> Snapshot + Send + Sync + 'static,
        ask: impl Fn(Request) -> bool + Send + Sync + 'static,
        timing: Timing,
    ) -> Self {
        Self {
            look: Arc::new(look),
            ask: Arc::new(ask),
            timing,
        }
    }

    /// What could be closed: first the apps in the Dock, and the largest ones first.
    pub fn list(&self, keep: &Keep) -> Vec<Program> {
        let mut programs = (self.look)().programs(keep);
        programs.retain(|program| program.is_in_dock || program.footprint >= WORTH_CLOSING);
        programs.sort_by_key(|program| {
            let size = std::cmp::Reverse(program.footprint);
            (!program.is_in_dock, size, program.name.clone())
        });
        programs
    }

    /// Asks the programs to end and waits for them. `keep` has to be new: a model can have been loaded
    /// since the list was shown. `progress` gets the names of those that are still open.
    pub fn close(
        &self,
        chosen: &[Program],
        keep: &Keep,
        memory: &Memory,
        progress: &dyn Fn(Vec<String>),
    ) -> Closed {
        let used = || memory.sample().usage.map(|usage| usage.used());
        let names = |programs: &[Program]| -> Vec<String> {
            programs
                .iter()
                .map(|program| program.name.clone())
                .collect()
        };
        let before = used();
        let first = (self.look)();
        let now = first.programs(keep);

        let mut still_open = Vec::new();
        let mut waiting = Vec::new();
        for program in chosen {
            let Some(program) = now.iter().find(|other| other.id == program.id) else {
                // It has ended by itself, or it is needed now.
                if program.targets.iter().any(|target| first.runs(target)) {
                    still_open.push(program.clone());
                }
                continue;
            };
            // All of them, also after one that could not be asked
            let arrived = program.targets.iter().filter(|target| {
                (self.ask)(match target.by_menu {
                    true => Request::Quit(target.pid),
                    false => Request::Terminate(target.pid),
                })
            });
            if arrived.count() > 0 {
                waiting.push(program.clone());
            } else {
                still_open.push(program.clone());
            }
        }

        let deadline = Instant::now() + self.timing.patience;
        progress(names(&waiting));
        while !waiting.is_empty() && Instant::now() < deadline {
            thread::sleep(self.timing.poll);
            let look = (self.look)();
            let count = waiting.len();
            waiting.retain(|program| program.targets.iter().any(|target| look.runs(target)));
            if waiting.len() != count {
                progress(names(&waiting));
            }
        }
        still_open.append(&mut waiting);

        if chosen.len() > still_open.len() {
            thread::sleep(self.timing.settle);
            // launchd starts some programs again as soon as they end.
            let there: BTreeSet<String> = (self.look)()
                .programs(&Keep::default())
                .into_iter()
                .filter(|program| program.path.is_some())
                .map(|program| program.id)
                .collect();
            let is_back = |program: &&Program| {
                there.contains(&program.id)
                    && !still_open.iter().any(|other| other.id == program.id)
            };
            let back: Vec<Program> = chosen.iter().filter(is_back).cloned().collect();
            still_open.extend(back);
        }
        let closed = chosen.len() - still_open.len();
        Closed {
            closed,
            still_open: names(&still_open),
            used: before.zip(used()).filter(|_| closed > 0),
        }
    }
}

impl fmt::Debug for OpenPrograms {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("OpenPrograms")
    }
}

fn ask(request: Request) -> bool {
    match request {
        Request::Quit(pid) => mac::ask_to_quit(pid),
        Request::Terminate(pid) => {
            let pid = i32::try_from(pid).ok().and_then(Pid::from_raw);
            pid.is_some_and(|pid| kill_process(pid, Signal::TERM).is_ok())
        }
    }
}

#[cfg(test)]
mod tests;
