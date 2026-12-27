//! Stands in for launchd and llama-server, so no test can reach the real ones: a script that
//! answers like `launchctl`, and a web server on a free port that answers like llama-server.
//! Both only pass questions on to a [`World`] inside the test.
//!
//! Both crates include this file with `#[path]`. It only uses the standard library.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const LABEL: &str = "org.example.llama-serve";

/// What a started server does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    /// Is ready after this many questions for `/health`.
    Loads(usize),
    Never,
    /// Ends at once with this code and text.
    Exits(i32, &'static str),
    /// Crashes after launchd was asked this many times. launchd then starts it again.
    Crashes(usize, &'static str),
}

/// What a running server does after SIGTERM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Clean,
    Ignores,
    /// Crashes once, so launchd starts it again.
    Crashes,
}

pub type Journal = Arc<Mutex<Vec<String>>>;

type Event = Box<dyn FnOnce(&mut World) + Send>;

/// Answers a question to the model over its connection, on a thread of its own. Gets the path and the
/// question. If the server ends, the connection is closed under it.
pub type Talk = Arc<dyn Fn(&str, &str, TcpStream) + Send + Sync>;

pub struct World {
    pub run: Run,
    pub end: End,
    /// Alias for each key. llama-server would get it from llm-models.zsh.
    pub aliases: HashMap<String, String>,
    /// Model file for each key. The server only names those that are here.
    pub files: HashMap<String, PathBuf>,
    /// The model itself. Without it, the server has no such page.
    pub talk: Option<Talk>,
    /// How often `/slots` still says that the model is working. `None`: there is no such page.
    pub busy: Option<usize>,
    /// What `/props` says about the context
    pub context: u64,
    /// Without it, `launchctl list` does not know the label.
    pub loaded: bool,
    pub pid: Option<u32>,
    pub wait_status: i32,
    /// Every call that changes something, such as `kickstart` or `kill SIGTERM`
    pub calls: Vec<String>,
    /// How often a server was started, also by launchd itself
    pub starts: usize,
    /// Happen when launchd is asked for the state after a start, with the number of questions
    /// before
    pub events: Vec<(usize, Event)>,
    /// What was loaded and unloaded, in the right order. Can be shared with other programs.
    pub journal: Journal,
    questions: usize,
    health_questions: usize,
    restart_in: Option<usize>,
    key: String,
    alias: String,
    port: u16,
    server: Option<Server>,
    /// Servers of ended processes. Their threads may wait for the world, so they are only dropped
    /// while nobody holds it.
    ended: Vec<Server>,
    selected: PathBuf,
    log: PathBuf,
}

impl World {
    /// What `llm-start` does in a terminal
    pub fn llm_start(&mut self, key: &str) {
        // Else the time of the change could be the same as before.
        thread::sleep(Duration::from_millis(5));
        fs::create_dir_all(self.selected.parent().unwrap()).unwrap();
        fs::write(&self.selected, format!("{key}\n")).unwrap();
        self.kickstart();
    }

    /// What `llm-stop` does in a terminal
    pub fn llm_stop(&mut self) {
        if self.pid.is_some() {
            self.gone(if self.is_ready() { 0 } else { 15 });
        }
    }

    /// Set while launchd is about to start a crashed server again
    pub fn restarts_left(&self) -> Option<usize> {
        self.restart_in
    }

    pub fn is_ready(&self) -> bool {
        self.pid.is_some() && matches!(self.run, Run::Loads(n) if self.health_questions >= n)
    }

    fn kickstart(&mut self) {
        if self.pid.is_some() {
            self.gone(15);
        }
        self.restart_in = None;
        self.start();
    }

