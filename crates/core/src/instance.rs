//! Only one copy of the app for each home folder, whether it was started from the Finder or in the
//! terminal. A second copy asks the first one to open its window and ends. Only a copy that was opened
//! after the login ends without a word, because nobody has asked for a window then.
//!
//! A lock decides which copy is the first. macOS frees it however the app ends, so a crash never
//! locks the user out. The question goes through a socket next to it, which only the same user may
//! open. "Open your window" is all that can be said there.
//!
//! The first copy greets, and only then the second one asks. So a copy that hangs and goes on after
//! minutes finds no question from before, and does not open its window out of the blue.

use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use std::{fs, thread};

use crate::control::{Lock, lock_file};
use crate::paths::Paths;

/// All have the same length, so everybody knows how much to read.
type Message = [u8; 5];
const GREETING: Message = *b"here\n";
const QUESTION: Message = *b"open\n";
const IS_OPEN: Message = *b"done\n";
const IS_BUSY: Message = *b"busy\n";

/// How long the path of a socket may be on a Mac, without the zero at its end
const LONGEST_SOCKET_PATH: usize = 103;

/// How long the first copy waits for the question after its greeting. Nobody else gets an answer in
/// the meantime.
const QUESTION_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Between two looks while the first copy is starting or ending
    pub poll: Duration,
    /// How long the first copy has time to react
    pub limit: Duration,
    /// How much longer the second copy waits for an answer to its question. So the first one has
    /// always given up before, and never opens its window after the second one has complained.
    pub grace: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(50),
            limit: Duration::from_secs(5),
            grace: Duration::from_secs(2),
        }
    }
}

/// Why this copy was started
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    /// Somebody wants to see the app.
    Window,
    /// The app only has to be there.
    Presence,
}

pub enum Start {
    /// There is no other copy.
    First(First),
    /// There is one, and it was left alone.
    AlreadyThere,
    /// The first copy has opened its window.
    Opened,
    /// The first copy is there but does not react.
    Silent,
}

/// Decides whether this copy may go on. Has to come before everything else that the app does.
///
/// Waits for a copy that is just starting, and takes the place of one that is just ending.
pub fn start(paths: &Paths, wish: Wish, timing: Timing) -> io::Result<Start> {
    let until = Instant::now() + timing.limit;
    loop {
        if let Some(lock) = lock_file(&paths.instance_lock())? {
            return Ok(Start::First(First {
                socket: paths.instance_socket(),
                timing,
                _lock: lock,
            }));
        }
        if wish == Wish::Presence {
            return Ok(Start::AlreadyThere);
        }
        match ask(&paths.instance_socket(), timing, until) {
            Ok(IS_OPEN) => return Ok(Start::Opened),
            Ok(_) => return Ok(Start::Silent),
            // It does not listen yet or any more, or it hangs.
            Err(_) if Instant::now() < until => thread::sleep(timing.poll),
            Err(_) => return Ok(Start::Silent),
        }
    }
}

fn ask(socket: &Path, timing: Timing, until: Instant) -> io::Result<Message> {
    let mut stream = with_short_path(socket, |path| UnixStream::connect(path))?;
    if receive(&mut stream, until)? != GREETING {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.write_all(&QUESTION)?;
    receive(&mut stream, Instant::now() + timing.limit + timing.grace)
}

fn receive(stream: &mut UnixStream, until: Instant) -> io::Result<Message> {
    let mut message = Message::default();
    let mut length = 0;
    while length < message.len() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match stream.set_read_timeout(Some(left)) {
            // macOS says this if the other side has already gone. What it has said before is still
            // there, and reading does not wait any more.
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {}
            result => result?,
        }
        match stream.read(&mut message[length..])? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            more => length += more,
        }
    }
    Ok(message)
}

/// The only copy of the app, as long as this exists
pub struct First {
    socket: PathBuf,
    timing: Timing,
    _lock: Lock,
}

impl First {
    /// From now on, a second copy gets an answer. `on_request` is called on a thread of its own and
    /// must not wait for anything.
    pub fn listen(&self, on_request: impl Fn(Request) + Send + 'static) -> io::Result<()> {
        let socket = &self.socket;
        // Left over from the copy before. Only this one has the lock, so nobody listens there.
        match fs::remove_file(socket) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = with_short_path(socket, |path| UnixListener::bind(path))?;
        fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;

        let timing = self.timing;
        let listen = move || {
            for stream in listener.incoming() {
                match stream {
                    // An error here only means that the other copy has gone.
                    Ok(stream) => drop(answer(stream, timing, &on_request)),
                    // For example, too many files are open. This may be over soon.
                    Err(_) => thread::sleep(timing.limit),
                }
            }
        };
        let thread = thread::Builder::new().name("second copies".to_owned());
        thread.spawn(listen).map(drop)
    }
}

fn answer(mut stream: UnixStream, timing: Timing, on_request: &impl Fn(Request)) -> io::Result<()> {
    // Counts from before the greeting, so it is over before the second copy gives up, also if macOS
    // stops this program in the next line.
    let until = Instant::now() + timing.limit;
    stream.set_write_timeout(Some(QUESTION_TIMEOUT))?;
    stream.write_all(&GREETING)?;
    if receive(&mut stream, Instant::now() + QUESTION_TIMEOUT)? != QUESTION {
        return Ok(());
    }
    let is_decided = Arc::new(AtomicBool::new(false));
    let (opened, is_opened) = mpsc::channel();
    on_request(Request {
        until,
        is_decided: Arc::clone(&is_decided),
        opened,
    });
    let left = until.saturating_duration_since(Instant::now());
    let result = is_opened.recv_timeout(left);
    // The window may have been opened in the last moment.
    let was_opened = is_decided.swap(true, Ordering::SeqCst);
    match result {
        _ if was_opened => stream.write_all(&IS_OPEN),
        Err(RecvTimeoutError::Timeout) => stream.write_all(&IS_BUSY),
        // This copy is about to end. Without an answer, the second one tries to take its place.
        _ => Ok(()),
    }
}

/// A second copy of the app waits for the window.
pub struct Request {
    until: Instant,
    is_decided: Arc<AtomicBool>,
    opened: Sender<()>,
}

impl Request {
    /// Whether to open the window now. `false` if it took too long, and the second copy has already
    /// told the user that nothing happens.
    pub fn accept(self) -> bool {
        if Instant::now() >= self.until || self.is_decided.swap(true, Ordering::SeqCst) {
            return false;
        }
        // Nobody waits any more if the second copy was ended. The user wants the window anyway.
        let _ = self.opened.send(());
        true
    }
}

/// Calls `action` with a path to the socket that is short enough for macOS. If the home folder has a
/// very long path, a link in the folder for temporary files leads to it for this moment.
fn with_short_path<T>(path: &Path, action: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    if path.as_os_str().as_bytes().len() <= LONGEST_SOCKET_PATH {
        return action(path);
    }
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let link = format!("llm-manager-{}-{unique}", std::process::id());
    let link = std::env::temp_dir().join(link);
    symlink(folder, &link)?;
    let result = action(&link.join(name));
    let _ = fs::remove_file(&link);
    result
}

#[cfg(test)]
mod tests;
