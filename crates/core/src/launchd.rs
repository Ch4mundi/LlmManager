//! Services of launchd: the LaunchAgent that runs `llama-serve`, its process, and signals to it, and
//! the service that the app itself writes for Splash.
//!
//! The label of the first one contains the name of the user, so it is never written in the code but
//! read from the plist file. All functions start programs, so they must not run where the window is drawn.

use std::io::{self, Read};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};
use std::{fs, thread};

use serde::Deserialize;

use crate::paths::Paths;

const PLUTIL: &str = "/usr/bin/plutil";
const PS: &str = "/bin/ps";
/// For programs that only read something
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// launchd may wait until `ThrottleInterval` is over before it starts a service again.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// What launchd uses if a plist has no `ThrottleInterval`
const DEFAULT_THROTTLE_SECONDS: u64 = 10;
/// `launchctl list` ends with this code if launchd does not know the label.
const UNKNOWN_SERVICE: i32 = 113;

#[derive(Debug, thiserror::Error)]
pub enum LaunchdError {
    #[error("no LaunchAgent in {} runs {}", folder.display(), program.display())]
    NoAgent { folder: PathBuf, program: PathBuf },
    #[error("launchd has not loaded the LaunchAgent {}", .0.display())]
    NotLoaded(PathBuf),
    #[error("{program}: {source}")]
    Run { program: String, source: io::Error },
    #[error("{command} failed: {message}")]
    Failed { command: String, message: String },
}

/// What the plist file says about the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub plist: PathBuf,
    pub label: String,
    /// Where the output of the server goes
    pub log: Option<PathBuf>,
    /// launchd starts the service again only when this much time has passed since the last start,
    /// after a crash as well as for `launchctl kickstart`.
    pub restart_delay: Duration,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Plist {
    label: String,
    #[serde(default)]
    program_arguments: Vec<String>,
    standard_error_path: Option<PathBuf>,
    throttle_interval: Option<u64>,
}

impl Agent {
    /// The agent that has `llama-serve` among its program arguments.
    pub fn find(paths: &Paths) -> Result<Self, LaunchdError> {
        let program = paths.llama_serve();
        let mut files: Vec<PathBuf> = fs::read_dir(&paths.launch_agents)
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "plist")
            })
            .collect();
        files.sort();
        files
            .iter()
            .find_map(|file| Self::read(file, &program))
            .ok_or_else(|| LaunchdError::NoAgent {
                folder: paths.launch_agents.clone(),
                program,
            })
    }

    /// `None` for everything that is not the agent, also for files that cannot be read: they
    /// belong to other programs.
    fn read(file: &Path, program: &Path) -> Option<Self> {
        let mut command = Command::new(PLUTIL);
        command
            .args(["-convert", "json", "-o", "-", "--"])
            .arg(file);
        let output = run(&mut command, READ_TIMEOUT).ok()?;
        let plist: Plist = serde_json::from_slice(&output.stdout).ok()?;
        plist
            .program_arguments
            .iter()
            .any(|argument| Path::new(argument) == program)
            .then(|| Self {
                plist: file.to_owned(),
                label: plist.label,
                log: plist.standard_error_path,
                restart_delay: Duration::from_secs(
                    plist.throttle_interval.unwrap_or(DEFAULT_THROTTLE_SECONDS),
                ),
            })
    }

    fn target(&self) -> String {
        format!("{}/{}", domain(), self.label)
    }
}

/// Where launchd keeps the services of the user who is logged in
fn domain() -> String {
    format!("gui/{}", rustix::process::getuid().as_raw())
}

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal(i32),
}

impl Exit {
    fn from_wait_status(status: i32) -> Self {
        let status = ExitStatus::from_raw(status);
        match status.signal() {
            Some(signal) => Self::Signal(signal),
            None => Self::Code(status.code().unwrap_or_default()),
        }
    }

    /// Whether launchd starts the service again. The manual says "a signal which is typically
    /// associated with a crash (SIGILL, SIGSEGV, etc.)".
    pub fn is_crash(self) -> bool {
        // SIGILL, SIGTRAP, SIGABRT, SIGEMT, SIGFPE, SIGBUS, SIGSEGV, SIGSYS
        matches!(self, Self::Signal(4 | 5 | 6 | 7 | 8 | 10 | 11 | 12))
    }
}

/// What launchd says about the service right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Service {
    pub pid: Option<u32>,
    /// `None` if the service has not run since the user logged in
    pub last_exit: Option<Exit>,
}

