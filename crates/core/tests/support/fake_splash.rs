//! Stands in for launchd and Splash, so no test can reach the real ones: a script that answers like
//! `launchctl`, and a process that does nothing but has a real id. The lock, the files next to it and
//! the port are real too. All of it belongs to a [`World`] inside the test.
//!
//! Both crates can include this file with `#[path]`, next to `fake_launchd.rs`.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Seek, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::fake_launchd::{self, Journal, Server, Talk, close, free_port, listen};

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

    /// Needs this long to end after it was asked to
    fn slow(lasts: Duration) -> Self {
        let script = "$| = 1; $SIG{TERM} = sub { select undef, undef, undef, $ARGV[0]; exit };
                      print qq(ready\n); sleep 600 while 1";
        let mut child = Command::new("/usr/bin/perl")
            .args(["-e", script, &lasts.as_secs_f64().to_string()])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // Before that, the signal would end it at once.
        let mut line = String::new();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        output.read_line(&mut line).unwrap();
        assert_eq!(line, "ready\n");
        Self(child)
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

/// What `/status` says, apart from everything that nobody reads here
#[derive(Default)]
pub struct Work {
    /// The memory is free until somebody asks the model something.
    pub released: AtomicBool,
    /// Of everybody
    pub questions: AtomicU64,
    /// So many more looks see a question of somebody else.
    pub busy: AtomicU64,
    pub restarts: AtomicU64,
    /// It is too busy to look, and repeats what it has said before.
    pub is_old: AtomicBool,
}

impl Work {
    fn status(&self) -> String {
        let flag = |flag: &AtomicBool| flag.load(Ordering::Relaxed);
        let number = |number: &AtomicU64| number.load(Ordering::Relaxed);
        let less = |looks: u64| looks.checked_sub(1);
        let busy = self
            .busy
            .try_update(Ordering::Relaxed, Ordering::Relaxed, less);
        let active = if busy.is_ok() { r#"{"id":7}"# } else { "" };
        format!(
            r#"{{"ready":true,"weights":{{"idle_release_seconds":600,"released":{}}},
            "active_requests":[{active}],"requests":{{"submitted":{}}},
            "transport":{{"recovering":false,"restarts":{},"status_stale":{}}}}}"#,
            flag(&self.released),
            number(&self.questions),
            number(&self.restarts),
            flag(&self.is_old),
        )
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
    /// The same for `/status`
    work: Arc<Work>,
    context: Arc<AtomicU64>,
    /// Who answers the questions to the model
    talk: Arc<Mutex<Option<Talk>>>,
    server: Option<Server>,
    /// The files of its model, and the lock that says that they are in use
    files: Vec<PathBuf>,
    used: Option<File>,
    journal: Journal,
}

impl Running {
    fn new(runtime: &Path, port: u16, context: u64, about: &About) -> Self {
        fake_launchd::write(&about.journal, format!("+ splash {port}"));
        Self {
            process: Process::start(),
            port,
            runtime: runtime.to_owned(),
            lock: None,
            ready: Arc::new(AtomicUsize::new(503)),
            work: Arc::default(),
            context: Arc::new(AtomicU64::new(context)),
            talk: Arc::new(Mutex::new(about.talk.clone())),
            server: None,
            files: about.files.clone(),
            used: None,
            journal: about.journal.clone(),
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
        self.use_files();
        let (ready, context) = (Arc::clone(&self.ready), Arc::clone(&self.context));
        let work = Arc::clone(&self.work);
        let answer = move |path: &str, _: &str| match path {
            "/ready" => (ready.load(Ordering::Relaxed) as u16, "{}".to_owned()),
            "/v1/models" => {
                let context = context.load(Ordering::Relaxed);
                let body = format!(r#"{{"data":[{{"id":"x","context_length":{context}}}]}}"#);
                (200, body)
            }
            "/status" => (200, work.status()),
            _ => (404, String::new()),
        };
        let (talk, work) = (Arc::clone(&self.talk), Arc::clone(&self.work));
        // Only asked for with a question to the model
        let talk = move || {
            work.questions.fetch_add(1, Ordering::Relaxed);
            work.released.store(false, Ordering::Relaxed);
            talk.lock().unwrap().clone()
        };
        self.server = Some(Server::with_talk(listen(self.port), answer, talk));
    }

    /// Like Splash, which prepares a folder for each model and locks it. Without files, it does not say
    /// what it uses.
    fn use_files(&mut self) {
        if self.files.is_empty() {
            return;
        }
        let folder = self.runtime.with_file_name("models/.resolved");
        let folder = folder.join(format!("of-{}", self.port));
        fs::create_dir_all(&folder).unwrap();
        let path = |file: &PathBuf| format!(r#""target/{0}":{{"path":"{0}"}}"#, file.display());
        let files: Vec<String> = self.files.iter().map(path).collect();
        let record = folder.join("model.json");
        fs::write(&record, format!(r#"{{"files":{{{}}}}}"#, files.join(","))).unwrap();
        let record = File::open(record).unwrap();
        record.lock_shared().unwrap();
        self.used = Some(record);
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

    pub fn set_released(&self, is_released: bool) {
        self.work.released.store(is_released, Ordering::Relaxed);
    }

    pub fn work(&self) -> Arc<Work> {
        Arc::clone(&self.work)
    }

    /// Nothing answers any more, but the process is still there.
    pub fn close_port(&mut self) {
        close(self.server.take().into_iter().collect(), |_| false);
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.close_port();
        for lock in self.lock.iter().chain(&self.used) {
            lock.unlock().unwrap();
        }
        fake_launchd::write(&self.journal, format!("- splash {}", self.port));
    }
}

/// A Splash in a terminal, which ends by itself when somebody asks its process to
pub struct Foreign {
    running: Arc<Mutex<Option<Running>>>,
    watch: Option<JoinHandle<()>>,
}

impl Foreign {
    fn new(running: Running) -> Self {
        let running = Arc::new(Mutex::new(Some(running)));
        let watched = Arc::clone(&running);
        let watch = thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_millis(2));
                let mut running = watched.lock().unwrap();
                let Some(there) = running.as_mut() else {
                    return;
                };
                if !there.process.is_running() {
                    running.take();
                    return;
                }
            }
        });
        Self {
            running,
            watch: Some(watch),
        }
    }

    pub fn is_there(&self) -> bool {
        self.running.lock().unwrap().is_some()
    }

    /// The user ends it.
    pub fn end(&self) {
        self.running.lock().unwrap().take();
    }
}

impl Drop for Foreign {
    fn drop(&mut self) {
        self.end();
        if let Some(watch) = self.watch.take() {
            let _ = watch.join();
        }
    }
}

/// What every new [`Running`] gets
#[derive(Default)]
struct About {
    files: Vec<PathBuf>,
    talk: Option<Talk>,
    journal: Journal,
}

pub fn write_record(runtime: &Path, port: u16, pid: u32, phase: &str) {
    let text = format!(r#"{{"pid":{pid},"phase":{phase}}}"#);
    fs::write(runtime.join(format!("serve-{port}.json")), text).unwrap();
}

/// What the plist says after `--model`
fn model_in(plist: &str) -> String {
    let (_, rest) = plist.split_once("<string>--model</string>").unwrap();
    let (_, rest) = rest.split_once("<string>").unwrap();
    rest.split_once("</string>").unwrap().0.to_owned()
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
    about: About,
    /// The name that the last start has given to its model
    model: String,
    questions: usize,
    left: std::vec::IntoIter<Step>,
    ending: Option<usize>,
    runtime: PathBuf,
    log: PathBuf,
    port: u16,
}

impl World {
    /// The files of every model that starts from now on
    pub fn set_files(&mut self, files: &[&Path]) {
        self.about.files = files.iter().map(|&file| file.to_owned()).collect();
    }

    /// Who answers for every model that starts from now on
    pub fn set_talk(&mut self, talk: Talk) {
        self.about.talk = Some(talk);
    }

    /// Gets a line for each start and each end.
    pub fn set_journal(&mut self, journal: Journal) {
        self.about.journal = journal;
    }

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
                let plist = fs::read_to_string(&plist).unwrap_or_default();
                if self.is_known || !plist.contains(LABEL) {
                    return (5, String::new());
                }
                self.model = model_in(&plist);
                self.is_known = true;
                self.wait_status = 0;
                self.questions = 0;
                self.left = self.steps.clone().into_iter();
                let (port, context) = (self.port, self.context);
                self.running = Some(Running::new(&self.runtime, port, context, &self.about));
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
            running.take_lock(&self.model);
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
            about: About::default(),
            model: String::new(),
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
        self.with_process(port, model, None)
    }

    fn with_process(&self, port: u16, model: &str, process: Option<Process>) -> Running {
        let mut running = Running::new(&self.runtime, port, 65_536, &self.world().about);
        if let Some(process) = process {
            running.process = process;
        }
        running.take_lock(model);
        running.write(r#""ready""#);
        running.set_ready(true);
        running
    }

    /// The same, but it ends when its process is asked to. `lasts` is how long that takes.
    pub fn in_terminal(&self, port: u16, lasts: Duration) -> Foreign {
        Foreign::new(self.with_process(port, MODEL, Some(Process::slow(lasts))))
    }
}

fn lock(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}