    fn start(&mut self) {
        self.starts += 1;
        self.questions = 0;
        self.health_questions = 0;
        let key = fs::read_to_string(&self.selected).unwrap_or_default();
        let key = key.trim();
        self.alias = self.aliases.get(key).cloned().unwrap_or_default();
        let alias = &self.alias;
        let text = format!("Binary: /fake/llama-server\nModell: {key} ({alias}), ctx=65536\n");
        self.write_log(&text);
        self.key = key.to_owned();
        match self.run {
            Run::Exits(code, text) => {
                self.write_log(text);
                self.wait_status = code << 8;
            }
            Run::Loads(_) | Run::Never | Run::Crashes(..) => {
                // Higher than any real process, so nothing real is ever meant
                self.pid = Some(4_000_000 + self.starts as u32);
                write(&self.journal, format!("+ {key}"));
            }
        }
    }

    fn gone(&mut self, wait_status: i32) {
        if self.pid.take().is_some() {
            write(&self.journal, format!("- {}", self.key));
        }
        self.wait_status = wait_status;
        self.ended.extend(self.server.take());
    }

    pub fn write_log(&self, text: &str) {
        fs::create_dir_all(self.log.parent().unwrap()).unwrap();
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .unwrap();
        log.write_all(text.as_bytes()).unwrap();
    }

    /// Exit code and output of `launchctl`
    fn launchctl(&mut self, arguments: &[&str]) -> (i32, String) {
        match arguments {
            ["list", LABEL] if self.loaded => (0, self.list()),
            ["kickstart", target] if is_target(target) => {
                self.calls.push("kickstart".to_owned());
                if self.pid.is_none() {
                    self.kickstart();
                }
                (0, String::new())
            }
            ["kill", signal, target] if is_target(target) => {
                self.calls.push(format!("kill {signal}"));
                if self.pid.is_none() {
                    return (3, String::new());
                }
                match (*signal, self.end) {
                    ("SIGKILL", _) => self.gone(9),
                    ("SIGTERM", End::Clean) => {
                        let status = if self.is_ready() { 0 } else { 15 };
                        self.write_log("0.1 I srv    operator(): cleaning up before exit...\n");
                        self.gone(status);
                    }
                    ("SIGTERM", End::Crashes) => {
                        self.end = End::Clean;
                        self.gone(6);
                        self.restart_in = Some(2);
                    }
                    _ => {}
                }
                (0, String::new())
            }
            ["list", _] => (113, String::new()),
            _ => (64, String::new()),
        }
    }

    fn list(&mut self) -> String {
        self.questions += 1;
        let questions = self.questions;
        while let Some(index) = self.events.iter().position(|(at, _)| *at < questions) {
            let (_, event) = self.events.remove(index);
            event(self);
        }
        match (self.pid, self.run, &mut self.restart_in) {
            (Some(_), Run::Crashes(after, text), _) if self.questions > after => {
                self.write_log(text);
                self.gone(6);
                self.restart_in = Some(2);
            }
            (None, _, Some(0)) => {
                self.restart_in = None;
                self.start();
            }
            (None, _, Some(left)) => *left -= 1,
            _ => {}
        }
        let pid = self.pid.map(|pid| format!("\t\"PID\" = {pid};\n"));
        format!(
            "{{\n\t\"Label\" = \"{LABEL}\";\n\t\"LastExitStatus\" = {};\n{}}};\n",
            self.wait_status,
            pid.unwrap_or_default()
        )
    }