impl Service {
    /// Reads `"PID" = 123;` and `"LastExitStatus" = 256;` from the output of `launchctl list`.
    fn parse(text: &str) -> Self {
        let number = |name: &str| -> Option<i64> {
            text.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key.trim().trim_matches('"') == name)
                    .then(|| value.trim().trim_end_matches(';').parse().ok())
                    .flatten()
            })
        };
        Self {
            pid: number("PID").and_then(|pid| u32::try_from(pid).ok()),
            last_exit: number("LastExitStatus")
                .and_then(|status| i32::try_from(status).ok())
                .map(Exit::from_wait_status),
        }
    }

    pub fn has_crashed(&self) -> bool {
        self.last_exit.is_some_and(Exit::is_crash)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Terminate,
    Kill,
}

/// Access to launchd through `launchctl`. The program is a parameter, so tests can never reach
/// the real services by accident.
#[derive(Debug, Clone)]
pub struct Launchctl {
    program: PathBuf,
}

impl Launchctl {
    pub fn new(program: PathBuf) -> Self {
        #[cfg(test)]
        assert!(!program.starts_with("/bin"), "tests need a fake launchctl");
        Self { program }
    }

    pub fn service(&self, agent: &Agent) -> Result<Service, LaunchdError> {
        let output = self.output(&["list", &agent.label], READ_TIMEOUT)?;
        if output.status.code() == Some(UNKNOWN_SERVICE) {
            return Err(LaunchdError::NotLoaded(agent.plist.clone()));
        }
        succeeded("launchctl list", &output)?;
        Ok(Service::parse(&String::from_utf8_lossy(&output.stdout)))
    }

    /// Starts the service. Does nothing if it already runs.
    ///
    /// Waits as long as launchd refuses to start it again, see [`Agent::restart_delay`]. Without
    /// `-k`, because with it launchd waits twice as long for a service that is already stopped.
    pub fn start(&self, agent: &Agent) -> Result<(), LaunchdError> {
        let output = self.output(&["kickstart", &agent.target()], START_TIMEOUT)?;
        succeeded("launchctl kickstart", &output)
    }

    /// Makes a service known to launchd, which starts it at once if the plist says so. It must not be
    /// known yet.
    pub fn bootstrap(&self, agent: &Agent) -> Result<(), LaunchdError> {
        let mut command = Command::new(&self.program);
        command.args(["bootstrap", &domain()]).arg(&agent.plist);
        succeeded("launchctl bootstrap", &run(&mut command, READ_TIMEOUT)?)
    }

    /// Ends a service and makes launchd forget it. Does not wait until the process is gone.
    pub fn bootout(&self, agent: &Agent) -> Result<(), LaunchdError> {
        let output = self.output(&["bootout", &agent.target()], READ_TIMEOUT)?;
        succeeded("launchctl bootout", &output)
    }

    pub fn signal(&self, agent: &Agent, signal: Signal) -> Result<(), LaunchdError> {
        let name = match signal {
            Signal::Terminate => "SIGTERM",
            Signal::Kill => "SIGKILL",
        };
        let output = self.output(&["kill", name, &agent.target()], READ_TIMEOUT)?;
        succeeded("launchctl kill", &output)
    }

    fn output(&self, arguments: &[&str], timeout: Duration) -> Result<Output, LaunchdError> {
        run(Command::new(&self.program).args(arguments), timeout)
    }
}

/// How long a process has been running. `None` if there is no such process.
pub fn running_for(pid: u32) -> Option<Duration> {
    let mut command = Command::new(PS);
    command.args(["-o", "etime=", "-p", &pid.to_string()]);
    let output = run(&mut command, READ_TIMEOUT).ok()?;
    parse_elapsed(String::from_utf8_lossy(&output.stdout).trim())
}

/// `[[days-]hours:]minutes:seconds`
fn parse_elapsed(text: &str) -> Option<Duration> {
    let (days, time) = match text.split_once('-') {
        Some((days, time)) => (days.parse::<u64>().ok()?, time),
        None => (0, text),
    };
    let mut seconds = 0;
    for part in time.split(':') {
        seconds = seconds * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(days * 86_400 + seconds))
}

fn succeeded(command: &str, output: &Output) -> Result<(), LaunchdError> {
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr);
    Err(LaunchdError::Failed {
        command: command.to_owned(),
        message: match message.trim() {
            "" => output.status.to_string(),
            message => message.to_owned(),
        },
    })
}

