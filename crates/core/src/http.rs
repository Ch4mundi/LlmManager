//! Questions to servers on this Mac. Nothing here ever leaves it. The only module that reaches the
//! internet is [`crate::hugging_face`].

use std::io;
use std::net::Ipv4Addr;
use std::time::Duration;

use reqwest::ClientBuilder;
use serde_json::Value;

const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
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
    ask(port, path, None, TIMEOUT)
}

/// The same with something to work on, which may take as long as `timeout`.
pub fn post(port: u16, path: &str, body: &Value, timeout: Duration) -> io::Result<Answer> {
    ask(port, path, Some(body), timeout)
}

fn ask(port: u16, path: &str, body: Option<&Value>, timeout: Duration) -> io::Result<Answer> {
    // One short runtime for each question: a shared one could not be dropped safely inside of
    // the runtime of the app.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let url = format!("http://{}:{port}{path}", Ipv4Addr::LOCALHOST);
    runtime.block_on(send(url, body, timeout))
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

async fn send(url: String, body: Option<&Value>, timeout: Duration) -> io::Result<Answer> {
    let client = client()
        // A proxy would send the question away from this Mac, and so would a redirection.
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(timeout)
        .build()
        .map_err(io::Error::other)?;
    let request = match body {
        Some(body) => client.post(url).json(body),
        None => client.get(url),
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
