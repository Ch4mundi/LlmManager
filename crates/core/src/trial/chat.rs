//! One question to a model through `/v1/chat/completions`, which llama-server and LM Studio both have.
//!
//! The answer comes in pieces, usually one for each token. The time of the first and of the last one
//! is taken from the clock of the app, so both runners are measured in the same way.

use std::time::Duration;

use serde_json::{Value, json};

use super::{Speed, Stop, Timing, TrialError};
use crate::control::Cancel;
use crate::http::{self, Ended, Streamed};

/// The same for every question, so a second test gives the same answers as far as possible.
const SEED: u64 = 42;
/// With fewer tokens, the speed would be a random number.
const LEAST_TOKENS: u64 = 10;
/// Of an answer that nobody understands
const LONGEST_MESSAGE: usize = 300;
/// How long to wait for `usage` and the sign of the end after the last token
const LAST_NUMBERS: Duration = Duration::from_secs(5);

/// A request for a tool. Nothing in here is ever carried out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Call {
    pub id: String,
    pub name: String,
    /// JSON as the model has written it, which can be damaged
    pub arguments: String,
}

/// Why the model has stopped
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum End {
    Finished,
    /// It has used all the tokens that were allowed.
    Length,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Usage {
    prompt: Option<u64>,
    cached: Option<u64>,
    answer: Option<u64>,
    thinking: Option<u64>,
}

/// What llama-server says about its own work
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Timings {
    prompt: Option<u64>,
    cached: Option<u64>,
    prompt_ms: Option<f64>,
    prompt_per_second: Option<f64>,
    answer: Option<u64>,
    answer_per_second: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Reply {
    pub text: String,
    pub thinking: String,
    pub calls: Vec<Call>,
    pub end: End,
    /// Of the server, as llama-server writes it into every answer
    pub fingerprint: Option<String>,
    /// Name of the field in which the thinking has arrived. It is sent back in the same one.
    thinking_field: &'static str,
    /// Since the question was sent
    first: Option<Duration>,
    last: Option<Duration>,
    pieces: u64,
    usage: Usage,
    timings: Timings,
}

impl Reply {
    /// The text without thinking that the server has left in it
    pub fn answer(&self) -> &str {
        let text = self.text.trim();
        match text.strip_prefix("<think>") {
            Some(rest) => rest.split_once("</think>").map_or("", |(_, text)| text),
            None => text,
        }
        .trim()
    }

    /// Some models begin with an empty block when they do not think.
    pub fn has_thought(&self) -> bool {
        let in_text = self.text.trim_start().strip_prefix("<think>");
        let in_text = in_text.map(|rest| rest.split("</think>").next().unwrap_or_default());
        let is_hidden = self.is_thinking_hidden();
        is_hidden
            || !self.thinking.trim().is_empty()
            || in_text.is_some_and(|t| !t.trim().is_empty())
    }

    /// The server has counted thinking that it has not sent. So nobody knows when the first token
    /// was there.
    fn is_thinking_hidden(&self) -> bool {
        self.usage.thinking.is_some_and(|tokens| tokens > 0)
            && self.thinking.is_empty()
            && !self.text.trim_start().starts_with("<think>")
    }

    /// Tokens of the answer, with the thinking. Counted from the pieces if the server does not say it
    pub fn tokens(&self) -> u64 {
        self.counted().unwrap_or(self.pieces)
    }

    fn counted(&self) -> Option<u64> {
        self.usage.answer.or(self.timings.answer)
    }

    /// From sending the question to the last token
    pub fn worked(&self) -> Duration {
        self.last.unwrap_or_default()
    }

    /// How long the question has waited until llama-server has begun to work on it. `None` if the
    /// server does not say it
    pub fn waited(&self) -> Option<Duration> {
        let worked = Duration::try_from_secs_f64(self.timings.prompt_ms? / 1000.0).ok()?;
        Some(self.first?.saturating_sub(worked))
    }

    /// `is_new`: nothing of the text can come from the cache of the server.
    pub fn speed(&self, is_new: bool) -> Speed {
        let of_timings = || Some(self.timings.prompt? + self.timings.cached.unwrap_or(0));
        let prompt = self.usage.prompt.or_else(of_timings);
        let cached = self.usage.cached.or(self.timings.cached);
        // Without a number, only a new text says how much the model has really read.
        let read = match (prompt, cached) {
            (Some(prompt), Some(cached)) => prompt.checked_sub(cached),
            (Some(prompt), None) if is_new => Some(prompt),
            _ => None,
        };
        let per_second = |tokens: u64, time: Duration| {
            let speed = tokens as f64 / time.as_secs_f64();
            (tokens > 0 && speed.is_finite()).then(|| rounded(speed))
        };
        let first = self.first.filter(|_| !self.is_thinking_hidden());
        let time = first.zip(self.last).map(|(first, last)| last - first);
        let tokens = self.tokens();
        Speed {
            first_token_seconds: first.map(|first| rounded(first.as_secs_f64())),
            prompt_tokens: prompt,
            cached_tokens: cached,
            prompt_per_second: read
                .zip(first)
                .and_then(|(read, time)| per_second(read, time)),
            answer_tokens: tokens,
            is_counted_by_server: self.counted().is_some(),
            pieces: self.pieces,
            // The first token is there before the time begins.
            answer_per_second: time
                .filter(|_| tokens >= LEAST_TOKENS && self.pieces > 1)
                .and_then(|time| per_second(tokens - 1, time)),
            has_thought: self.has_thought(),
            server_prompt_per_second: self.timings.prompt_per_second.map(rounded),
            server_answer_per_second: self.timings.answer_per_second.map(rounded),
        }
    }

    /// The same answer as a part of the next question
    pub fn as_message(&self) -> Value {
        let mut message = json!({ "role": "assistant", "content": self.text });
        if !self.calls.is_empty() {
            let calls = self.calls.iter().map(|call| {
                json!({
                    "id": call.id,
                    "type": "function",
                    "function": { "name": call.name, "arguments": call.arguments },
                })
            });
            message["tool_calls"] = calls.collect();
            // Models that think between two calls go on from there.
            if !self.thinking.is_empty() {
                message[self.thinking_field] = json!(self.thinking);
            }
        }
        message
    }
}

/// Three digits are more than any measurement here is worth, and such a number is the same after it
/// was written and read again.
pub(super) fn rounded(number: f64) -> f64 {
    (number * 1000.0).round() / 1000.0
}

/// Puts an answer together from its pieces, wherever the connection has cut them.
#[derive(Debug, Default)]
struct Reader {
    /// The line that is not complete yet
    line: Vec<u8>,
    /// Lines that are no events, for the message if this is no answer at all
    other: String,
    text: String,
    thinking: String,
    thinking_field: Option<&'static str>,
    /// With the number that the server has given to each
    calls: Vec<(u64, Call)>,
    end: Option<End>,
    fingerprint: Option<String>,
    is_done: bool,
    first: Option<Duration>,
    last: Option<Duration>,
    pieces: u64,
    usage: Usage,
    timings: Timings,
}

impl Reader {
    fn take(&mut self, at: Duration, bytes: &[u8]) -> Result<(), TrialError> {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                let line = std::mem::take(&mut self.line);
                self.take_line(at, String::from_utf8_lossy(&line).trim_end())?;
            }
        }
        Ok(())
    }

    fn take_line(&mut self, at: Duration, line: &str) -> Result<(), TrialError> {
        // Older versions of llama-server have a name of their own for an error.
        let data = ["data:", "error:"]
            .iter()
            .find_map(|name| line.strip_prefix(name));
        let Some(data) = data.map(str::trim) else {
            // Everything else that belongs to a stream of events: names, numbers and signs of life
            let is_known = [":", "event:", "id:", "retry:"]
                .iter()
                .any(|name| line.starts_with(name));
            if !is_known && self.other.len() < LONGEST_MESSAGE {
                self.other += line;
            }
            return Ok(());
        };
        if data == "[DONE]" {
            self.is_done = true;
            return Ok(());
        }
        let event: Value =
            serde_json::from_str(data).map_err(|_| TrialError::Unclear(shortened(data)))?;
        if let Some((message, code)) = error_in(&event) {
            return Err(sort(message, &code, TrialError::Failed));
        }
        if line.starts_with("error:") {
            return Err(sort(shortened(data), "", TrialError::Failed));
        }
        self.take_event(at, &event);
        Ok(())
    }

    fn take_event(&mut self, at: Duration, event: &Value) {
        let number = |value: &Value| value.as_u64();
        if let usage @ Value::Object(_) = &event["usage"] {
            self.usage = Usage {
                prompt: number(&usage["prompt_tokens"]),
                cached: number(&usage["prompt_tokens_details"]["cached_tokens"]),
                answer: number(&usage["completion_tokens"]),
                thinking: number(&usage["completion_tokens_details"]["reasoning_tokens"]),
            };
        }
        if let timings @ Value::Object(_) = &event["timings"] {
            self.timings = Timings {
                prompt: number(&timings["prompt_n"]),
                cached: number(&timings["cache_n"]),
                prompt_ms: timings["prompt_ms"].as_f64(),
                prompt_per_second: timings["prompt_per_second"].as_f64(),
                answer: number(&timings["predicted_n"]),
                answer_per_second: timings["predicted_per_second"].as_f64(),
            };
        }
        if let Some(fingerprint) = event["system_fingerprint"].as_str() {
            self.fingerprint = Some(fingerprint.to_owned());
        }
        // The event with the usage has no choice in it.
        let choice = &event["choices"][0];
        if self.take_delta(&choice["delta"]) {
            self.pieces += 1;
            self.first.get_or_insert(at);
            self.last = Some(at);
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            self.end = Some(match reason {
                "length" => End::Length,
                _ => End::Finished,
            });
        }
    }

    /// Whether there was something in it. The first event of an answer often has only the role.
    fn take_delta(&mut self, delta: &Value) -> bool {
        let mut has_content = false;
        for field in ["reasoning_content", "reasoning"] {
            // Some servers send both with the same content.
            if self.thinking_field.is_none_or(|known| known == field)
                && let Some(thinking) = delta[field].as_str().filter(|text| !text.is_empty())
            {
                self.thinking_field = Some(field);
                self.thinking += thinking;
                has_content = true;
            }
        }
        if let Some(text) = delta["content"].as_str().filter(|text| !text.is_empty()) {
            self.text += text;
            has_content = true;
        }
        for call in delta["tool_calls"].as_array().into_iter().flatten() {
            self.take_call(call);
            has_content = true;
        }
        has_content
    }

    fn take_call(&mut self, piece: &Value) {
        let id = piece["id"].as_str().unwrap_or_default();
        let name = piece["function"]["name"].as_str().unwrap_or_default();
        let last = self.calls.last().map(|(index, _)| *index);
        // Without a number, a name begins a new call, and everything else belongs to the last one.
        let index = match (piece["index"].as_u64(), last) {
            (Some(index), _) => index,
            (None, None) => 0,
            (None, Some(last)) => last + u64::from(!name.is_empty()),
        };
        let known = self.calls.iter().rposition(|(known, call)| {
            // Two calls with the same number, but with ids of their own
            let is_other = !id.is_empty() && !name.is_empty() && !call.id.is_empty();
            *known == index && !(is_other && call.id != id)
        });
        let position = known.unwrap_or_else(|| {
            self.calls.push((index, Call::default()));
            self.calls.len() - 1
        });
        let call = &mut self.calls[position].1;
        if call.id.is_empty() {
            id.clone_into(&mut call.id);
        }
        if call.name.is_empty() {
            name.clone_into(&mut call.name);
        }
        match &piece["function"]["arguments"] {
            Value::String(text) => call.arguments += text,
            Value::Null => {}
            // Not as documented, but nobody can misunderstand it.
            other => call.arguments += &other.to_string(),
        }
    }

    /// `None` if the answer has no end.
    fn finish(self) -> Option<Reply> {
        let mut calls: Vec<Call> = self.calls.into_iter().map(|(_, call)| call).collect();
        for at in 0..calls.len() {
            // The results refer to the ids, so each call needs one of its own.
            let is_taken = calls[..at].iter().any(|call| call.id == calls[at].id);
            if calls[at].id.is_empty() || is_taken {
                calls[at].id = format!("call_{at}");
            }
            if calls[at].arguments.trim().is_empty() {
                calls[at].arguments = "{}".to_owned();
            }
        }
        Some(Reply {
            text: self.text,
            thinking: self.thinking,
            calls,
            end: self.end?,
            fingerprint: self.fingerprint,
            thinking_field: self.thinking_field.unwrap_or("reasoning_content"),
            first: self.first,
            last: self.last,
            pieces: self.pieces,
            usage: self.usage,
            timings: self.timings,
        })
    }
}

