//! The questions about the speed. Their texts are always the same except for a random number at the
//! start, so results can be compared, and nothing of a text comes from the cache of the server.

use std::fmt::Write;
use std::hash::{BuildHasher, Hasher, RandomState};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::chat::{Reply, Wish};
use super::{Part, Run, Speed, Stop, TrialError, unless_cancelled};

const WARM_UP_TOKENS: u64 = 8;
const CODE_TOKENS: u64 = 256;
const LOG_TOKENS: u64 = 200;
/// The log has about 19,000 tokens for a model that has a token for each digit, like Qwen. With both
/// answers and some room for other models
pub(super) const LOG_CONTEXT: u64 = 24_000;

const CODE_QUESTION: &str = "Write a Python function that parses these records and returns the \
                             stations with faults. Explain it briefly.";
const LOG_QUESTION: &str = "Which line mentions an expired certificate? Give host, service and code. \
                            Then suggest three checks.";
const NEXT_QUESTION: &str = "Write a shell one-liner that finds such lines in a log file.";

const RECORDS: usize = 100;
const LOG_LINES: usize = 780;
const ODD_LINE: usize = 212;
/// What only the odd line contains, and what the question asks for
const ODD_VALUES: [&str; 3] = ["17", "vault", "503"];

/// How the model gets along with a long text
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[expect(
    clippy::large_enum_variant,
    reason = "there is only one in each result"
)]
pub enum LongText {
    Read {
        /// With the whole text to read
        first: Speed,
        /// Whether the answer names the one odd line. `None` if the model was cut off while it was
        /// still thinking
        found: Option<bool>,
        /// The second question to the same text. The server still knows it, as for an agent that
        /// goes on working.
        next: Speed,
    },
    /// The context of the model is too small for it.
    LeftOut { context: u64, needed: u64 },
}

/// Always has the same length, so not even a part of it can fit an earlier text.
fn random_number() -> String {
    // The standard library has no other source of random numbers. This one is for its hash maps.
    let number = RandomState::new().build_hasher().finish();
    format!("{:012}", number % 1_000_000_000_000)
}

/// About 3,000 tokens
fn records(number: &str) -> String {
    let mut text = format!("{number}\n");
    for i in 0..RECORDS {
        let (sensor, value, station) = (i * 37 % 101, i * 7919 % 1000, i % 13);
        let status = if i % 7 == 0 { "fault" } else { "ok" };
        let _ = writeln!(
            text,
            "Record {i}: sensor {sensor} reported {}.{} units at station {station}, status {status}.",
            value / 10,
            value % 10
        );
    }
    text
}

/// About 19,000 tokens. One line is different.
fn log(number: &str) -> String {
    const SERVICES: [&str; 4] = ["auth", "mail", "db", "proxy"];
    const CODES: [u32; 5] = [200, 200, 200, 404, 500];
    // Numbers that look random, but are the same in every test
    let mut state = 7_u32;
    let mut below = |limit: u32| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) % limit
    };
    let mut text = format!("{number}\n");
    for i in 0..LOG_LINES {
        if i == ODD_LINE {
            let _ = writeln!(
                text,
                "[{i:04}] host-17 service=vault latency=77ms code=503 note=certificate-expired"
            );
            continue;
        }
        let (host, latency) = (1 + below(40), 3 + below(898));
        let service = SERVICES[below(4) as usize];
        let code = CODES[below(5) as usize];
        let _ = writeln!(
            text,
            "[{i:04}] host-{host} service={service} latency={latency}ms code={code}"
        );
    }
    text
}

/// The thinking counts too: a model that cannot stop it may have no tokens left for the answer.
fn found(reply: &Reply) -> Option<bool> {
    let names_it = |text: &str| {
        let text = text.to_lowercase();
        ODD_VALUES.iter().all(|value| text.contains(value))
    };
    if names_it(reply.answer()) || names_it(&reply.thinking) || names_it(&reply.text) {
        return Some(true);
    }
    let was_thinking = reply.answer().is_empty() && reply.has_thought();
    (!was_thinking).then_some(false)
}

/// For an answer that nobody measures
fn greeting() -> [Value; 1] {
    [user("Say hi".to_owned())]
}