    fn answer(&mut self, path: &str) -> (u16, String) {
        match path {
            "/health" => {
                self.health_questions += 1;
                if self.is_ready() {
                    (200, r#"{"status":"ok"}"#.to_owned())
                } else {
                    let error = r#"{"error":{"code":503,"message":"Loading model"}}"#;
                    (503, error.to_owned())
                }
            }
            "/v1/models" if self.is_ready() => (
                200,
                format!(r#"{{"object":"list","data":[{{"id":"{}"}}]}}"#, self.alias),
            ),
            "/props" if self.is_ready() && self.files.contains_key(&self.key) => (
                200,
                format!(
                    r#"{{"model_path":{:?},"build_info":"b9000-test","default_generation_settings":{{"n_ctx":{}}}}}"#,
                    self.files[&self.key], self.context
                ),
            ),
            "/slots" if self.is_ready() && self.busy.is_some() => {
                let left = self.busy.unwrap_or(0);
                self.busy = Some(left.saturating_sub(1));
                let is_processing = left > 0;
                (
                    200,
                    format!(r#"[{{"id":0,"n_ctx":65536,"is_processing":{is_processing}}}]"#),
                )
            }
            _ => (404, String::new()),
        }
    }
}

/// `+` for something that is loaded from now on, `-` for something that is gone.
pub fn write(journal: &Journal, line: String) {
    let mut journal = journal.lock().unwrap_or_else(PoisonError::into_inner);
    journal.push(line);
}

fn is_target(target: &str) -> bool {
    target.starts_with("gui/") && target.ends_with(&format!("/{LABEL}"))
}

pub struct FakeLaunchd {
    pub launchctl: PathBuf,
    pub port: u16,
    world: Arc<Mutex<World>>,
    _control: Server,
}

impl FakeLaunchd {
    /// Writes the LaunchAgent and the script below `home`. `serve` is the path of the
    /// `llama-serve` script, which does not have to exist.
    pub fn install(home: &Path, serve: &Path, launch_agents: &Path, selected: &Path) -> Self {
        let log = home.join("Library/Logs/llama-serve.log");
        fs::create_dir_all(launch_agents).unwrap();
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
             <key>Label</key><string>{LABEL}</string>\
             <key>ProgramArguments</key><array><string>{}</string></array>\
             <key>StandardErrorPath</key><string>{}</string>\
             <key>ThrottleInterval</key><integer>0</integer></dict></plist>\n",
            serve.display(),
            log.display()
        );
        fs::write(launch_agents.join("server.plist"), plist).unwrap();

        let port = free_port();
        let world = Arc::new(Mutex::new(World {
            run: Run::Loads(2),
            end: End::Clean,
            aliases: HashMap::new(),
            files: HashMap::new(),
            talk: None,
            busy: Some(0),
            context: 65_536,
            loaded: true,
            pid: None,
            wait_status: 0,
            calls: Vec::new(),
            starts: 0,
            events: Vec::new(),
            journal: Journal::default(),
            questions: 0,
            health_questions: 0,
            restart_in: None,
            key: String::new(),
            alias: String::new(),
            port,
            server: None,
            ended: Vec::new(),
            selected: selected.to_owned(),
            log,
        }));

        let for_control = Arc::clone(&world);
        let control = Server::start(listen(0), move |_, body| {
            let arguments: Vec<&str> = body.split(' ').collect();
            let (code, output) = lock(&for_control).launchctl(&arguments);
            sync_port(&for_control);
            (200, format!("{code}\n{output}"))
        });
        let launchctl = home.join("fake-launchctl");
        let script = format!(
            "#!/bin/sh\n/usr/bin/curl -q -s --noproxy '*' --max-time 20 --data-binary \"$*\" \
             http://127.0.0.1:{}/ | {{ read -r code; cat; exit \"$code\"; }}\n",
            control.port
        );
        fs::write(&launchctl, script).unwrap();
        fs::set_permissions(&launchctl, PermissionsExt::from_mode(0o755)).unwrap();
        Self {
            launchctl,
            port,
            world,
            _control: control,
        }
    }

    /// Sets the time that launchd leaves between two starts. Only has an effect before the first
    /// look at the server, because the plist is read once.
    pub fn throttle(&self, launch_agents: &Path, seconds: u32) {
        let file = launch_agents.join("server.plist");
        let plist = fs::read_to_string(&file).unwrap();
        let (old, new) = ("<integer>0<", format!("<integer>{seconds}<"));
        assert!(plist.contains(old));
        fs::write(&file, plist.replace(old, &new)).unwrap();
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        lock(&self.world)
    }

    /// Changes the world like a program outside the app.
    pub fn outside(&self, change: impl FnOnce(&mut World)) {
        change(&mut self.world());
        sync_port(&self.world);
    }

    /// Another program on the port of the server, until the result is dropped
    pub fn other_program(&self) -> Server {
        Server::start(listen(self.port), |_, _| (404, "something else".to_owned()))
    }
}

fn lock(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A server that runs listens on the port, a stopped one does not.
fn sync_port(world: &Arc<Mutex<World>>) {
    let ended = std::mem::take(&mut lock(world).ended);
    close(ended, |_| lock(world).server.is_some());
    let mut guard = lock(world);
    if guard.pid.is_some() && guard.server.is_none() {
        // Another program can already be there.
        if let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, guard.port)) {
            let world = Arc::downgrade(world);
            let for_talk = world.clone();
            let answer = move |path: &str, _: &str| match world.upgrade() {
                Some(world) => lock(&world).answer(path),
                None => (500, String::new()),
            };
            let talk = move || lock(&*for_talk.upgrade()?).talk.clone();
            guard.server = Some(Server::with_talk(listener, answer, talk));
        }
    }
}

/// A port that macOS never gives to a program that asks for any free one, because the server of
/// a test is closed most of the time.
pub fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    // Test runs that start together have ids next to each other, and need more than 100 ports each.
    // This way, there are at least 1,500 between any nine of them.
    let first = (std::process::id() * 37 % 200) as u16 * 100;
    loop {
        let offset = NEXT.fetch_add(1, Ordering::Relaxed);
        let port = 20_000 + first + offset;
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return port;
        }
    }
}