/// The text of an error, in all forms that are in use, and its name if it has one
fn error_in(body: &Value) -> Option<(String, String)> {
    let error = body.get("error").filter(|error| !error.is_null())?;
    let message = error["message"].as_str().or(error.as_str());
    let message = message.map_or_else(|| error.to_string(), str::to_owned);
    let code = error["code"].as_str().unwrap_or_default();
    Some((shortened(&message), code.to_owned()))
}

fn shortened(text: &str) -> String {
    text.trim().chars().take(LONGEST_MESSAGE).collect()
}

/// How Splash calls it if the memory is not enough for a question
const OUT_OF_MEMORY: [&str; 2] = ["capacity_exhausted", "resource_timeout"];
/// The same for a question that would never fit. It has the code of one that is too long.
const NEVER_FITS: &str = "does not fit in this server's memory";

/// In the other programs, a text that is too long for the model has no code of its own.
fn sort(message: String, code: &str, otherwise: impl FnOnce(String) -> TrialError) -> TrialError {
    if OUT_OF_MEMORY.contains(&code) || message.contains(NEVER_FITS) {
        return TrialError::OutOfMemory(message);
    }
    let text = message.to_lowercase();
    let is_too_long = [
        "exceed",
        "overflow",
        "too long",
        "not enough",
        "greater than",
        "too small",
    ]
    .iter()
    .any(|sign| text.contains(sign));
    if text.contains("context") && is_too_long {
        TrialError::ContextTooSmall
    } else {
        otherwise(message)
    }
}

