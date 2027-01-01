//! Stands in for launchd and Splash, so no test can reach the real ones: a script that answers like
//! `launchctl`, and a process that does nothing but has a real id. The lock, the files next to it and
//! the port are real too. All of it belongs to a [`World`] inside the test.
//!
//! Both crates can include this file with `#[path]`, next to `fake_launchd.rs`.

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::fake_launchd::{Server, Talk, close, free_port, listen};

pub const LABEL: &str = "local.llm-manager.splash";
pub const MODEL: &str = "unsloth/Qwen4-35B-A3B-GGUF:UD-IQ3_XXS";

/// What a started Splash does next. launchd has to be asked once for each step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The process is there, but has neither the lock nor written anything.
    Nothing,
    /// Writes this phase, with everything else that belongs to it: `"warming","warmup":{…}`.
    Phase(String),
    /// Answers questions from now on.
    Ready,
    /// Writes this into its log.
    Says(&'static str),
    /// Ends with this status, as launchd reports it.
    Ends(i32),
}

impl Step {
    pub fn phase(name: &str) -> Self {
        Self::Phase(format!("\"{name}\""))
    }

    pub fn warming(done: u64, steps: u64) -> Self {
        Self::Phase(format!(
            r#""warming","warmup":{{"steps_done":{done},"steps":{steps}}}"#
        ))
    }

