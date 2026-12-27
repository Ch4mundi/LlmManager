//! Lets Ollama delete one of its models. If it does not run, the app starts a server of its own for
//! this moment. It never opens the Ollama app, and never stops an Ollama that somebody else has started.

use std::io::{self, Read};
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::control::Cancel;
use crate::http::{self, Answer};
use crate::model::Model;
use crate::paths::Paths;

/// The end of what Ollama has written before it failed
const MAX_LOG: usize = 2_000;

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Between two looks at a server that starts or ends
    pub poll: Duration,
    /// Until the own server answers
    pub ready: Duration,
    /// Until a model is deleted, which is only slow on a slow disk
    pub delete: Duration,
    /// After SIGTERM, before SIGKILL
    pub end: Duration,
    /// After that, for the rest of its log
    pub log: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(50),
            ready: Duration::from_secs(20),
            delete: Duration::from_secs(60),
            end: Duration::from_secs(5),
            log: Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OllamaProblem {
    /// With the end of what it has written
    #[error("Ollama could not be started: {0}")]
    NotStarted(String),
    #[error("Ollama has not deleted the model: {0}")]
    Refused(String),
    #[error("Ollama does not answer")]
    Silent,
    /// Ollama says that it is done.
    #[error("the model is still there")]
    StillThere,
}

/// Returns `false` if it was cancelled in time.
pub(super) fn delete(
    paths: &Paths,
    port: u16,
    model: &Model,
    timing: Timing,
    cancel: &Cancel,
) -> Result<bool, OllamaProblem> {
    if is_open(port) {
        ask(port, model, timing)?;
    } else {
        let Some(own) = OwnServer::start(paths, timing, cancel)? else {
            return Ok(false);
        };
        ask(own.port, model, timing)?;
    }
    // Another Ollama could have another folder.
    match manifest(paths, model) {
        Some(manifest) if manifest.exists() => Err(OllamaProblem::StillThere),
        _ => Ok(true),
    }
}

fn ask(port: u16, model: &Model, timing: Timing) -> Result<(), OllamaProblem> {
    let body = json!({ "model": model.name });
    match http::delete(port, "/api/delete", &body, timing.delete) {
        Ok(Answer::Status { code: 200, .. }) => Ok(()),
        Ok(Answer::Status { code, body }) => {
            let message = body["error"].as_str().map(str::to_owned);
            Err(OllamaProblem::Refused(
                message.unwrap_or_else(|| format!("HTTP {code}")),
            ))
        }
        Ok(Answer::Closed | Answer::Silent) => Err(OllamaProblem::Silent),
        Err(error) => Err(OllamaProblem::Refused(error.to_string())),
    }
}

/// The file that makes the data of Ollama a model with this name
fn manifest<'a>(paths: &Paths, model: &'a Model) -> Option<&'a Path> {
    let folder = paths.ollama_models.join("manifests");
    let mut files = model.files.iter().map(|file| file.path.as_path());
    files.find(|file| file.starts_with(&folder))
}