/// What a question asks for besides the messages
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Wish<'a> {
    pub tools: Option<&'a Value>,
    pub max_tokens: u64,
    /// The model should not think, if it can do that.
    pub is_quiet: bool,
}

/// A way to say that a model should not think: name and value of a field
pub(super) type Switch = (&'static str, Value);

/// The model that is asked
#[derive(Debug, Clone)]
pub(super) struct Chat {
    pub port: u16,
    /// Only a name that no server can load by itself, see [`crate::registry::Entry::model_name`]
    pub model: String,
    /// `None` if the model cannot think, or if nobody knows how to stop it.
    pub switch: Option<Switch>,
    pub timing: Timing,
}

impl Chat {
    /// Waits for the whole answer. A cancellation closes the connection.
    pub fn ask(&self, messages: &[Value], wish: Wish, cancel: &Cancel) -> Result<Reply, Stop> {
        let mut question = json!({
            "model": self.model,
            "messages": messages,
            "max_tokens": wish.max_tokens,
            "temperature": 0,
            "seed": SEED,
            "stream": true,
            "stream_options": { "include_usage": true },
        });
        if let Some(tools) = wish.tools {
            question["tools"] = tools.clone();
        }
        if let Some((name, value)) = self.switch.as_ref().filter(|_| wish.is_quiet) {
            question[*name] = value.clone();
        }

        let mut reader = Reader::default();
        let mut refused = Vec::new();
        let mut problem = None;
        let path = "/v1/chat/completions";
        let first_wait = self.timing.first_token;
        let take = |code: u16, at: Duration, bytes: &[u8]| {
            if code != 200 {
                refused.extend_from_slice(bytes);
                return Some(self.timing.next_token);
            }
            if let Err(error) = reader.take(at, bytes) {
                problem = Some(error);
                return None;
            }
            if reader.is_done {
                None
            } else if reader.end.is_some() {
                // Only the numbers are missing, and those are there at once or never.
                Some(self.timing.next_token.min(LAST_NUMBERS))
            } else if reader.first.is_none() {
                Some(first_wait.saturating_sub(at))
            } else {
                Some(self.timing.next_token)
            }
        };
        let streamed = http::stream(self.port, path, &question, first_wait, cancel, take);
        let Streamed { code, ended } = streamed.map_err(TrialError::from)?;
        if problem.is_none() {
            // The last line may have no end.
            let last = reader.last.unwrap_or_default();
            problem = reader.take(last, b"\n").err();
        }
        if let Some(problem) = problem {
            return Err(problem.into());
        }
        match (code, ended) {
            (_, Ended::Cancelled) => return Err(Stop::Cancelled),
            (Some(code), _) if code != 200 => {
                let body: Value = serde_json::from_slice(&refused).unwrap_or_default();
                let text = || shortened(&String::from_utf8_lossy(&refused));
                let (message, name) = error_in(&body).unwrap_or_else(|| (text(), String::new()));
                let error = |message| TrialError::Refused { code, message };
                return Err(sort(message, &name, error).into());
            }
            _ => {}
        }
        let other = std::mem::take(&mut reader.other);
        // After its end, the rest of an answer is only numbers.
        match (reader.finish(), ended) {
            (Some(reply), _) => Ok(reply),
            (None, Ended::Silent) => Err(TrialError::Silent.into()),
            (None, _) if !other.is_empty() => Err(TrialError::Unclear(shortened(&other)).into()),
            (None, _) => Err(TrialError::Broken.into()),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::thread;
    use std::time::Instant;

    use super::*;
    use crate::fake_chat::{Closed, Dialect, FakeChat, Say, Script, Step};

    const BOTH: [Dialect; 2] = [Dialect::LlamaServer, Dialect::LmStudio];
    const SECOND: Duration = Duration::from_secs(1);

    fn at(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    fn timing() -> Timing {
        Timing {
            first_token: at(20_000),
            next_token: at(20_000),
            ..Timing::default()
        }
    }

    fn wish(max_tokens: u64) -> Wish<'static> {
        Wish {
            max_tokens,
            ..Wish::default()
        }
    }

    fn ask_with(chat: &FakeChat, timing: Timing, cancel: &Cancel) -> Result<Reply, Stop> {
        let server = chat.serve();
        let chat = Chat {
            port: server.port(),
            model: "llm-manager/test".to_owned(),
            switch: Some(("reasoning_effort", json!("none"))),
            timing,
        };
        let messages = [json!({ "role": "user", "content": "Hello" })];
        chat.ask(&messages, wish(99), cancel)
    }

    fn ask(script: Script) -> Result<Reply, Stop> {
        let chat = FakeChat::new(move |_| script.clone());
        ask_with(&chat, timing(), &Cancel::default())
    }

    fn ask_steps(steps: Vec<Step>) -> Result<Reply, Stop> {
        ask(Script { code: 200, steps })
    }

    fn error(result: Result<Reply, Stop>) -> TrialError {
        match result {
            Err(Stop::Error(error)) => error,
            other => panic!("{other:?}"),
        }
    }

    /// One event with this content
    fn event(delta: &Value) -> Step {
        Step::Event(json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": null }] }))
    }

    fn end(reason: &str) -> Step {
        Step::Event(json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": reason }] }))
    }

    /// What the model says, as it arrives from this server
    pub fn reply(say: &Say, dialect: Dialect) -> Reply {
        let steps = say.script(dialect, true).steps.into_iter();
        let steps = steps.filter(|step| !matches!(step, Step::Wait(_)));
        read(&steps.map(|step| (0, step)).collect::<Vec<_>>())
    }

    /// The answer to these events without a server, with the time of each in milliseconds
    fn read(events: &[(u64, Step)]) -> Reply {
        let mut reader = Reader::default();
        for (time, step) in events {
            let text = match step {
                Step::Event(event) => format!("data: {event}\n\n"),
                Step::Raw(text) => text.clone(),
                _ => unreachable!(),
            };
            reader.take(at(*time), text.as_bytes()).unwrap();
        }
        reader.finish().unwrap()
    }

    fn usage(prompt: u64, answer: u64) -> Step {
        let usage = json!({ "prompt_tokens": prompt, "completion_tokens": answer });
        Step::Event(json!({ "choices": [], "usage": usage }))
    }

    #[test]
    fn speeds_are_exact_for_known_times() {
        // The role does not count. The first token is there after 2 s, the 21st one 1 s later.
        let mut events = vec![(5, event(&json!({ "role": "assistant", "content": "" })))];
        events.extend((0..21).map(|i| (2000 + i * 50, event(&json!({ "content": "a" })))));
        events.push((3100, end("length")));
        events.push((3200, usage(3000, 21)));
        let speed = read(&events).speed(true);
        assert_eq!(speed.first_token_seconds, Some(2.0));
        assert_eq!(speed.prompt_per_second, Some(1500.0));
        assert_eq!((speed.answer_tokens, speed.pieces), (21, 21));
        assert_eq!(speed.answer_per_second, Some(20.0));
        assert!(speed.is_counted_by_server && !speed.has_thought);
        // Without the number of the server, nobody knows how much came from the cache.
        assert_eq!(read(&events).speed(false).prompt_per_second, None);

        // Half of the tokens arrive two at a time: the number of the server counts.
        events.pop();
        events.push((3200, usage(3000, 41)));
        assert_eq!(read(&events).speed(true).answer_per_second, Some(40.0));
    }

    #[test]
    fn the_cache_does_not_count_as_read() {
        let mut events: Vec<(u64, Step)> = (0..12)
            .map(|i| (500 + i * 100, event(&json!({ "content": "a" }))))
            .collect();
        events.push((1700, end("stop")));
        let timings = json!({ "cache_n": 19_000, "prompt_n": 200, "prompt_ms": 480.0,
            "prompt_per_second": 416.6666, "predicted_n": 12, "predicted_per_second": 10.9 });
        events.push((
            1700,
            Step::Event(json!({ "choices": [], "timings": timings })),
        ));
        let reply = read(&events);
        let speed = reply.speed(false);
        assert_eq!(
            (speed.prompt_tokens, speed.cached_tokens),
            (Some(19_200), Some(19_000))
        );
        assert_eq!(speed.prompt_per_second, Some(400.0));
        assert_eq!(speed.answer_per_second, Some(10.0));
        assert_eq!(speed.server_prompt_per_second, Some(416.667));
        assert_eq!(speed.server_answer_per_second, Some(10.9));
        assert_eq!(reply.waited(), Some(at(20)));
    }

    #[test]
    fn unknown_numbers_stay_unknown() {
        let mut events: Vec<(u64, Step)> = (0..11)
            .map(|i| (100 + i * 10, event(&json!({ "content": "a" }))))
            .collect();
        events.push((210, end("stop")));
        let reply = read(&events);
        let speed = reply.speed(true);
        assert_eq!((speed.prompt_tokens, speed.prompt_per_second), (None, None));
        assert_eq!(
            (speed.answer_tokens, speed.is_counted_by_server),
            (11, false)
        );
        assert_eq!(speed.answer_per_second, Some(100.0));
        assert_eq!(
            (speed.server_answer_per_second, reply.waited()),
            (None, None)
        );

        // Too short, everything in one piece, and no token at all
        let short = [(100, event(&json!({ "content": "a" }))), (200, end("stop"))];
        assert_eq!(read(&short).speed(true).answer_per_second, None);
        let at_once = [
            (100, event(&json!({ "content": "a long text" }))),
            (100, end("stop")),
            (100, usage(10, 50)),
        ];
        assert_eq!(read(&at_once).speed(true).answer_per_second, None);
        let nothing = [(100, end("stop")), (100, usage(10, 1))];
        let speed = read(&nothing).speed(true);
        assert_eq!(
            (speed.first_token_seconds, speed.prompt_per_second),
            (None, None)
        );
    }

    #[test]
    fn thinking_is_an_answer_too() {
        for field in ["reasoning_content", "reasoning"] {
            let mut events = vec![(1000, event(&json!({ field: "Let me " })))];
            events.push((1100, event(&json!({ field: "see." }))));
            events.push((3000, event(&json!({ "content": "4" }))));
            events.push((3000, end("stop")));
            let reply = read(&events);
            assert_eq!((&*reply.thinking, reply.answer()), ("Let me see.", "4"));
            let speed = reply.speed(true);
            assert_eq!(speed.first_token_seconds, Some(1.0));
            assert!(speed.has_thought);
        }
        // Both fields with the same content are one thinking.
        let twice = event(&json!({ "reasoning": "a", "reasoning_content": "a" }));
        assert_eq!(read(&[(1, twice), (2, end("stop"))]).thinking, "a");

        let text = |text: &str| read(&[(1, event(&json!({ "content": text }))), (2, end("stop"))]);
        let inside = text("<think>\nIs it 5?\n</think>\n\nIt is 4.");
        assert_eq!((inside.answer(), inside.has_thought()), ("It is 4.", true));
        let empty = text("<think>\n\n</think>\n\nIt is 4.");
        assert_eq!((empty.answer(), empty.has_thought()), ("It is 4.", false));
        assert_eq!(text("<think>\nIs it").answer(), "");
    }

    #[test]
    fn hidden_thinking_makes_no_speed() {
        let mut events: Vec<(u64, Step)> = (0..20)
            .map(|i| (5000 + i * 50, event(&json!({ "content": "a" }))))
            .collect();
        events.push((6000, end("stop")));
        let usage = json!({ "prompt_tokens": 100, "completion_tokens": 220,
            "completion_tokens_details": { "reasoning_tokens": 200 } });
        events.push((6000, Step::Event(json!({ "choices": [], "usage": usage }))));
        let speed = read(&events).speed(true);
        assert!(speed.has_thought);
        assert_eq!(
            (speed.first_token_seconds, speed.answer_per_second),
            (None, None)
        );
    }

    #[test]
    fn calls_are_put_together_by_their_number() {
        let call = |call: Value| event(&json!({ "tool_calls": [call] }));
        let reply = read(&[
            (
                1,
                call(json!({"index": 0, "id": "a", "function": {"name": "one", "arguments": ""}})),
            ),
            (
                2,
                call(json!({"index": 0, "function": {"arguments": "{\"x\": "}})),
            ),
            (
                3,
                call(json!({"index": 1, "id": "b", "function": {"name": "two", "arguments": "{"}})),
            ),
            (
                4,
                call(json!({"index": 0, "function": {"name": "", "arguments": "1}"}})),
            ),
            (5, call(json!({"index": 1, "function": {"arguments": "}"}}))),
            (6, end("tool_calls")),
        ]);
        let one = Call {
            id: "a".to_owned(),
            name: "one".to_owned(),
            arguments: "{\"x\": 1}".to_owned(),
        };
        let two = Call {
            id: "b".to_owned(),
            name: "two".to_owned(),
            arguments: "{}".to_owned(),
        };
        assert_eq!(reply.calls, [one, two]);
        // The first token is the name of the tool, not the first argument.
        assert_eq!(reply.speed(true).first_token_seconds, Some(0.001));
    }

    #[test]
    fn unusual_calls() {
        let calls = |calls: Value| {
            read(&[
                (1, event(&json!({ "tool_calls": calls }))),
                (2, end("tool_calls")),
            ])
            .calls
        };
        // An object in place of a text, and no arguments at all
        let object = calls(json!([
            {"index": 0, "id": "a", "function": {"name": "one", "arguments": {"city": "München"}}},
            {"index": 1, "id": "b", "function": {"name": "two"}},
        ]));
        assert_eq!(object[0].arguments, r#"{"city":"München"}"#);
        assert_eq!(object[1].arguments, "{}");
        // Without a number or an id, or with the same ones twice
        for piece in [
            json!([{"function": {"name": "one"}}, {"function": {"name": "two"}}]),
            json!([{"index": 0, "id": "a", "function": {"name": "one"}},
                   {"index": 0, "id": "b", "function": {"name": "two"}}]),
            json!([{"index": 0, "id": "a", "function": {"name": "one"}},
                   {"index": 1, "id": "a", "function": {"name": "two"}}]),
        ] {
            let calls = calls(piece);
            let names: Vec<&str> = calls.iter().map(|call| &*call.name).collect();
            assert_eq!(names, ["one", "two"]);
            assert_ne!(calls[0].id, calls[1].id);
            assert!(calls.iter().all(|call| !call.id.is_empty()));
        }
    }

    #[test]
    fn calls_go_back_with_their_ids_and_the_thinking() {
        for (dialect, field) in BOTH.into_iter().zip(["reasoning_content", "reasoning"]) {
            let say = Say::calls(&[("get_weather", json!({ "city": "München" }))]);
            let reply = ask(say.thinking("Weather.").script(dialect, true)).unwrap();
            let message = reply.as_message();
            assert_eq!(message["role"], "assistant");
            assert_eq!(message[field], "Weather.");
            let call = &message["tool_calls"][0];
            assert_eq!(call["id"], *reply.calls[0].id);
            assert_eq!(call["type"], "function");
            assert_eq!(call["function"]["arguments"], r#"{"city":"München"}"#);
        }
        // A finished answer goes back without the thinking, as in every chat.
        let say = Say::text("Hello").thinking("Hm.");
        let reply = ask(say.script(Dialect::LmStudio, true)).unwrap();
        assert_eq!(
            reply.as_message(),
            json!({ "role": "assistant", "content": "Hello" })
        );
    }

    /// The connection can cut a stream anywhere, also within a character.
    #[test]
    fn it_does_not_matter_where_the_stream_is_cut() {
        for dialect in BOTH {
            let say = Say::calls(&[("get_weather", json!({ "city": "München" }))]);
            let say = Say {
                text: vec!["Grüße −3 ".to_owned()],
                ..say.thinking("Überlegen")
            };
            let mut stream = String::from(": ping\r\n\r\nevent: message\r\n");
            for step in say.script(dialect, true).steps {
                match step {
                    Step::Event(event) => stream += &format!("data: {event}\r\n\r\n"),
                    Step::Raw(text) => stream += &text,
                    _ => {}
                }
            }
            let read = |cut: usize| {
                let mut reader = Reader::default();
                for bytes in stream.as_bytes().chunks(cut) {
                    reader.take(at(1), bytes).unwrap();
                }
                assert!(reader.is_done && reader.other.is_empty());
                reader.finish().unwrap()
            };
            let whole = read(stream.len());
            assert_eq!((&*whole.text, &*whole.thinking), ("Grüße −3 ", "Überlegen"));
            for cut in 1..20 {
                assert_eq!(read(cut), whole);
            }
        }
    }

    #[test]
    fn both_servers_are_measured_in_the_same_way() {
        for dialect in BOTH {
            let say = Say {
                reads_for: at(200),
                pause: at(10),
                prompt_tokens: 1000,
                ..Say::text(&"word ".repeat(16))
            };
            let speed = ask(say.script(dialect, true)).unwrap().speed(true);
            assert_eq!((speed.answer_tokens, speed.pieces), (20, 20));
            assert!(speed.is_counted_by_server);
            // A busy Mac can only make it slower.
            let first = speed.first_token_seconds.unwrap();
            assert!((0.2..2.0).contains(&first), "{first}");
            let prompt = speed.prompt_per_second.unwrap();
            assert!((500.0..=5000.0).contains(&prompt), "{prompt}");
            let answer = speed.answer_per_second.unwrap();
            assert!((10.0..=102.0).contains(&answer), "{answer}");

            let uncounted = ask(say.script(dialect, false)).unwrap().speed(true);
            assert_eq!(uncounted.answer_tokens, 20);
            assert_eq!(
                uncounted.is_counted_by_server,
                dialect == Dialect::LlamaServer
            );
        }
    }

    #[test]
    fn the_question_names_only_the_model_of_the_app() {
        let chat = FakeChat::new(|_| Say::text("Hi").script(Dialect::LmStudio, true));
        let server = chat.serve();
        let model = Chat {
            port: server.port(),
            model: "llm-manager/test".to_owned(),
            switch: Some(("reasoning_effort", json!("none"))),
            timing: timing(),
        };
        let tools = json!([{ "type": "function" }]);
        let quiet = Wish {
            is_quiet: true,
            ..wish(8)
        };
        let with_tools = Wish {
            tools: Some(&tools),
            ..wish(2048)
        };
        for wish in [quiet, with_tools] {
            model
                .ask(&[json!({"role": "user"})], wish, &Cancel::default())
                .unwrap();
        }
        let common = |max_tokens: u64| {
            json!({
                "model": "llm-manager/test", "messages": [{ "role": "user" }],
                "max_tokens": max_tokens, "temperature": 0, "seed": SEED, "stream": true,
                "stream_options": { "include_usage": true },
            })
        };
        let (mut one, mut other) = (common(8), common(2048));
        one["reasoning_effort"] = json!("none");
        other["tools"] = tools.clone();
        assert_eq!(chat.asked(), [one, other]);
    }

    #[test]
    fn an_answer_without_an_end_is_no_answer() {
        let word = || event(&json!({ "content": "word" }));
        assert_eq!(
            error(ask_steps(vec![word(), Step::Break])),
            TrialError::Broken
        );
        // The same, but as if this was the whole answer
        assert_eq!(error(ask_steps(vec![word()])), TrialError::Broken);
        assert_eq!(error(ask_steps(vec![Step::Break])), TrialError::Broken);
        // Only the sign of the end is missing.
        let reply = ask_steps(vec![word(), end("stop")]).unwrap();
        assert_eq!((reply.answer(), &reply.end), ("word", &End::Finished));
        let reply = ask_steps(vec![word(), end("length"), Step::Break]).unwrap();
        assert_eq!(reply.end, End::Length);
    }

    #[test]
    fn errors_in_every_form() {
        let refused = |code, message: &str| TrialError::Refused {
            code,
            message: message.to_owned(),
        };
        let as_llama = json!({"error": {"code": 500, "message": "no template", "type": "x"}});
        let result = ask(Script::error(500, &as_llama));
        assert_eq!(error(result), refused(500, "no template"));
        let as_lm_studio = json!({"error": "No models loaded. Please load a model."});
        let result = ask(Script::error(400, &as_lm_studio));
        assert_eq!(
            error(result),
            refused(400, "No models loaded. Please load a model.")
        );
        let page = Script {
            code: 404,
            steps: vec![Step::Raw("<h1>Not found</h1>".to_owned())],
        };
        assert_eq!(error(ask(page)), refused(404, "<h1>Not found</h1>"));

        let word = || event(&json!({ "content": "word" }));
        let failed = || TrialError::Failed("out of memory".to_owned());
        for text in [
            "event: error\ndata: {\"error\": {\"message\": \"out of memory\"}}\n\n",
            "data: {\"error\": \"out of memory\"}\n\n",
            "error: {\"error\": {\"message\": \"out of memory\"}}\n\n",
        ] {
            let steps = vec![word(), Step::Raw(text.to_owned())];
            assert_eq!(error(ask_steps(steps)), failed(), "{text}");
        }

        let unclear = |text: &str| TrialError::Unclear(text.to_owned());
        for text in ["{\"choices\": []}", "<h1>Hello</h1>"] {
            // An event at the end, so that the answer has the type of a stream
            let steps = vec![Step::Raw(text.to_owned())];
            assert_eq!(error(ask_steps(steps)), unclear(text));
        }
        let damaged = vec![Step::Raw("data: {\"choices\": [\n\n".to_owned())];
        assert_eq!(error(ask_steps(damaged)), unclear("{\"choices\": ["));
    }

    #[test]
    fn a_text_that_is_too_long_has_an_error_of_its_own() {
        for message in [
            // llama-server and LM Studio
            "the request exceeds the available context size, try increasing it",
            "The number of tokens to keep from the initial prompt is greater than the context length",
            "Trying to keep the first 19000 tokens when context the overflows.",
        ] {
            let body = json!({ "error": { "code": 400, "message": message } });
            let result = ask(Script::error(400, &body));
            assert_eq!(error(result), TrialError::ContextTooSmall, "{message}");
            let result = ask_steps(vec![Step::Event(body)]);
            assert_eq!(error(result), TrialError::ContextTooSmall, "{message}");
        }
    }

    #[test]
    fn nobody_waits_forever() {
        let word = || event(&json!({ "content": "word" }));
        let short = |first_token, next_token| Timing {
            first_token: at(first_token),
            next_token: at(next_token),
            ..timing()
        };
        // Before the first token, in the middle, and only with signs of life
        let pings = std::iter::repeat_n(
            [Step::Raw(": ping\n\n".to_owned()), Step::Wait(at(20))],
            500,
        );
        for (steps, timing) in [
            (vec![Step::Hang], short(300, 20_000)),
            (vec![word(), Step::Hang], short(20_000, 300)),
            (pings.flatten().collect(), short(300, 20_000)),
        ] {
            let chat = FakeChat::new(move |_| Script {
                code: 200,
                steps: steps.clone(),
            });
            let start = Instant::now();
            let result = ask_with(&chat, timing, &Cancel::default());
            assert_eq!(error(result), TrialError::Silent);
            assert!(start.elapsed() < at(8000), "{:?}", start.elapsed());
        }
        let nobody = Chat {
            port: crate::fake_launchd::free_port(),
            model: String::new(),
            switch: None,
            timing: timing(),
        };
        let result = nobody.ask(&[], wish(1), &Cancel::default());
        assert_eq!(error(result), TrialError::Broken);
    }

    #[test]
    fn a_cancellation_closes_the_connection() {
        let word = || event(&json!({ "content": "word" }));
        // Before anything has arrived, after the head of the answer, and in the middle of it
        let talks = std::iter::repeat_n([word(), Step::Wait(at(5))], 10_000);
        for steps in [
            vec![Step::Hang],
            vec![Step::Raw(": ping\n\n".to_owned()), Step::Hang],
            vec![word(), Step::Hang],
            talks.flatten().collect(),
        ] {
            let chat = FakeChat::new(move |_| Script {
                code: 200,
                steps: steps.clone(),
            });
            let cancel = Cancel::default();
            let (result, cancelled) = thread::scope(|scope| {
                let test = scope.spawn(|| ask_with(&chat, timing(), &cancel));
                thread::sleep(at(150));
                let cancelled = Instant::now();
                cancel.cancel();
                (test.join().unwrap(), cancelled)
            });
            assert_eq!(result, Err(Stop::Cancelled));
            assert!(cancelled.elapsed() < SECOND, "{:?}", cancelled.elapsed());
            while chat.closed().is_empty() {
                assert!(cancelled.elapsed() < SECOND);
                thread::sleep(at(1));
            }
            assert!(matches!(chat.closed()[..], [Closed::ByClient(_)]));
        }
        // It does not even begin if the user has cancelled it before.
        let chat = FakeChat::new(|_| Say::text("Hi").script(Dialect::LlamaServer, true));
        let cancel = Cancel::default();
        cancel.cancel();
        assert_eq!(ask_with(&chat, timing(), &cancel), Err(Stop::Cancelled));
        assert!(chat.asked().is_empty());
    }
}
