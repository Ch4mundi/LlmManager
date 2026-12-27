//! Questions to servers on this Mac. Nothing here ever leaves it. The only module that reaches the
//! internet is [`crate::hugging_face`].

use std::io;
use std::net::Ipv4Addr;
use std::pin::pin;
use std::time::{Duration, Instant};

use reqwest::{ClientBuilder, Method};
use serde_json::Value;
use tokio::runtime::Runtime;
use tokio::time;

use crate::control::Cancel;

const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
/// How soon a cancellation is noticed while nothing arrives
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// A server that computes on a full Mac may need a moment, but nobody should wait for long.
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Nothing listens on the port.
    Closed,
    /// Something listens, but it does not answer in time or not as a web server.
    Silent,
    Status {
        code: u16,
        /// `Value::Null` if the answer is not JSON
        body: Value,
    },
}

/// Asks `127.0.0.1:<port>`. Waits for the answer, so call it in `spawn_blocking`.
pub fn get(port: u16, path: &str) -> io::Result<Answer> {
    ask(Method::GET, port, path, None, TIMEOUT)
}

/// The same with something to work on, which may take as long as `timeout`.
pub fn post(port: u16, path: &str, body: &Value, timeout: Duration) -> io::Result<Answer> {
    ask(Method::POST, port, path, Some(body), timeout)
}

/// The same for something that is to be deleted.
pub fn delete(port: u16, path: &str, body: &Value, timeout: Duration) -> io::Result<Answer> {
    ask(Method::DELETE, port, path, Some(body), timeout)
}

fn ask(
    method: Method,
    port: u16,
    path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> io::Result<Answer> {
    runtime()?.block_on(send(method, url(port, path), body, timeout))
}

/// One short runtime for each question: a shared one could not be dropped safely inside of the
/// runtime of the app.
fn runtime() -> io::Result<Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn url(port: u16, path: &str) -> String {
    format!("http://{}:{port}{path}", Ipv4Addr::LOCALHOST)
}

/// How an answer in pieces has ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The server has sent everything, or the caller has enough.
    Complete,
    Cancelled,
    /// Nothing listens on the port.
    Closed,
    /// Nothing has arrived for too long.
    Silent,
    /// The connection was lost in the middle.
    Broken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Streamed {
    /// `None` if there was no answer at all
    pub code: Option<u16>,
    pub ended: Ended,
}

/// Like [`post`], but `take` gets every piece as soon as it arrives, with the code of the answer and
/// the time since the question was sent. It says how long the next piece may take, or `None` if it
/// has enough.
///
/// However this ends, the connection is closed afterwards. That is how a server notices that it can
/// stop working.
pub(crate) fn stream(
    port: u16,
    path: &str,
    body: &Value,
    first_wait: Duration,
    cancel: &Cancel,
    mut take: impl FnMut(u16, Duration, &[u8]) -> Option<Duration>,
) -> io::Result<Streamed> {
    let runtime = runtime()?;
    let client = local_client().build().map_err(io::Error::other)?;
    let request = client.post(url(port, path)).json(body).build();
    let request = request.map_err(io::Error::other)?;
    // Everything that this program has to prepare is done before the clock starts. Only opening the
    // connection is not, which takes a fraction of a millisecond on the same Mac.
    let ended = runtime.block_on(async {
        let sent = Instant::now();
        let end = |code, ended| Streamed { code, ended };
        let mut response = match wait(client.execute(request), first_wait, cancel).await {
            Waited::Done(Ok(response)) => response,
            Waited::Done(Err(error)) if error.is_connect() && !error.is_timeout() => {
                return end(None, Ended::Closed);
            }
            Waited::Done(Err(_)) => return end(None, Ended::Broken),
            Waited::Cancelled => return end(None, Ended::Cancelled),
            Waited::TooLong => return end(None, Ended::Silent),
        };
        let code = response.status().as_u16();
        let mut patience = first_wait.saturating_sub(sent.elapsed());
        let ended = loop {
            match wait(response.chunk(), patience, cancel).await {
                Waited::Done(Ok(Some(piece))) => match take(code, sent.elapsed(), &piece) {
                    Some(next) => patience = next,
                    None => break Ended::Complete,
                },
                Waited::Done(Ok(None)) => break Ended::Complete,
                Waited::Done(Err(_)) => break Ended::Broken,
                Waited::Cancelled => break Ended::Cancelled,
                Waited::TooLong => break Ended::Silent,
            }
        };
        end(Some(code), ended)
    });
    // The connection belongs to a task of the runtime.
    drop(runtime);
    Ok(ended)
}

enum Waited<T> {
    Done(T),
    Cancelled,
    TooLong,
}

async fn wait<T>(answer: impl Future<Output = T>, limit: Duration, cancel: &Cancel) -> Waited<T> {
    let start = Instant::now();
    let mut answer = pin!(answer);
    loop {
        if cancel.is_cancelled() {
            return Waited::Cancelled;
        }
        let left = limit.saturating_sub(start.elapsed());
        match time::timeout(LOOK_EVERY.min(left), answer.as_mut()).await {
            Ok(answer) => return Waited::Done(answer),
            Err(_) if start.elapsed() >= limit => return Waited::TooLong,
            Err(_) => {}
        }
    }
}

/// The start of every client. reqwest panics if nobody has chosen the encryption before, also for
/// addresses that need none.
#[expect(
    deprecated,
    reason = "ring cannot protect against future quantum computers, but only public data is loaded"
)]
pub(crate) fn client() -> ClientBuilder {
    // An error only means that it was chosen before.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
}