/// Whether the Ollama at this port means the same model by this name. It could have been started with
/// another folder. `None` if it does not say it.
pub(super) fn knows(paths: &Paths, port: u16, model: &Model) -> Option<bool> {
    let Ok(Answer::Status { code: 200, body }) = http::get(port, "/api/tags") else {
        return None;
    };
    let listed = body["models"].as_array()?;
    let is_named = |other: &&Value| other["name"].as_str() == Some(&model.name);
    let Some(listed) = listed.iter().find(is_named) else {
        return Some(false);
    };
    // The checksum of the manifest
    let digest = listed["digest"].as_str()?;
    let content = std::fs::read(manifest(paths, model)?).ok()?;
    let own: String = Sha256::digest(&content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Some(digest.trim_start_matches("sha256:") == own)
}

/// Runs until it is dropped, or until the app ends, however it ends.
struct OwnServer {
    port: u16,
    server: Child,
    /// Waits for the end of the app, because a server without the app would run forever.
    guard: Option<Child>,
    timing: Timing,
}

impl OwnServer {
    /// `None` if it was cancelled.
    fn start(
        paths: &Paths,
        timing: Timing,
        cancel: &Cancel,
    ) -> Result<Option<Self>, OllamaProblem> {
        #[cfg(test)]
        assert!(
            paths.ollama.starts_with(&paths.home),
            "tests need a fake Ollama"
        );
        let failed = |error: io::Error| OllamaProblem::NotStarted(error.to_string());
        let port = free_port().map_err(failed)?;
        let mut server = Command::new(&paths.ollama)
            .arg("serve")
            // No proxy and no setting of the user counts here.
            .env_clear()
            .env("HOME", &paths.home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("OLLAMA_MODELS", &paths.ollama_models)
            .env("OLLAMA_HOST", format!("{}:{port}", Ipv4Addr::LOCALHOST))
            // Else it connects to the internet right after its start.
            .env("OLLAMA_NO_CLOUD", "1")
            // Else it deletes unused files at its start, and nobody has asked the user about them.
            .env("OLLAMA_NOPRUNE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let log = server.stderr.take().map(Log::of);
        let guard = guard(server.id());
        let mut own = Self {
            port,
            server,
            guard: None,
            timing,
        };
        // An error ends the server too.
        own.guard = Some(guard.map_err(failed)?);

        let start = Instant::now();
        while start.elapsed() < timing.ready {
            if cancel.is_cancelled() {
                return Ok(None);
            }
            if own.server.try_wait().map_err(failed)?.is_some() {
                break;
            }
            // Only an Ollama that runs has this page, so nothing else on the port is mistaken for it.
            if let Ok(Answer::Status { code: 200, body }) = http::get(port, "/api/version")
                && body["version"].is_string()
            {
                return Ok(Some(own));
            }
            thread::sleep(timing.poll);
        }
        drop(own);
        let log = log.map(|log| log.end(timing));
        Err(OllamaProblem::NotStarted(log.unwrap_or_default()))
    }
}

impl Drop for OwnServer {
    fn drop(&mut self) {
        // As long as nobody has waited for the server, its number belongs to no other process. So the
        // guard has to be gone before.
        if let Some(mut guard) = self.guard.take() {
            let _ = guard.kill();
            let _ = guard.wait();
        }
        if let Some(pid) = Pid::from_raw(self.server.id() as i32) {
            let _ = kill_process(pid, Signal::TERM);
        }
        let start = Instant::now();
        while start.elapsed() < self.timing.end {
            if !matches!(self.server.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(self.timing.poll);
        }
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

/// A shell that ends the server as soon as this app is gone: macOS closes the pipe then.
fn guard(server: u32) -> io::Result<Child> {
    Command::new("/bin/sh")
        .args(["-c", "read -r line; kill -TERM \"$0\""])
        .arg(server.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// On this Mac only. If another program takes the port in between, Ollama ends with an error.
fn free_port() -> io::Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(listener.local_addr()?.port())
}

/// The end of what a program writes
struct Log {
    text: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
}

impl Log {
    /// Reads as long as there is something, else Ollama would have to wait at some point.
    fn of(mut output: ChildStderr) -> Self {
        let text = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&text);
        let reader = thread::spawn(move || {
            let mut piece = [0; 4096];
            while let Ok(length @ 1..) = output.read(&mut piece) {
                let mut text = shared.lock().unwrap_or_else(PoisonError::into_inner);
                text.extend(&piece[..length]);
                let start = text.len().saturating_sub(MAX_LOG);
                text.drain(..start);
            }
        });
        Self { text, reader }
    }

    /// Usually the end of the program closes its log. But a program that it has started can keep it
    /// open for as long as it likes, so this does not wait for that.
    fn end(self, timing: Timing) -> String {
        let start = Instant::now();
        while !self.reader.is_finished() && start.elapsed() < timing.log {
            thread::sleep(timing.poll);
        }
        let text = self.text.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&text).into_owned()
    }
}

/// Whether the app could start a server of its own
pub(super) fn is_installed(paths: &Paths) -> bool {
    paths.ollama.is_file()
}

/// Whether anything answers at the port, or at least listens there
pub(super) fn is_open(port: u16) -> bool {
    !matches!(http::get(port, "/api/version"), Ok(Answer::Closed))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    /// As if the app was gone from one moment to the next: macOS closes everything it had open.
    #[test]
    fn the_guard_ends_the_server() {
        let mut program = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let mut guard = guard(program.id()).unwrap();
        drop(guard.stdin.take());
        let signal = program.wait().unwrap().signal();
        assert_eq!(signal, Some(Signal::TERM.as_raw()));
        assert!(guard.wait().is_ok());
    }

    #[test]
    fn a_log_that_stays_open_does_not_hold_up_the_app() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::under(home.path());
        let number = home.path().join("number");
        let script = format!(
            "#!/bin/sh\n/bin/sleep 60 &\necho $! > '{}'\necho broken >&2\nexit 1\n",
            number.display()
        );
        fs::create_dir_all(paths.ollama.parent().unwrap()).unwrap();
        fs::write(&paths.ollama, script).unwrap();
        fs::set_permissions(&paths.ollama, PermissionsExt::from_mode(0o755)).unwrap();

        let timing = Timing {
            log: Duration::from_millis(100),
            ..Timing::default()
        };
        let result = OwnServer::start(&paths, timing, &Cancel::default());
        // The program with the open log still runs, so nobody has waited for it.
        let number = fs::read_to_string(number).unwrap().trim().parse().unwrap();
        kill_process(Pid::from_raw(number).unwrap(), Signal::TERM).unwrap();
        let expected = OllamaProblem::NotStarted("broken\n".to_owned());
        assert_eq!(result.err(), Some(expected));
    }
}
