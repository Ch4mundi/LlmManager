//! Stands in for a model behind llama-server or LM Studio, so no test needs a real one. It answers in
//! pieces with known pauses, as the two servers write them, and can also do everything that a server
//! should not do.
//!
//! Included with `#[path]` next to `fake_launchd.rs`.

use std::io::{Error, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::fake_launchd::{Server, Talk, listen};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    LlamaServer,
    LmStudio,
}

#[derive(Clone)]
pub enum Step {
    Event(Value),
    Raw(String),
    Wait(Duration),
    /// Something else happens on this Mac.
    Do(Arc<dyn Fn() + Send + Sync>),
    /// Nothing more comes, but the connection stays open until the client closes it.
    Hang,
    /// The connection ends in the middle.
    Break,
}

#[derive(Clone)]
pub struct Script {
    pub code: u16,
    pub steps: Vec<Step>,
}

impl Script {
    pub fn error(code: u16, body: &Value) -> Self {
        Self {
            code,
            steps: vec![Step::Raw(body.to_string())],
        }
    }
}

/// What a model says, in pieces. Each piece counts as one token.
#[derive(Debug, Clone)]
pub struct Say {
    pub thinking: Vec<String>,
    pub text: Vec<String>,
    /// Name and arguments
    pub calls: Vec<(String, String)>,
    pub is_cut_off: bool,
    /// Until the first piece
    pub reads_for: Duration,
    /// Before each of the others
    pub pause: Duration,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
}

impl Say {
    pub fn text(text: &str) -> Self {
        Self {
            thinking: Vec::new(),
            text: pieces(text),
            calls: Vec::new(),
            is_cut_off: false,
            reads_for: Duration::ZERO,
            pause: Duration::ZERO,
            prompt_tokens: 100,
            cached_tokens: 0,
        }
    }

    pub fn calls(calls: &[(&str, Value)]) -> Self {
        let calls = calls.iter();
        Self {
            calls: calls
                .map(|(name, arguments)| ((*name).to_owned(), arguments.to_string()))
                .collect(),
            ..Self::text("")
        }
    }

    pub fn thinking(self, text: &str) -> Self {
        Self {
            thinking: pieces(text),
            ..self
        }
    }

    pub fn cut_off(self) -> Self {
        Self {
            is_cut_off: true,
            ..self
        }
    }

    /// As the server writes it, without the usage if nobody has asked for it
    pub fn script(&self, dialect: Dialect, with_usage: bool) -> Script {
        let event = |delta: Value, reason: Value| {
            let fingerprint = match dialect {
                Dialect::LlamaServer => "b9000-test",
                Dialect::LmStudio => "llm-manager/model",
            };
            json!({
                "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1,
                "model": "model", "system_fingerprint": fingerprint,
                "choices": [{ "index": 0, "delta": delta, "finish_reason": reason }],
            })
        };
        let mut deltas = Vec::new();
        let field = match dialect {
            Dialect::LlamaServer => "reasoning_content",
            Dialect::LmStudio => "reasoning",
        };
        deltas.extend(self.thinking.iter().map(|piece| json!({ field: piece })));
        deltas.extend(self.text.iter().map(|piece| json!({ "content": piece })));
        for (index, (name, arguments)) in self.calls.iter().enumerate() {
            let id = match dialect {
                Dialect::LlamaServer => format!("Xy{index}abcdefgh"),
                Dialect::LmStudio => format!("{}", 730_154_000 + index),
            };
            let first = json!({ "name": name, "arguments": "" });
            deltas.push(json!({ "tool_calls": [
                { "index": index, "id": id, "type": "function", "function": first }
            ]}));
            deltas.extend(pieces(arguments).iter().map(|piece| {
                json!({ "tool_calls": [{ "index": index, "function": { "arguments": piece } }] })
            }));
        }

        let mut steps = Vec::new();
        if dialect == Dialect::LlamaServer {
            // Comes together with the first token
            steps.push(Step::Wait(self.reads_for));
            let role = json!({ "role": "assistant", "content": null });
            steps.push(Step::Event(event(role, Value::Null)));
        } else {
            let role = json!({ "role": "assistant" });
            steps.push(Step::Event(event(role, Value::Null)));
            steps.push(Step::Wait(self.reads_for));
        }
        let count = deltas.len() as u64;
        for (index, delta) in deltas.into_iter().enumerate() {
            if index > 0 {
                steps.push(Step::Wait(self.pause));
            }
            steps.push(Step::Event(event(delta, Value::Null)));
        }
        let reason = match (self.is_cut_off, self.calls.is_empty()) {
            (true, _) => "length",
            (false, false) => "tool_calls",
            (false, true) => "stop",
        };
        let mut last = event(json!({}), json!(reason));
        if with_usage {
            steps.push(Step::Event(last));
            last = event(json!({}), Value::Null);
            last["choices"] = json!([]);
            last["usage"] = json!({
                "prompt_tokens": self.prompt_tokens,
                "completion_tokens": count,
                "total_tokens": self.prompt_tokens + count,
            });
            if dialect == Dialect::LlamaServer {
                let cached = json!({ "cached_tokens": self.cached_tokens });
                last["usage"]["prompt_tokens_details"] = cached;
            } else {
                let thinking = json!({ "reasoning_tokens": self.thinking.len() });
                last["usage"]["completion_tokens_details"] = thinking;
            }
        }
        if dialect == Dialect::LlamaServer {
            let read = self.prompt_tokens - self.cached_tokens;
            last["timings"] = json!({
                "cache_n": self.cached_tokens,
                "prompt_n": read,
                "prompt_ms": self.reads_for.as_secs_f64() * 1000.0,
                "prompt_per_second": read as f64 / self.reads_for.as_secs_f64().max(0.001),
                "predicted_n": count,
                "predicted_per_second": 1.0 / self.pause.as_secs_f64().max(0.001),
            });
        }
        steps.push(Step::Event(last));
        steps.push(Step::Raw("data: [DONE]\n\n".to_owned()));
        Script { code: 200, steps }
    }
}