/// Runs a program that prints little, and stops it if it takes too long.
fn run(command: &mut Command, timeout: Duration) -> Result<Output, LaunchdError> {
    let program = command.get_program().to_string_lossy().into_owned();
    let failed = |source| LaunchdError::Run {
        program: program.clone(),
        source,
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let deadline = Instant::now() + timeout;
    let mut pause = Duration::from_millis(1);
    let status = loop {
        match child.try_wait().map_err(failed)? {
            Some(status) => break status,
            None if Instant::now() < deadline => {
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            None => {
                // Fails only if the program has ended in the meantime.
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed(io::Error::from(io::ErrorKind::TimedOut)));
            }
        }
    };
    let mut output = Output {
        status,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    if let Some(mut stdout) = child.stdout.take() {
        stdout.read_to_end(&mut output.stdout).map_err(failed)?;
    }
    if let Some(mut stderr) = child.stderr.take() {
        stderr.read_to_end(&mut output.stderr).map_err(failed)?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As `launchctl list <label>` prints it, with an invented label
    const RUNNING: &str = r#"{
	"StandardOutPath" = "/tmp/llama-serve.log";
	"LimitLoadToSessionType" = "Aqua";
	"Label" = "org.example.llama-serve";
	"OnDemand" = true;
	"LastExitStatus" = 15;
	"PID" = 4711;
	"Program" = "/tmp/PID = 5";
	"ProgramArguments" = (
		"/tmp/llama-serve";
	);
};
"#;

    fn status(status: &str) -> Service {
        Service::parse(&format!("{{\n\t\"LastExitStatus\" = {status};\n}};\n"))
    }

    #[test]
    fn output_of_launchctl() {
        let service = Service::parse(RUNNING);
        assert_eq!(service.pid, Some(4711));
        assert_eq!(service.last_exit, Some(Exit::Signal(15)));
        assert!(!service.has_crashed());

        assert_eq!(status("0").last_exit, Some(Exit::Code(0)));
        assert_eq!(status("256").last_exit, Some(Exit::Code(1)));
        assert_eq!(status("9").last_exit, Some(Exit::Signal(9)));
        assert!(status("6").has_crashed() && status("11").has_crashed());
        // With a core dump
        assert!(status("134").has_crashed());
        for calm in ["0", "256", "9", "15"] {
            assert!(!status(calm).has_crashed(), "{calm}");
        }
        assert_eq!(Service::parse("something new"), Service::default());
    }

    #[test]
    fn elapsed_time_of_a_process() {
        let seconds = |text| parse_elapsed(text).map(|time| time.as_secs());
        assert_eq!(seconds("00:07"), Some(7));
        assert_eq!(seconds("12:34"), Some(754));
        assert_eq!(seconds("01:02:03"), Some(3_723));
        assert_eq!(seconds("2-00:00:01"), Some(172_801));
        assert_eq!(seconds(""), None);
        assert!(running_for(std::process::id()).is_some());
        assert_eq!(running_for(u32::MAX), None);
    }

    fn plist(label: &str, arguments: &[&Path], more: &str) -> String {
        let arguments: String = arguments
            .iter()
            .map(|argument| format!("<string>{}</string>", argument.display()))
            .collect();
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
             <key>Label</key><string>{label}</string>\
             <key>ProgramArguments</key><array>{arguments}</array>{more}</dict></plist>\n"
        )
    }

    #[test]
    fn the_agent_is_found_by_its_program() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        assert!(matches!(
            Agent::find(&paths),
            Err(LaunchdError::NoAgent { .. })
        ));

        fs::create_dir_all(&paths.launch_agents).unwrap();
        let serve = paths.llama_serve();
        let write = |name: &str, content: String| {
            fs::write(paths.launch_agents.join(name), content).unwrap();
        };
        // The label says "llama-serve", but the program is another one.
        write(
            "a.plist",
            plist("org.example.llama-serve", &[Path::new("/bin/ls")], ""),
        );
        write("b.plist", "damaged".to_owned());
        write("c.txt", plist("no-plist", &[&serve], ""));
        assert!(Agent::find(&paths).is_err());

        let more = "<key>StandardErrorPath</key><string>/logs/x.log</string>\
                    <key>ThrottleInterval</key><integer>30</integer>";
        write("d.plist", plist("org.example.other-name", &[&serve], more));
        let agent = Agent::find(&paths).unwrap();
        assert_eq!(agent.label, "org.example.other-name");
        assert_eq!(agent.log.as_deref(), Some(Path::new("/logs/x.log")));
        assert_eq!(agent.restart_delay, Duration::from_secs(30));
        assert!(agent.target().ends_with("/org.example.other-name"));

        // A shell in front of the script, and nothing optional
        write(
            "d.plist",
            plist("org.example.shell", &[Path::new("/bin/zsh"), &serve], ""),
        );
        let agent = Agent::find(&paths).unwrap();
        assert_eq!(
            (agent.label.as_str(), agent.log),
            ("org.example.shell", None)
        );
        assert_eq!(agent.restart_delay, Duration::from_secs(10));
    }

    #[test]
    fn a_program_that_hangs_is_stopped() {
        let start = Instant::now();
        let result = run(
            Command::new("/bin/sleep").arg("20"),
            Duration::from_millis(100),
        );
        assert!(matches!(result, Err(LaunchdError::Run { .. })));
        assert!(start.elapsed() < Duration::from_secs(5));
        let missing = run(&mut Command::new("/no/such/program"), READ_TIMEOUT);
        assert!(
            missing
                .unwrap_err()
                .to_string()
                .contains("/no/such/program")
        );
    }
}