fn user(text: String) -> Value {
    json!({ "role": "user", "content": text })
}

fn quiet(max_tokens: u64) -> Wish<'static> {
    Wish {
        max_tokens,
        is_quiet: true,
        ..Wish::default()
    }
}

impl Run<'_> {
    /// The first answer after a start is slower than all others. It also shows whether the server
    /// accepts the way in which it is told that the model should not think.
    pub(super) fn warm_up(&mut self) -> Result<Reply, Stop> {
        self.begin(Part::WarmUp);
        let messages = greeting();
        match self.ask(&messages, quiet(WARM_UP_TOKENS)) {
            Err(Stop::Error(TrialError::Refused { .. })) if self.chat.switch.is_some() => {
                self.chat.switch = None;
                self.ask(&messages, quiet(WARM_UP_TOKENS))
            }
            result => result,
        }
    }

    /// While the Mac was cooling down, the server may have given the memory of the model back. Loading it
    /// again does not belong to the speed of an answer.
    pub(super) fn wake(&self) -> Result<(), Stop> {
        let (server, port) = (self.server.clone(), self.chat.port);
        if unless_cancelled(self.cancel, move || server.has_released(port))? {
            let reply = self
                .chat
                .ask(&greeting(), quiet(WARM_UP_TOKENS), self.cancel);
            reply.map_err(|stop| self.why(stop))?;
        }
        Ok(())
    }

    pub(super) fn short_text(&self) -> Result<Speed, Stop> {
        self.cool_down()?;
        self.begin(Part::ShortText);
        let text = records(&random_number()) + "\n" + CODE_QUESTION;
        let reply = self.ask(&[user(text)], quiet(CODE_TOKENS))?;
        Ok(reply.speed(true))
    }

    pub(super) fn long_text(&self) -> Result<LongText, Stop> {
        let context = self.context;
        let left_out = LongText::LeftOut {
            context,
            needed: LOG_CONTEXT,
        };
        if context < LOG_CONTEXT {
            return Ok(left_out);
        }
        match self.read_log() {
            // This model needs more tokens for the text than others.
            Err(Stop::Error(TrialError::ContextTooSmall)) => Ok(left_out),
            result => result,
        }
    }

    fn read_log(&self) -> Result<LongText, Stop> {
        self.cool_down()?;
        self.begin(Part::LongText);
        let text = log(&random_number()) + "\n" + LOG_QUESTION;
        let mut messages = vec![user(text)];
        let first = self.ask(&messages, quiet(LOG_TOKENS))?;
        messages.push(first.as_message());
        messages.push(user(NEXT_QUESTION.to_owned()));
        // At once, like an agent, so the Mac is as warm as the long text has made it.
        self.begin(Part::NextQuestion);
        let next = self.ask(&messages, quiet(LOG_TOKENS))?;
        Ok(LongText::Read {
            first: first.speed(true),
            found: found(&first),
            next: next.speed(false),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_only_differ_in_their_first_line() {
        for text in [records, log] {
            let (one, other) = (text(&random_number()), text(&random_number()));
            let ((number, rest), (other, same)) = (
                one.split_once('\n').unwrap(),
                other.split_once('\n').unwrap(),
            );
            assert_eq!(rest, same);
            assert_ne!(number, other);
            assert_eq!((number.len(), other.len()), (12, 12));
        }
    }

    #[test]
    fn only_one_line_of_the_log_is_odd() {
        let log = log("0");
        assert_eq!(log.lines().count(), 1 + LOG_LINES);
        for value in ["vault", "code=503", "certificate-expired"] {
            let lines: Vec<&str> = log.lines().filter(|line| line.contains(value)).collect();
            assert_eq!(lines.len(), 1, "{value}: {lines:?}");
            assert!(lines[0].starts_with("[0212] host-17 "));
        }
        // As long as in the tests by hand (39,304 and 6,635 characters), where Qwen had 19,000 and
        // 3,000 tokens
        assert!((38_500..40_500).contains(&log.len()), "{}", log.len());
        let records = records("0");
        assert!(
            records.contains(
                "\nRecord 7: sensor 57 reported 43.3 units at station 7, status fault.\n"
            )
        );
        assert!((6_500..6_800).contains(&records.len()), "{}", records.len());
    }
}