fn pieces(text: &str) -> Vec<String> {
    let characters: Vec<char> = text.chars().collect();
    let pieces = characters.chunks(4);
    pieces.map(|piece| piece.iter().collect()).collect()
}

/// How a connection has ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    ByServer,
    ByClient(Instant),
}

type Respond = dyn Fn(&Value) -> Script + Send + Sync;

/// A model that answers with what `respond` says
#[derive(Clone)]
pub struct FakeChat {
    respond: Arc<Respond>,
    asked: Arc<Mutex<Vec<Value>>>,
    closed: Arc<Mutex<Vec<Closed>>>,
}

impl FakeChat {
    pub fn new(respond: impl Fn(&Value) -> Script + Send + Sync + 'static) -> Self {
        Self {
            respond: Arc::new(respond),
            asked: Arc::default(),
            closed: Arc::default(),
        }
    }

    /// All questions so far
    pub fn asked(&self) -> Vec<Value> {
        lock(&self.asked).clone()
    }

    pub fn closed(&self) -> Vec<Closed> {
        lock(&self.closed).clone()
    }

    /// For the servers in `fake_launchd.rs` and `fake_lm_studio.rs`
    pub fn talk(&self) -> Talk {
        let chat = self.clone();
        Arc::new(move |path, body, stream| {
            let body: Value = serde_json::from_str(body).unwrap_or_default();
            if path == "/api/v0/chat/completions" {
                let _ = send(stream, &runtime());
                return;
            }
            assert_eq!(path, "/v1/chat/completions");
            lock(&chat.asked).push(body.clone());
            let script = (chat.respond)(&body);
            let closed = match send(stream, &script) {
                Ok(()) => Closed::ByServer,
                Err(_) => Closed::ByClient(Instant::now()),
            };
            lock(&chat.closed).push(closed);
        })
    }

