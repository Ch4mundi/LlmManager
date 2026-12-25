//! Stands in for Hugging Face, so no test needs the internet: a web server on a free port that can
//! also give the answers that nobody wants. It only uses the standard library.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

#[derive(Clone)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    /// What the answer says about its length, if that is not true
    pub length: Option<u64>,
    /// The connection stays open after the body, but nothing more comes.
    pub hangs: bool,
    /// So many bytes at once, with a break after them
    pub pace: Option<(usize, Duration)>,
}

impl Reply {
    pub fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            body: body.into(),
            ..Self::status(200)
        }
    }

    pub fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
            length: None,
            hangs: false,
            pace: None,
        }
    }

    pub fn redirect(address: impl Into<String>) -> Self {
        Self::status(302).with("Location", address)
    }

    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

pub struct FakeHuggingFace {
    address: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeHuggingFace {
    /// `answer` gets the path with everything behind it. The server runs until the tests end.
    pub fn start(answer: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        Self::with_headers(move |request| answer(&path(request)))
    }

    /// `answer` gets the whole request.
    pub fn with_headers(answer: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (answer, seen) = (Arc::new(answer), Arc::clone(&requests));
        thread::spawn(move || {
            for stream in listener.incoming() {
                let (answer, seen) = (Arc::clone(&answer), Arc::clone(&seen));
                // A client that has read enough is no problem of the test.
                thread::spawn(move || drop(reply(stream.unwrap(), &*answer, &seen)));
            }
        });
        Self { address, requests }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// Everything that the client has sent, one text for each request
    pub fn requests(&self) -> Vec<String> {
        lock(&self.requests).clone()
    }

    /// The paths of all requests so far, with everything behind them
    pub fn paths(&self) -> Vec<String> {
        self.requests().iter().map(|text| path(text)).collect()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// From `GET /path HTTP/1.1`
fn path(request: &str) -> String {
    request.split(' ').nth(1).unwrap_or_default().to_owned()
}

fn reply(
    mut stream: TcpStream,
    answer: &impl Fn(&str) -> Reply,
    requests: &Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let mut request = String::new();
    let mut reader = BufReader::new(stream.try_clone()?);
    while !request.ends_with("\r\n\r\n") {
        if reader.read_line(&mut request)? == 0 {
            return Ok(());
        }
    }
    let reply = answer(&request);
    lock(requests).push(request);

    let length = reply.length.unwrap_or(reply.body.len() as u64);
    write!(
        stream,
        "HTTP/1.1 {} X\r\nContent-Length: {length}\r\nConnection: close\r\n",
        reply.status
    )?;
    for (name, value) in &reply.headers {
        write!(stream, "{name}: {value}\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    let (piece, pause) = reply.pace.unwrap_or((usize::MAX, Duration::ZERO));
    for piece in reply.body.chunks(piece) {
        stream.write_all(piece)?;
        thread::sleep(pause);
    }
    stream.flush()?;
    if reply.hangs {
        // Until the client gives up
        reader.read_line(&mut String::new())?;
    }
    Ok(())
}