/// Tries it for a while: a program that another test starts while `free_port` looks at the port can
/// have a copy of it for some milliseconds.
pub fn listen(port: u16) -> TcpListener {
    for _ in 0..500 {
        if let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            return listener;
        }
        thread::sleep(Duration::from_millis(10));
    }
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap()
}

/// Ends servers and waits until nothing listens on their ports any more. A program that another test
/// has started at the wrong moment has a copy of the port until it ends, and then a program that is
/// closed would still seem to be there. `is_back` says whether there is a new server on this port.
pub fn close(servers: Vec<Server>, is_back: impl Fn(u16) -> bool) {
    for server in servers {
        let port = server.port;
        drop(server);
        for _ in 0..2_000 {
            if is_back(port) || TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

/// A tiny web server. Dropping it closes the port and all connections.
pub struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Connections that a [`Talk`] has taken over
    open: Arc<Mutex<Vec<TcpStream>>>,
}

impl Server {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn start(
        listener: TcpListener,
        answer: impl Fn(&str, &str) -> (u16, String) + Send + 'static,
    ) -> Self {
        Self::with_talk(listener, answer, || None)
    }

    /// `talk` gets the questions to the model, if there is one. All others go to `answer`.
    pub fn with_talk(
        listener: TcpListener,
        answer: impl Fn(&str, &str) -> (u16, String) + Send + 'static,
        talk: impl Fn() -> Option<Talk> + Send + 'static,
    ) -> Self {
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let open = Arc::new(Mutex::new(Vec::new()));
        let taken = Arc::clone(&open);
        let thread = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    // A client that has given up is no problem of the test.
                    Ok((stream, _)) => drop(reply(stream, &answer, &talk, &taken)),
                    Err(_) => thread::sleep(Duration::from_millis(1)),
                }
            }
        });
        Self {
            port,
            stop,
            thread: Some(thread),
            open,
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // Waits until the port is closed.
            let _ = thread.join();
        }
        for stream in self
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
        {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

fn reply(
    mut stream: TcpStream,
    answer: &impl Fn(&str, &str) -> (u16, String),
    talk: &impl Fn() -> Option<Talk>,
    taken: &Mutex<Vec<TcpStream>>,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    // Only somebody who looks whether anything listens, see `close`
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
    let mut length = 0;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        if header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let body = String::from_utf8_lossy(&body).into_owned();
    if path.ends_with("/chat/completions")
        && let Some(talk) = talk()
    {
        let mut taken = taken.lock().unwrap_or_else(PoisonError::into_inner);
        taken.push(stream.try_clone()?);
        thread::spawn(move || talk(&path, &body, stream));
        return Ok(());
    }
    let (code, text) = answer(&path, &body);
    write!(
        stream,
        "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    )
}
