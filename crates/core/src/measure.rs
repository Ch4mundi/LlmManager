//! Sends one prompt of a chosen length to the llama-server that is running, to see what a model
//! needs while it works.
//!
//! Never starts or loads anything: without a running model, it refuses.

use std::io;
use std::time::Duration;

use serde_json::{Value, json};

use crate::http::{self, Answer};

/// Enough for the longest prompt of a slow model on this Mac
const TIMEOUT: Duration = Duration::from_secs(30 * 60);
const SHORT: Duration = Duration::from_secs(60);

/// What llama-server says about its own work
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Speed {
    pub prompt_tokens: u64,
    pub prompt_per_second: f64,
    pub answer_tokens: u64,
    pub answer_per_second: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum PromptError {
    #[error("no model is running on port {0}; start one first")]
    NotRunning(u16),
    #[error("the model is not ready yet")]
    NotReady,
    #[error("the prompt needs at least one token")]
    Empty,
    #[error("the server does not answer in time")]
    Silent,
    #[error("the server refuses the prompt ({code}): {message}")]
    Refused { code: u16, message: String },
    #[error("the server gives an unknown answer: {0}")]
    Unclear(&'static str),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Sends `tokens` tokens and lets the model answer with `answer` tokens. Waits for the answer.
pub fn prompt(port: u16, tokens: usize, answer: usize) -> Result<Speed, PromptError> {
    if tokens == 0 {
        return Err(PromptError::Empty);
    }
    match http::get(port, "/health")? {
        Answer::Status { code: 200, .. } => {}
        Answer::Status { code: 503, .. } => return Err(PromptError::NotReady),
        _ => return Err(PromptError::NotRunning(port)),
    }

    let text = json!({ "content": text_for(tokens) });
    let found = answer_to(http::post(port, "/tokenize", &text, SHORT)?)?;
    let found = found["tokens"].as_array();
    let found = found.ok_or(PromptError::Unclear("no tokens"))?;
    let exact = found
        .get(..tokens)
        .ok_or(PromptError::Unclear("fewer tokens than words"))?;

    let request = json!({
        "prompt": exact,
        "n_predict": answer,
        // Else a repeated measurement would only measure the memory of the server.
        "cache_prompt": false,
        "ignore_eos": true,
        "temperature": 0,
        "stream": false,
    });
    let result = answer_to(http::post(port, "/completion", &request, TIMEOUT)?)?;
    speed(&result["timings"]).ok_or(PromptError::Unclear("no timings"))
}

/// Different sentences, because a model could guess the end of a repeated one, and every word is at
/// least one token.
fn text_for(tokens: usize) -> String {
    const WORDS: [&str; 8] = [
        "river", "copper", "window", "seven", "garden", "signal", "paper", "winter",
    ];
    let words = (0..tokens).map(|at| WORDS[(at * at / 3 + at) % WORDS.len()]);
    words.collect::<Vec<_>>().join(" ")
}

fn answer_to(answer: Answer) -> Result<Value, PromptError> {
    match answer {
        Answer::Status { code: 200, body } => Ok(body),
        Answer::Status { code, body } => Err(PromptError::Refused {
            code,
            message: match body["error"]["message"].as_str() {
                Some(message) => message.to_owned(),
                None => body.to_string(),
            },
        }),
        Answer::Closed | Answer::Silent => Err(PromptError::Silent),
    }
}

fn speed(timings: &Value) -> Option<Speed> {
    Some(Speed {
        prompt_tokens: timings["prompt_n"].as_u64()?,
        prompt_per_second: timings["prompt_per_second"].as_f64()?,
        answer_tokens: timings["predicted_n"].as_u64()?,
        answer_per_second: timings["predicted_per_second"].as_f64()?,
    })
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::{Arc, Mutex};
    use std::thread;

    use super::*;

    type Asked = Arc<Mutex<Vec<(String, Value)>>>;

    /// Answers like llama-server: one token for each word.
    fn server(health: u16, completion: (u16, Value)) -> (u16, Asked) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Asked::default();
        let journal = asked.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut length) = (String::new(), 0);
                reader.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let line = line.trim().to_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("content-length: ") {
                        length = value.parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap_or_default();
                let path = first.split(' ').nth(1).unwrap().to_owned();
                let (code, answer) = match path.as_str() {
                    "/health" => (health, json!({})),
                    "/tokenize" => {
                        let words = body["content"].as_str().unwrap().split(' ');
                        (
                            200,
                            json!({ "tokens": words.map(str::len).collect::<Vec<_>>() }),
                        )
                    }
                    "/completion" => completion.clone(),
                    other => panic!("{other}"),
                };
                journal.lock().unwrap().push((path, body));
                let text = answer.to_string();
                let length = text.len();
                write!(
                    stream,
                    "HTTP/1.1 {code} X\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{text}"
                )
                .unwrap();
            }
        });
        (port, asked)
    }

    fn paths(asked: &Asked) -> Vec<String> {
        let asked = asked.lock().unwrap();
        asked.iter().map(|(path, _)| path.clone()).collect()
    }

    #[test]
    fn sends_exactly_as_many_tokens_as_wanted() {
        let timings = json!({"timings": {
            "prompt_n": 1500, "prompt_per_second": 512.5,
            "predicted_n": 64, "predicted_per_second": 21.0
        }});
        let (port, asked) = server(200, (200, timings));
        let speed = prompt(port, 1500, 64).unwrap();
        assert_eq!((speed.prompt_tokens, speed.answer_tokens), (1500, 64));
        assert_eq!(speed.prompt_per_second, 512.5);
        assert_eq!(speed.answer_per_second, 21.0);
        assert_eq!(paths(&asked), ["/health", "/tokenize", "/completion"]);
        let asked = asked.lock().unwrap();
        let request = &asked[2].1;
        assert_eq!(request["prompt"].as_array().unwrap().len(), 1500);
        assert_eq!(request["n_predict"], 64);
        assert_eq!(request["cache_prompt"], false);
    }

    #[test]
    fn refuses_without_a_running_model() {
        let unused = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = unused.local_addr().unwrap().port();
        drop(unused);
        assert!(matches!(prompt(port, 10, 1), Err(PromptError::NotRunning(p)) if p == port));
        assert!(matches!(prompt(port, 0, 1), Err(PromptError::Empty)));

        let (port, asked) = server(503, (200, json!({})));
        assert!(matches!(prompt(port, 10, 1), Err(PromptError::NotReady)));
        assert_eq!(paths(&asked), ["/health"]);
    }

    #[test]
    fn says_what_the_server_does_not_like() {
        let error = json!({"error": {"code": 400, "message": "exceeds the context"}});
        let (port, _) = server(200, (400, error));
        let error = prompt(port, 10, 1).unwrap_err().to_string();
        assert_eq!(
            error,
            "the server refuses the prompt (400): exceeds the context"
        );
        let (port, _) = server(200, (200, json!({"content": "x"})));
        assert!(matches!(prompt(port, 10, 1), Err(PromptError::Unclear(_))));
    }
}