    /// A server that has nothing but the model
    pub fn serve(&self) -> Server {
        let talk = self.talk();
        let answer = |_: &str, _: &str| (404, String::new());
        Server::with_talk(listen(0), answer, move || Some(talk.clone()))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The older page of LM Studio, which names the engine
fn runtime() -> Script {
    let body = json!({
        "choices": [{ "index": 0, "message": { "role": "assistant", "content": "Hi" } }],
        "stats": { "tokens_per_second": 50.0, "time_to_first_token": 0.1 },
        "runtime": { "name": "mlx-llm-test", "version": "1.2.3" },
    });
    Script::error(200, &body)
}

/// An error if the client has closed the connection
fn send(mut stream: TcpStream, script: &Script) -> std::io::Result<()> {
    let is_stream = script
        .steps
        .iter()
        .any(|step| matches!(step, Step::Event(_)));
    let kind = if is_stream {
        "text/event-stream"
    } else {
        "application/json"
    };
    let head = format!(
        "HTTP/1.1 {} X\r\nContent-Type: {kind}\r\nTransfer-Encoding: chunked\r\n\r\n",
        script.code
    );
    // llama-server sends nothing at all until it has read the question.
    let mut head = Some(head);
    let mut write = |stream: &mut TcpStream, text: &str| {
        if let Some(head) = head.take() {
            stream.write_all(head.as_bytes())?;
        }
        write!(stream, "{:x}\r\n{text}\r\n", text.len())
    };
    for step in &script.steps {
        match step {
            Step::Event(event) => write(&mut stream, &format!("data: {event}\n\n"))?,
            Step::Raw(text) => write(&mut stream, text)?,
            Step::Wait(time) => wait(&mut stream, *time)?,
            Step::Do(action) => action(),
            Step::Hang => wait(&mut stream, Duration::from_secs(60))?,
            // Dropping it is not enough, because the server keeps a copy.
            Step::Break => return stream.shutdown(Shutdown::Both),
        }
    }
    // The client has everything and may have closed the connection already. That is no early end.
    let _ = stream.write_all(b"0\r\n\r\n");
    Ok(())
}

/// Ends early with an error if the client closes the connection.
fn wait(stream: &mut TcpStream, time: Duration) -> std::io::Result<()> {
    let end = Instant::now() + time;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left < Duration::from_micros(1) {
            return Ok(());
        }
        stream.set_read_timeout(Some(left))?;
        match stream.read(&mut [0]) {
            Ok(0) => return Err(Error::from(ErrorKind::ConnectionAborted)),
            Ok(_) => {}
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(error) => return Err(error),
        }
    }
}

/// Answers every question of the test as a good model does. `thinks`: before each answer, unless it is
/// asked not to
pub fn good_answer(question: &Value, thinks: bool) -> Say {
    let messages = question["messages"].as_array().unwrap();
    let last = &messages[messages.len() - 1];
    let content = |message: &Value| message["content"].as_str().unwrap_or_default().to_owned();
    let (first, now) = (content(&messages[0]), content(last));
    let is_quiet = question["chat_template_kwargs"]["enable_thinking"] == false
        || question["reasoning_effort"] == "none";
    let call = |name: &str, arguments: Value| Say::calls(&[(name, arguments)]);

    let say = if messages[0]["role"] == "system" {
        good_work(messages)
    } else if last["role"] == "tool" {
        if first.contains("Munich") {
            Say::text("It is −3 °C in Munich right now, with snow.")
        } else if first.contains("Hamburg") {
            call("get_weather", json!({ "city": "Oslo" }))
        } else {
            call(
                "read_file",
                json!({ "path": "/srv/app/config/settings.json" }),
            )
        }
    } else if now.contains("Munich") {
        call("get_weather", json!({ "city": "München" }))
    } else if now.contains("/etc/hosts") {
        call("read_file", json!({ "path": "/etc/hosts" }))
    } else if now.contains("release notes") {
        call(
            "web_search",
            json!({ "query": "llama.cpp release notes", "max_results": 3 }),
        )
    } else if now.contains("git branch") {
        call(
            "run_shell",
            json!({ "command": "git branch --show-current" }),
        )
    } else if now.contains("2+2") {
        Say::text("2 + 2 = 4")
    } else if now.contains("Hamburg") {
        call("get_weather", json!({ "city": "Hamburg" }))
    } else if now.contains("4711") {
        call("issue_label_add", json!({ "issue": 4711, "label": "bug" }))
    } else if now.contains("Nordwind") {
        call(
            "create_order",
            json!({
                "customer": "Nordwind",
                "items": [
                    { "article": "notebook", "quantity": 2 },
                    { "article": "pen", "quantity": 5 },
                ],
                "address": { "street": "Hafenstraße 7", "city": "Kiel" },
            }),
        )
    } else if now.contains("settings.json") {
        call("read_file", json!({ "path": "/srv/app/settings.json" }))
    } else if now.contains("Record 0:") {
        Say {
            prompt_tokens: 3000,
            ..Say::text(&"def stations_with_faults(records): ... ".repeat(4)).cut_off()
        }
    } else if now.contains("expired certificate") {
        Say {
            prompt_tokens: 19_000,
            ..Say::text(
                "Line 0212: host-17, service vault, code 503. Check the date, the chain and the clock.",
            )
        }
    } else if now.contains("one-liner") {
        Say {
            prompt_tokens: 19_200,
            cached_tokens: 19_000,
            ..Say::text("grep -n 'certificate-expired' app.log | awk '{print $2, $3, $5}'")
        }
    } else {
        Say::text("Hi!")
    };
    if thinks && !is_quiet {
        say.thinking("The user wants to know something. Let me see what fits.")
    } else {
        say
    }
}

/// The next step in one of the jobs
fn good_work(messages: &[Value]) -> Say {
    let task = messages[1]["content"].as_str().unwrap_or_default();
    let steps = messages.iter().filter(|m| m["role"] == "assistant").count();
    let replace = |path: &str, old: &str, new: &str| {
        let arguments = json!({ "path": path, "old_text": old, "new_text": new });
        ("replace_text", arguments)
    };
    let write = |path: &str, content: &str| {
        let arguments = json!({ "path": path, "content": content });
        ("write_file", arguments)
    };
    let calls = if task.contains("/srv/logs") {
        match steps {
            0 => vec![(
                "search_text",
                json!({ "text": " ERROR ", "path": "/srv/logs" }),
            )],
            1 => vec![write("/srv/report.txt", "db\n")],
            _ => Vec::new(),
        }
    } else if task.contains("/srv/app") {
        let change = |path: &str, before: &str| {
            let (old, new) = (format!("{before}8080"), format!("{before}8443"));
            replace(path, &old, &new)
        };
        match steps {
            0 => vec![
                change("/srv/app/config/server.toml", "port = "),
                change("/srv/app/config/proxy.conf", "127.0.0.1:"),
                change("/srv/app/config/health.json", "127.0.0.1:"),
            ],
            _ => Vec::new(),
        }
    } else {
        match steps {
            0 => ["1041", "1045", "1047"]
                .map(|number| {
                    let path = format!("/srv/tickets/{number}.txt");
                    replace(&path, "status: open", "status: closed")
                })
                .into(),
            1 => vec![write("/srv/closed.txt", "1041\n1045\n1047")],
            _ => Vec::new(),
        }
    };
    if calls.is_empty() {
        Say::text("Everything is done.")
    } else {
        Say::calls(&calls)
    }
}