    pub fn failed(failure: &str) -> Self {
        Self::Phase(format!(r#""failed","failure":{failure}"#))
    }
}

type Event = Box<dyn FnOnce(&mut World) + Send>;

/// A process with a real id that does nothing
pub struct Process(Child);

impl Process {
    pub fn start() -> Self {
        Self(Command::new("/bin/sleep").arg("600").spawn().unwrap())
    }

    pub fn id(&self) -> u32 {
        self.0.id()
    }

    pub fn is_running(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        // Else its id would still exist.
        let _ = self.0.wait();
    }
}

/// A Splash that holds its port
pub struct Running {
    pub process: Process,
    port: u16,
    runtime: PathBuf,
    lock: Option<File>,
    /// What it answers for `/ready`, shared with the web server
    ready: Arc<AtomicUsize>,
    context: Arc<AtomicU64>,
    /// Who answers the questions to the model
    talk: Arc<Mutex<Option<Talk>>>,
    server: Option<Server>,
}

impl Running {
    fn new(runtime: &Path, port: u16, context: u64) -> Self {
        Self {
            process: Process::start(),
            port,
            runtime: runtime.to_owned(),
            lock: None,
            ready: Arc::new(AtomicUsize::new(503)),
            context: Arc::new(AtomicU64::new(context)),
            talk: Arc::default(),
            server: None,
        }
    }

    fn take_lock(&mut self, model: &str) {
        fs::create_dir_all(&self.runtime).unwrap();
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.runtime.join(format!("serve-{}.lock", self.port)))
            .unwrap();
        // Like Splash, which does not wait either.
        file.try_lock().unwrap();
        file.set_len(0).unwrap();
        file.rewind().unwrap();
        let (pid, port) = (self.process.id(), self.port);
        let text =
            format!(r#"{{"pid": {pid}, "model": "{model}", "port": {port}, "host": "127.0.0.1"}}"#);
        file.write_all(text.as_bytes()).unwrap();
        self.lock = Some(file);
        let (ready, context) = (Arc::clone(&self.ready), Arc::clone(&self.context));
        let answer = move |path: &str, _: &str| match path {
            "/ready" => (ready.load(Ordering::Relaxed) as u16, "{}".to_owned()),
            "/v1/models" => {
                let context = context.load(Ordering::Relaxed);
                let body = format!(r#"{{"data":[{{"id":"x","context_length":{context}}}]}}"#);
                (200, body)
            }
            _ => (404, String::new()),
        };
        let talk = Arc::clone(&self.talk);
        let talk = move || talk.lock().unwrap().clone();
        self.server = Some(Server::with_talk(listen(self.port), answer, talk));
    }

    /// Everything behind `"phase":`
    pub fn write(&self, phase: &str) {
        write_record(&self.runtime, self.port, self.process.id(), phase);
    }

    pub fn set_talk(&self, talk: Talk) {
        *self.talk.lock().unwrap() = Some(talk);
    }

    pub fn set_ready(&self, is_ready: bool) {
        let code = if is_ready { 200 } else { 503 };
        self.ready.store(code, Ordering::Relaxed);
    }

    /// Nothing answers any more, but the process is still there.
    pub fn close_port(&mut self) {
        close(self.server.take().into_iter().collect(), |_| false);
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.close_port();
        if let Some(lock) = &self.lock {
            lock.unlock().unwrap();
        }
    }
}

pub fn write_record(runtime: &Path, port: u16, pid: u32, phase: &str) {
    let text = format!(r#"{{"pid":{pid},"phase":{phase}}}"#);
    fs::write(runtime.join(format!("serve-{port}.json")), text).unwrap();
}

/// The two files that a Splash leaves behind, without the lock
pub fn write_leftovers(runtime: &Path, port: u16, pid: u32) {
    fs::create_dir_all(runtime).unwrap();
    write_record(runtime, port, pid, r#""ready""#);
    let text =
        format!(r#"{{"pid": {pid}, "model": "{MODEL}", "port": {port}, "host": "127.0.0.1"}}"#);
    fs::write(runtime.join(format!("serve-{port}.lock")), text).unwrap();
}

pub struct World {
    /// For the next start
    pub steps: Vec<Step>,
    /// What `/v1/models` says
    pub context: u64,
    /// How often launchd is asked after `bootout` until the process is gone
    pub ends_after: usize,
    /// Whether launchd knows the service
    pub is_known: bool,
    pub wait_status: i32,
    pub running: Option<Running>,
    /// Every call that changes something
    pub calls: Vec<String>,
    /// Happens when launchd is asked this many times after a start.
    pub event: Option<(usize, Event)>,
    questions: usize,
    left: std::vec::IntoIter<Step>,
    ending: Option<usize>,
    runtime: PathBuf,
    log: PathBuf,
    port: u16,
}

impl World {
    fn launchctl(&mut self, arguments: &[&str]) -> (i32, String) {
        match arguments {
            ["list", LABEL] => {
                self.questions += 1;
                if self.running.is_some()
                    && self
                        .event
                        .as_ref()
                        .is_some_and(|(at, _)| *at < self.questions)
                    && let Some((_, event)) = self.event.take()
                {
                    event(self);
                }
                self.go_on();
                if self.is_known {
                    (0, self.list())
                } else {
                    (113, String::new())
                }
            }
            // The path has spaces.
            ["bootstrap", domain, plist @ ..] if domain.starts_with("gui/") => {
                self.calls.push("bootstrap".to_owned());
                let plist = plist.join(" ");
                let is_right = fs::read_to_string(&plist).is_ok_and(|text| text.contains(LABEL));
                if self.is_known || !is_right {
                    return (5, String::new());
                }
                self.is_known = true;
                self.wait_status = 0;
                self.questions = 0;
                self.left = self.steps.clone().into_iter();
                self.running = Some(Running::new(&self.runtime, self.port, self.context));
                (0, String::new())
            }
            ["bootout", target] if target.ends_with(&format!("/{LABEL}")) => {
                self.calls.push("bootout".to_owned());
                if !self.is_known {
                    return (3, String::new());
                }
                self.ending = Some(self.ends_after);
                (0, String::new())
            }
            _ => (64, String::new()),
        }
    }

    fn go_on(&mut self) {
        match &mut self.ending {
            Some(0) => {
                self.ending = None;
                self.is_known = false;
                self.running = None;
                return;
            }
            Some(left) => {
                *left -= 1;
                return;
            }
            None => {}
        }
        let (Some(running), Some(step)) = (&mut self.running, self.left.next()) else {
            return;
        };
        if running.lock.is_none() && matches!(step, Step::Phase(_) | Step::Ready) {
            running.take_lock(MODEL);
        }
        match step {
            Step::Nothing => {}
            Step::Phase(phase) => running.write(&phase),
            Step::Ready => {
                running.set_ready(true);
                running.write(r#""ready""#);
            }
            Step::Says(text) => {
                let mut log = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.log)
                    .unwrap();
                log.write_all(text.as_bytes()).unwrap();
            }
            Step::Ends(status) => self.end(status),
        }
    }

    /// The process ends, and launchd still knows the service.
    pub fn end(&mut self, wait_status: i32) {
        self.running = None;
        self.wait_status = wait_status;
    }

    fn list(&self) -> String {
        let pid = self.running.as_ref().map(|running| running.process.id());
        let pid = pid.map(|pid| format!("\t\"PID\" = {pid};\n"));
        format!(
            "{{\n\t\"Label\" = \"{LABEL}\";\n\t\"LastExitStatus\" = {};\n{}}};\n",
            self.wait_status,
            pid.unwrap_or_default()
        )
    }
}

pub struct FakeSplash {
    pub launchctl: PathBuf,
    pub port: u16,
    runtime: PathBuf,
    world: Arc<Mutex<World>>,
    _control: Server,
}

impl FakeSplash {
    /// `runtime` is the folder in which every Splash writes, `log` the file in the plist.
    pub fn install(home: &Path, runtime: &Path, log: &Path) -> Self {
        let port = free_port();
        let world = Arc::new(Mutex::new(World {
            steps: vec![
                Step::Nothing,
                Step::phase("starting"),
                Step::phase("loading"),
                Step::warming(0, 2),
                Step::warming(1, 2),
                Step::Ready,
            ],
            context: 65_536,
            ends_after: 0,
            is_known: false,
            wait_status: 0,
            running: None,
            calls: Vec::new(),
            event: None,
            questions: 0,
            left: Vec::new().into_iter(),
            ending: None,
            runtime: runtime.to_owned(),
            log: log.to_owned(),
            port,
        }));
        let for_control = Arc::clone(&world);
        let control = Server::start(listen(0), move |_, body| {
            let arguments: Vec<&str> = body.split(' ').collect();
            let (code, output) = lock(&for_control).launchctl(&arguments);
            (200, format!("{code}\n{output}"))
        });
        let launchctl = home.join("fake-launchctl-for-splash");
        let script = format!(
            "#!/bin/sh\n/usr/bin/curl -q -s --noproxy '*' --max-time 20 --data-binary \"$*\" \
             http://127.0.0.1:{}/ | {{ read -r code; cat; exit \"$code\"; }}\n",
            control.port()
        );
        fs::write(&launchctl, script).unwrap();
        fs::set_permissions(&launchctl, PermissionsExt::from_mode(0o755)).unwrap();
        Self {
            launchctl,
            port,
            runtime: runtime.to_owned(),
            world,
            _control: control,
        }
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        lock(&self.world)
    }

    /// A Splash that somebody has started in the terminal, until the result is dropped
    pub fn foreign(&self, port: u16) -> Running {
        self.foreign_with(port, MODEL)
    }

    pub fn foreign_with(&self, port: u16, model: &str) -> Running {
        let mut running = Running::new(&self.runtime, port, 65_536);
        running.take_lock(model);
        running.write(r#""ready""#);
        running.set_ready(true);
        running
    }
}

fn lock(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}