/// Only for servers on this Mac
fn local_client() -> ClientBuilder {
    client()
        // A proxy would send the question away from this Mac, and so would a redirection.
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
}

async fn send(
    method: Method,
    url: String,
    body: Option<&Value>,
    timeout: Duration,
) -> io::Result<Answer> {
    let client = local_client()
        .timeout(timeout)
        .build()
        .map_err(io::Error::other)?;
    let request = client.request(method, url);
    let request = match body {
        Some(body) => request.json(body),
        None => request,
    };
    match request.send().await {
        Ok(response) => Ok(Answer::Status {
            code: response.status().as_u16(),
            body: response.json().await.unwrap_or_default(),
        }),
        Err(error) if error.is_connect() && !error.is_timeout() => Ok(Answer::Closed),
        Err(_) => Ok(Answer::Silent),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::Instant;

    use super::*;

    /// Gives every client the same answer. `None` never answers.
    fn server(answer: Option<&'static str>) -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let mut kept = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                match answer {
                    Some(answer) => {
                        let _ = stream.read(&mut [0; 1024]);
                        stream.write_all(answer.as_bytes()).unwrap();
                    }
                    None => kept.push(stream),
                }
            }
        });
        port
    }

    #[test]
    fn every_kind_of_answer() {
        let json = server(Some(
            "HTTP/1.1 503 X\r\nContent-Length: 8\r\nConnection: close\r\n\r\n{\"a\": 1}",
        ));
        assert_eq!(
            get(json, "/health").unwrap(),
            Answer::Status {
                code: 503,
                body: serde_json::json!({"a": 1})
            }
        );
        let text = server(Some("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nhello"));
        assert_eq!(
            get(text, "/").unwrap(),
            Answer::Status {
                code: 200,
                body: Value::Null
            }
        );
        let moved = server(Some(
            "HTTP/1.1 302 Found\r\nLocation: http://192.0.2.1/\r\nConnection: close\r\n\r\n",
        ));
        assert!(matches!(
            get(moved, "/").unwrap(),
            Answer::Status { code: 302, .. }
        ));
        let other = server(Some("SSH-2.0-something\r\n"));
        assert_eq!(get(other, "/").unwrap(), Answer::Silent);

        let start = Instant::now();
        assert_eq!(get(server(None), "/").unwrap(), Answer::Silent);
        assert!(start.elapsed() < Duration::from_secs(4));

        let unused = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = unused.local_addr().unwrap().port();
        drop(unused);
        assert_eq!(get(port, "/").unwrap(), Answer::Closed);
    }
}
