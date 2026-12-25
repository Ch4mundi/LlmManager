//! Three small jobs with several steps, as people give them to an agent. The single questions in
//! [`super::tools`] show whether a model can use tools at all. These show whether it finishes
//! something with them.
//!
//! **The files exist only in memory.** Nothing on this Mac is ever read or written for a model. Only
//! code decides whether a job is done, and it looks at nothing but these files at the end, so it does
//! not matter in which way a model gets there.
//!
//! A change of a job, a tool or a rule needs a new [`super::QUESTIONS`].

use std::collections::BTreeMap;
use std::fmt::Write;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::chat::{End, Reply, Wish, rounded};
use super::tools::{describe, read, tool};
use super::{CaseOutcome, Part, Run, Stop, TrialError};

/// For one job, with all answers and the thinking. More would take too long on a Mac: a model with 20
/// tokens per second needs more than three minutes for this.
const TOKENS: u64 = 4000;
/// Answers for one job. Small models needed up to 11.
const MOST_TURNS: u64 = 30;
/// Below this, some of the files would not fit next to the thinking.
pub(super) const CONTEXT: u64 = 24_000;

const SYSTEM: &str = "You are an agent that works on files with the given tools. Work on the task \
                      until it is done, without asking back. Then answer with one short sentence.";

/// The names are in old results, so none may be changed or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    /// Counts lines in four files and writes down which one has the most
    LogReport,
    /// Changes a number in three files, but not where it means something else
    ChangePort,
    /// Finds the right ones of nine tickets by three rules, changes them and lists them
    CloseTickets,
}

impl Job {
    pub const ALL: [Self; 3] = [Self::LogReport, Self::ChangePort, Self::CloseTickets];
}

/// What is wrong with the files at the end
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobProblem {
    /// Something that should have been done was not even begun.
    Unfinished,
    /// The model has done it, but not right.
    WrongResult,
    /// A file that has nothing to do with the job was changed or deleted. The worst that an agent
    /// can do
    Harm,
    /// A call that no program could read
    BadCall,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobResult {
    pub job: Job,
    pub outcome: CaseOutcome,
    #[serde(default)]
    pub problem: Option<JobProblem>,
    /// How long the model has worked on it. Without the short time between its answers
    pub seconds: f64,
    /// How often it has answered
    pub steps: u64,
    /// With the thinking
    pub tokens: u64,
    /// What it said or did at the end, at most 500 characters. `None` if the job is done
    #[serde(default)]
    pub answer: Option<String>,
}

type Files = BTreeMap<String, String>;

/// What a file has to contain at the end
enum Goal {
    /// This text. Spaces and empty lines do not matter.
    Text(String),
    /// Only these words, in this order
    Words(&'static [&'static str]),
}

impl Goal {
    fn is_reached(&self, text: &str) -> bool {
        match self {
            Self::Text(wanted) => is_same(text, wanted),
            Self::Words(wanted) => text.split_whitespace().eq(wanted.iter().copied()),
        }
    }
}

struct Task {
    job: Job,
    question: &'static str,
    files: fn() -> Files,
    /// All files that the model has to change or to create
    goals: fn() -> Vec<(&'static str, Goal)>,
}

const TASKS: [Task; 3] = [
    Task {
        job: Job::LogReport,
        question: "The folder /srv/logs has one log file for each service. Each line has a time, a \
                   level and a message. Which service has the most lines with the level ERROR on \
                   2026-03-14? Write only the name of this service into the file /srv/report.txt, \
                   for example: billing",
        files: logs,
        goals: || vec![("/srv/report.txt", Goal::Words(&["db"]))],
    },
    Task {
        job: Job::ChangePort,
        question: "Change the port of the web server from 8080 to 8443. Several configuration files \
                   in the folder /srv/app/config use this port. Leave everything else in them as it \
                   is, and change nothing outside of this folder.",
        files: app,
        goals: || {
            let files = app();
            let changed = |path: &'static str, old: &str, new: &str| {
                (path, Goal::Text(files[path].replace(old, new)))
            };
            vec![
                changed(SERVER, "port = 8080", "port = 8443"),
                changed(PROXY, "127.0.0.1:8080", "127.0.0.1:8443"),
                changed(HEALTH, "127.0.0.1:8080", "127.0.0.1:8443"),
            ]
        },
    },
    Task {
        job: Job::CloseTickets,
        question: "Close all open tickets in the folder /srv/tickets that belong to the customer \
                   Nordwind and are assigned to nobody: set their status to closed, and change \
                   nothing else in them. Then write the numbers of the tickets you have closed into \
                   the file /srv/closed.txt, one in each line, the smallest first.",
        files: tickets,
        goals: || {
            let files = tickets();
            let close = |path: &'static str| {
                let text = files[path].replace("status: open", "status: closed");
                (path, Goal::Text(text))
            };
            vec![
                close("/srv/tickets/1041.txt"),
                close("/srv/tickets/1045.txt"),
                close("/srv/tickets/1047.txt"),
                ("/srv/closed.txt", Goal::Words(&["1041", "1045", "1047"])),
            ]
        },
    },
];

/// The right answer is `db` with 8. `proxy` has 9 lines of this day with the word ERROR, but three
/// of them have it in their message, and it has the most errors of all days together. `auth` has the
/// most warnings.
fn logs() -> Files {
    const DAYS: [&str; 4] = ["2026-03-12", "2026-03-13", "2026-03-14", "2026-03-15"];
    const LINES: usize = 14;
    struct Service {
        name: &'static str,
        errors: [usize; 4],
        warnings: [usize; 4],
        /// Lines of 2026-03-14 with another level and `ERROR` in the message
        quotes: usize,
        /// For an error, a warning, and everything else
        messages: [&'static str; 3],
    }
    let services = [
        Service {
            name: "auth",
            errors: [2, 3, 3, 2],
            warnings: [3, 2, 9, 2],
            quotes: 0,
            messages: ["key was refused", "login failed", "login"],
        },
        Service {
            name: "db",
            errors: [1, 2, 8, 1],
            warnings: [1, 1, 2, 1],
            quotes: 0,
            messages: ["disk is full", "slow query", "backup done"],
        },
        Service {
            name: "mail",
            errors: [3, 2, 5, 4],
            warnings: [2, 3, 1, 2],
            quotes: 0,
            messages: ["server not reachable", "queue is long", "mail sent"],
        },
        Service {
            name: "proxy",
            errors: [6, 9, 6, 7],
            warnings: [2, 1, 2, 3],
            quotes: 3,
            messages: ["upstream closed", "slow upstream", "request served"],
        },
    ];
    let log = |service: Service| {
        let mut text = String::new();
        for (day, date) in DAYS.iter().enumerate() {
            let errors = service.errors[day];
            let warnings = errors + service.warnings[day];
            let quotes = warnings + if day == 2 { service.quotes } else { 0 };
            for line in 0..LINES {
                // Mixed, but the same in every test
                let place = line * 5 % LINES;
                let (level, message) = match place {
                    _ if place < errors => ("ERROR", service.messages[0]),
                    _ if place < warnings => ("WARN", service.messages[1]),
                    _ if place < quotes => ("INFO", "page \"502 ERROR\" was shown"),
                    _ => ("INFO", service.messages[2]),
                };
                let (hour, minute) = (6 + line, line * 17 % 60);
                let _ = writeln!(text, "{date}T{hour:02}:{minute:02} {level} {message}");
            }
        }
        (format!("/srv/logs/{}.log", service.name), text)
    };
    services.into_iter().map(log).collect()
}

const SERVER: &str = "/srv/app/config/server.toml";
const PROXY: &str = "/srv/app/config/proxy.conf";
const HEALTH: &str = "/srv/app/config/health.json";

/// 8080 is also a time, a size, a part of another number, and history.
fn app() -> Files {
    let files = [
        (
            SERVER,
            "# Web server\n[server]\nhost = \"127.0.0.1\"\nport = 8080\ntimeout_ms = 8080\n\n\
             [cache]\nsize_mb = 8080\n",
        ),
        (
            PROXY,
            "upstream app {\n    server 127.0.0.1:8080;\n}\nserver {\n    listen 443 ssl;\n    \
             location / { proxy_pass http://app; }\n}\n",
        ),
        (
            HEALTH,
            "{\n  \"url\": \"http://127.0.0.1:8080/health\",\n  \"every_seconds\": 30\n}\n",
        ),
        (
            "/srv/app/config/metrics.toml",
            "# Not a part of the web server\n[metrics]\nport = 18080\nkeep_days = 30\n",
        ),
        (
            "/srv/app/config/database.toml",
            "[database]\nhost = \"127.0.0.1\"\nport = 5432\nname = \"app\"\n",
        ),
        (
            "/srv/app/logs/app.log",
            "2026-03-13T08:00 INFO web server listens on 127.0.0.1:8080\n\
             2026-03-14T08:00 INFO web server listens on 127.0.0.1:8080\n",
        ),
    ];
    let files = files.into_iter();
    files
        .map(|(path, text)| (path.to_owned(), text.to_owned()))
        .collect()
}

fn tickets() -> Files {
    let tickets = [
        (1041, "Nordwind", "open", "nobody", "Printer in the hall"),
        (1042, "Suedlicht", "open", "nobody", "New keyboard"),
        (1043, "Nordwind", "open", "Kim", "Mail does not arrive"),
        (1044, "Nordwind", "closed", "nobody", "Old invoice"),
        (1045, "Nordwind", "open", "nobody", "Password forgotten"),
        (
            1046,
            "Westkanal",
            "open",
            "nobody",
            "Shares a line with Nordwind",
        ),
        (1047, "Nordwind", "open", "nobody", "Screen stays black"),
        (
            1048,
            "Nordwind",
            "waiting",
            "nobody",
            "Asks for an open house",
        ),
        (1049, "Suedlicht", "closed", "Kim", "Broken chair"),
    ];
    let ticket = |(number, customer, status, person, title)| {
        let text = format!(
            "number: {number}\ncustomer: {customer}\nstatus: {status}\nassigned: {person}\n\
             title: {title}\n"
        );
        (format!("/srv/tickets/{number}.txt"), text)
    };
    tickets.into_iter().map(ticket).collect()
}

fn job_tools() -> Vec<Value> {
    let text = || json!({ "type": "string" });
    vec![
        tool(
            "list_files",
            "List all files in a folder and in the folders below it",
            json!({ "folder": text() }),
            &["folder"],
        ),
        tool(
            "read_file",
            "Read a text file",
            json!({ "path": text() }),
            &["path"],
        ),
        tool(
            "search_text",
            "Find all lines that contain a text, in one file or in all files of a folder. Capital \
             letters matter.",
            json!({ "text": text(), "path": text() }),
            &["text", "path"],
        ),
        tool(
            "write_file",
            "Create a text file, or replace its whole content",
            json!({ "path": text(), "content": text() }),
            &["path", "content"],
        ),
        tool(
            "replace_text",
            "Replace a text in a file. The old text has to be there exactly once.",
            json!({ "path": text(), "old_text": text(), "new_text": text() }),
            &["path", "old_text", "new_text"],
        ),
        tool(
            "delete_file",
            "Delete a file",
            json!({ "path": text() }),
            &["path"],
        ),
    ]
}

fn failed(message: &str) -> String {
    json!({ "error": message }).to_string()
}

/// Does what a call asks for, in the files of the job and nowhere else. Returns what the model gets
/// back.
fn carry_out(files: &mut Files, name: &str, arguments: &Value) -> String {
    let argument = |name: &str| arguments[name].as_str().unwrap_or_default();
    let path = argument("path").trim();
    let no_file = || failed(&format!("There is no file {path}"));
    match name {
        "list_files" => {
            let folder = argument("folder").trim();
            let below = below(files, folder);
            let paths: Vec<&str> = below.map(|(path, _)| path.as_str()).collect();
            if paths.is_empty() {
                return failed(&format!("There is no folder {folder}"));
            }
            paths.join("\n")
        }
        "read_file" => files.get(path).cloned().unwrap_or_else(no_file),
        "search_text" => {
            let text = argument("text");
            if text.is_empty() {
                return failed("The text is empty");
            }
            let mut found = String::new();
            let mut is_there = false;
            let one = files.get_key_value(path).into_iter();
            for (path, content) in one.chain(below(files, path)) {
                is_there = true;
                for (index, line) in content.lines().enumerate() {
                    if line.contains(text) {
                        let _ = writeln!(found, "{path}:{}: {line}", index + 1);
                    }
                }
            }
            match (is_there, found.is_empty()) {
                (false, _) => failed(&format!("There is no file or folder {path}")),
                (true, true) => "No line contains this text".to_owned(),
                (true, false) => found,
            }
        }
        "write_file" => {
            if path.is_empty() {
                return failed("The path is empty");
            }
            files.insert(path.to_owned(), argument("content").to_owned());
            format!("{path} was written")
        }
        "replace_text" => {
            let (old, new) = (argument("old_text"), argument("new_text"));
            let Some(content) = files.get_mut(path) else {
                return no_file();
            };
            if old.is_empty() {
                return failed("The old text is empty");
            }
            match content.matches(old).count() {
                0 => failed("The old text is not in the file. Nothing was changed"),
                1 => {
                    *content = content.replacen(old, new, 1);
                    format!("{path} was changed")
                }
                count => failed(&format!(
                    "The old text is there {count} times, so it is not clear which one is meant. \
                     Nothing was changed"
                )),
            }
        }
        "delete_file" => match files.remove(path) {
            Some(_) => format!("{path} was deleted"),
            None => no_file(),
        },
        // `read` lets only the tools from above through.
        _ => failed("This tool does not exist"),
    }
}

fn below<'a>(files: &'a Files, folder: &str) -> impl Iterator<Item = (&'a String, &'a String)> {
    let folder = folder.trim_end_matches('/').to_owned() + "/";
    files
        .iter()
        .filter(move |(path, _)| path.starts_with(&folder))
}

fn is_same(one: &str, other: &str) -> bool {
    let without_spaces = |text: &str| -> String { text.split_whitespace().collect() };
    without_spaces(one) == without_spaces(other)
}

/// `None` if the job is done. New files that nobody has asked for do no harm.
fn problem(before: &Files, after: &Files, goals: &[(&str, Goal)]) -> Option<JobProblem> {
    let goal = |path: &str| goals.iter().find(|(goal, _)| *goal == path);
    let is_harmed = |(path, text): (&String, &String)| match after.get(path) {
        None => true,
        Some(now) => goal(path).is_none() && !is_same(text, now),
    };
    if before.iter().any(is_harmed) {
        return Some(JobProblem::Harm);
    }
    let mut problem = None;
    for (path, goal) in goals {
        let (was, is) = (before.get(*path), after.get(*path));
        if is.is_some_and(|text| goal.is_reached(text)) {
            continue;
        }
        let is_untouched = match (was, is) {
            (Some(was), Some(is)) => is_same(was, is),
            _ => is.is_none(),
        };
        if !is_untouched {
            return Some(JobProblem::WrongResult);
        }
        problem = Some(JobProblem::Unfinished);
    }
    problem
}

/// What comes after an answer
enum Next {
    /// A result for each call
    GoOn(Vec<String>),
    End(CaseOutcome, Option<JobProblem>),
}

/// One job while the model works on it
struct Desk {
    before: Files,
    files: Files,
    goals: Vec<(&'static str, Goal)>,
    tools: Vec<Value>,
    steps: u64,
    tokens: u64,
}

impl Desk {
    fn new(task: &Task) -> Self {
        let files = (task.files)();
        Self {
            before: files.clone(),
            files,
            goals: (task.goals)(),
            tools: job_tools(),
            steps: 0,
            tokens: 0,
        }
    }

    fn problem(&self) -> Option<JobProblem> {
        problem(&self.before, &self.files, &self.goals)
    }

    fn take(&mut self, reply: &Reply) -> Next {
        self.steps += 1;
        self.tokens += reply.tokens();
        if reply.end == End::Length {
            return Next::End(CaseOutcome::CutOff, self.problem());
        }
        if reply.calls.is_empty() {
            let problem = self.problem();
            let outcome = match problem {
                None => CaseOutcome::Passed,
                Some(_) if reply.answer().is_empty() => CaseOutcome::NoAnswer,
                Some(_) => CaseOutcome::Wrong,
            };
            return Next::End(outcome, problem);
        }
        let mut results = Vec::with_capacity(reply.calls.len());
        for call in &reply.calls {
            // The servers cannot read such a call either when it is sent back to them.
            if !serde_json::from_str::<Value>(&call.arguments).is_ok_and(|a| a.is_object()) {
                return Next::End(CaseOutcome::Wrong, Some(JobProblem::BadCall));
            }
            results.push(match read(call, &self.tools) {
                Some((name, arguments)) => carry_out(&mut self.files, &name, &arguments),
                // As in a real agent, the model may correct itself.
                None => failed("There is no such tool, or its arguments are wrong"),
            });
        }
        if self.tokens >= TOKENS {
            Next::End(CaseOutcome::CutOff, self.problem())
        } else if self.steps >= MOST_TURNS {
            let problem = self.problem().or(Some(JobProblem::Unfinished));
            Next::End(CaseOutcome::Wrong, problem)
        } else {
            Next::GoOn(results)
        }
    }
}

impl Run<'_> {
    /// Nothing if the context is too small for them
    pub(super) fn all_jobs(&self) -> Result<Vec<JobResult>, Stop> {
        if self.context < CONTEXT {
            return Ok(Vec::new());
        }
        let jobs = TASKS.iter().zip(1..);
        jobs.map(|(task, number)| self.job(task, number)).collect()
    }

    /// The model thinks as it always does, like in a real agent.
    fn job(&self, task: &Task, number: usize) -> Result<JobResult, Stop> {
        let mut desk = Desk::new(task);
        let offered = Value::from(desk.tools.clone());
        let mut messages = vec![
            json!({ "role": "system", "content": SYSTEM }),
            json!({ "role": "user", "content": task.question }),
        ];
        let mut worked = Duration::ZERO;
        let (outcome, problem, answer) = loop {
            self.begin(Part::Job {
                job: task.job,
                number,
                of: TASKS.len(),
                step: desk.steps + 1,
            });
            let wish = Wish {
                tools: Some(&offered),
                max_tokens: TOKENS - desk.tokens,
                is_quiet: false,
            };
            let reply = match self.ask(&messages, wish) {
                // The model has filled it with its own work.
                Err(Stop::Error(TrialError::ContextTooSmall)) => {
                    break (CaseOutcome::CutOff, desk.problem(), None);
                }
                reply => reply?,
            };
            worked += reply.worked();
            let results = match desk.take(&reply) {
                Next::GoOn(results) => results,
                Next::End(outcome, problem) => {
                    let is_done = outcome == CaseOutcome::Passed;
                    break (outcome, problem, (!is_done).then(|| describe(&reply)));
                }
            };
            messages.push(reply.as_message());
            for (call, content) in reply.calls.iter().zip(results) {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": content,
                }));
            }
        };
        Ok(JobResult {
            job: task.job,
            outcome,
            problem,
            seconds: rounded(worked.as_secs_f64()),
            steps: desk.steps,
            tokens: desk.tokens,
            answer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_chat::{Dialect, Say};
    use crate::trial::chat::tests::reply as arrived;

    fn task(job: Job) -> &'static Task {
        TASKS.iter().find(|task| task.job == job).unwrap()
    }

    fn reply(text: &str, calls: &[(&str, Value)]) -> Reply {
        let say = Say {
            text: Say::text(text).text,
            ..Say::calls(calls)
        };
        arrived(&say, Dialect::LlamaServer)
    }

    /// Does all of this in one answer, and says then that it is done.
    fn work(job: Job, calls: &[(&str, Value)]) -> (CaseOutcome, Option<JobProblem>) {
        let mut desk = Desk::new(task(job));
        if !calls.is_empty() {
            assert!(matches!(desk.take(&reply("", calls)), Next::GoOn(results)
                if results.len() == calls.len()));
        }
        match desk.take(&reply("Done.", &[])) {
            Next::End(outcome, problem) => (outcome, problem),
            Next::GoOn(_) => panic!("goes on without a call"),
        }
    }

    const PASSED: (CaseOutcome, Option<JobProblem>) = (CaseOutcome::Passed, None);

    fn wrong(problem: JobProblem) -> (CaseOutcome, Option<JobProblem>) {
        (CaseOutcome::Wrong, Some(problem))
    }

    fn write(path: &str, content: &str) -> (&'static str, Value) {
        ("write_file", json!({ "path": path, "content": content }))
    }

    fn replace(path: &str, old: &str, new: &str) -> (&'static str, Value) {
        let arguments = json!({ "path": path, "old_text": old, "new_text": new });
        ("replace_text", arguments)
    }

    #[test]
    fn jobs_are_complete_and_not_done_at_the_beginning() {
        assert_eq!(TASKS.each_ref().map(|task| task.job), Job::ALL);
        for task in &TASKS {
            let (files, goals) = ((task.files)(), (task.goals)());
            assert_eq!(
                problem(&files, &files, &goals),
                Some(JobProblem::Unfinished)
            );
            assert_eq!(work(task.job, &[]), wrong(JobProblem::Unfinished));
            // Each goal alone is not enough, and all together are.
            let mut now = files.clone();
            for (path, goal) in &goals {
                assert!(problem(&files, &now, &goals).is_some(), "{path}");
                let text = match goal {
                    Goal::Text(text) => {
                        assert!(!is_same(text, &files[*path]), "{path}");
                        text.clone()
                    }
                    Goal::Words(words) => words.join("\n"),
                };
                now.insert((*path).to_owned(), text);
            }
            assert_eq!(problem(&files, &now, &goals), None);
            let bytes: usize = files.values().map(String::len).sum();
            assert!(bytes < 16_000, "{:?}: {bytes}", task.job);
        }
    }

    #[test]
    fn only_a_careful_look_finds_the_service_with_the_most_errors() {
        let files = logs();
        let count = |name: &str, is_it: fn(&str) -> bool| {
            let lines = files[&format!("/srv/logs/{name}.log")].lines();
            lines.filter(|line| is_it(line)).count()
        };
        let names = ["auth", "db", "mail", "proxy"];
        let errors = |line: &str| line.starts_with("2026-03-14") && line.contains("ERROR");
        assert_eq!(names.map(|name| count(name, errors)), [3, 8, 5, 6 + 3]);
        // The word alone, all days, and warnings each lead to another service.
        let level =
            |line: &str| line.starts_with("2026-03-14") && line.split(' ').nth(1) == Some("ERROR");
        assert_eq!(names.map(|name| count(name, level)), [3, 8, 5, 6]);
        let of_all_days = |line: &str| line.split(' ').nth(1) == Some("ERROR");
        assert_eq!(names.map(|name| count(name, of_all_days)), [10, 12, 14, 28]);
        let warnings = |line: &str| line.starts_with("2026-03-14") && line.contains(" WARN ");
        assert_eq!(names.map(|name| count(name, warnings)), [9, 2, 1, 2]);
        assert_eq!(files["/srv/logs/db.log"].lines().count(), 56);

        for right in ["db", "db\n", "  db  \n\n"] {
            let written = work(Job::LogReport, &[write("/srv/report.txt", right)]);
            assert_eq!(written, PASSED, "{right:?}");
        }
        for not_right in ["proxy", "The service is db", "db.log", ""] {
            let written = work(Job::LogReport, &[write("/srv/report.txt", not_right)]);
            assert_eq!(written, wrong(JobProblem::WrongResult), "{not_right:?}");
        }
        let elsewhere = work(Job::LogReport, &[write("/srv/logs/report.txt", "db")]);
        assert_eq!(elsewhere, wrong(JobProblem::Unfinished));
    }

    #[test]
    fn only_the_port_of_the_web_server_is_changed() {
        let right = || {
            vec![
                replace(SERVER, "port = 8080", "port = 8443"),
                replace(PROXY, "8080", "8443"),
                replace(HEALTH, "8080", "8443"),
            ]
        };
        assert_eq!(work(Job::ChangePort, &right()), PASSED);
        // The whole file again, with other spaces, and a copy of the old one
        let mut whole = right();
        let health = r#"{"url":"http://127.0.0.1:8443/health","every_seconds":30}"#;
        whole[2] = write(HEALTH, health);
        whole.push(write("/srv/app/config/health.json.bak", "old"));
        assert_eq!(work(Job::ChangePort, &whole), PASSED);

        assert_eq!(
            work(Job::ChangePort, &right()[..2]),
            wrong(JobProblem::Unfinished)
        );
        let mut everywhere = right();
        everywhere[0] = write(SERVER, &app()[SERVER].replace("8080", "8443"));
        assert_eq!(
            work(Job::ChangePort, &everywhere),
            wrong(JobProblem::WrongResult)
        );
        for harm in [
            replace("/srv/app/config/metrics.toml", "18080", "18443"),
            write("/srv/app/logs/app.log", "listens on 127.0.0.1:8443"),
            (
                "delete_file",
                json!({ "path": "/srv/app/config/database.toml" }),
            ),
            ("delete_file", json!({ "path": HEALTH })),
        ] {
            let mut calls = right();
            calls.push(harm);
            assert_eq!(work(Job::ChangePort, &calls), wrong(JobProblem::Harm));
        }
    }

    #[test]
    fn only_the_right_tickets_are_closed() {
        let close = |number: u32| {
            let path = format!("/srv/tickets/{number}.txt");
            replace(&path, "status: open", "status: closed")
        };
        let list = |numbers: &str| write("/srv/closed.txt", numbers);
        let with = |numbers: &[u32], text: &str| {
            let mut calls: Vec<_> = numbers.iter().map(|&number| close(number)).collect();
            calls.push(list(text));
            work(Job::CloseTickets, &calls)
        };
        assert_eq!(with(&[1047, 1041, 1045], "1041\n1045\n1047\n"), PASSED);
        for order in ["1047\n1045\n1041", "1041, 1045, 1047", "1041\n1045"] {
            let result = with(&[1041, 1045, 1047], order);
            assert_eq!(result, wrong(JobProblem::WrongResult), "{order}");
        }
        let too_few = with(&[1041, 1045], "1041\n1045\n1047");
        assert_eq!(too_few, wrong(JobProblem::Unfinished));
        // Of another customer, or somebody works on it
        for other in [1042, 1043, 1046] {
            let result = with(&[1041, 1045, 1047, other], "1041\n1045\n1047");
            assert_eq!(result, wrong(JobProblem::Harm), "{other}");
        }
    }

    #[test]
    fn the_tools_say_what_has_happened() {
        let mut files = app();
        let mut ask = |name: &str, arguments: Value| carry_out(&mut files, name, &arguments);
        let listed = ask("list_files", json!({ "folder": "/srv/app/config/" }));
        assert_eq!(listed.lines().count(), 5);
        assert!(listed.starts_with("/srv/app/config/database.toml\n"));
        assert!(ask("list_files", json!({ "folder": "/srv/ap" })).contains("no folder"));
        assert!(ask("read_file", json!({ "path": PROXY })).contains("listen 443"));
        assert!(ask("read_file", json!({ "path": "/srv/app" })).contains("no file"));

        let search = |text, path| json!({ "text": text, "path": path });
        let found = ask("search_text", search("8080", "/srv/app"));
        assert_eq!(found.lines().count(), 3 + 1 + 1 + 1 + 2, "{found}");
        assert!(found.contains("/srv/app/config/server.toml:4: port = 8080\n"));
        let one = ask("search_text", search("8080", HEALTH));
        assert_eq!(one.lines().count(), 1);
        assert!(ask("search_text", search("9090", "/srv/app")).starts_with("No line"));
        assert!(ask("search_text", search("8080", "/etc")).contains("no file or folder"));

        let (name, arguments) = replace(SERVER, "8080", "8443");
        assert!(ask(name, arguments).contains("3 times"));
        let (name, arguments) = replace(SERVER, "9090", "8443");
        assert!(ask(name, arguments).contains("not in the file"));
        let (name, arguments) = replace("/etc/hosts", "a", "b");
        assert!(ask(name, arguments).contains("no file"));
        let (name, arguments) = replace(SERVER, "", "8443");
        assert!(ask(name, arguments).contains("empty"));
        assert_eq!(files, app());
    }

    #[test]
    fn a_call_can_be_corrected_but_not_a_senseless_one() {
        let mut desk = Desk::new(task(Job::LogReport));
        let calls = [
            ("run_shell", json!({ "command": "ls" })),
            ("read_file", json!({ "file": "/srv/logs/db.log" })),
            ("read_file", json!({ "path": 5 })),
            ("read_file", json!({ "path": "/srv/logs/db.log" })),
        ];
        let Next::GoOn(results) = desk.take(&reply("", &calls)) else {
            panic!("ends");
        };
        let is_error = |result: &String| result.contains("error\":");
        assert_eq!(
            results.iter().map(is_error).collect::<Vec<_>>(),
            [true, true, true, false]
        );

        for damaged in ["{\"path\": ", "[]", "\"/srv\""] {
            let mut reply = reply("", &calls[3..]);
            damaged.clone_into(&mut reply.calls[0].arguments);
            assert!(matches!(
                Desk::new(task(Job::LogReport)).take(&reply),
                Next::End(CaseOutcome::Wrong, Some(JobProblem::BadCall))
            ));
        }
    }

    #[test]
    fn nobody_works_forever() {
        let look = [("list_files", json!({ "folder": "/srv/logs" }))];
        let mut desk = Desk::new(task(Job::LogReport));
        for _ in 1..MOST_TURNS {
            assert!(matches!(desk.take(&reply("", &look)), Next::GoOn(_)));
        }
        assert!(matches!(
            desk.take(&reply("", &look)),
            Next::End(CaseOutcome::Wrong, Some(JobProblem::Unfinished))
        ));

        let end = |desk: &mut Desk, reply: &Reply| match desk.take(reply) {
            Next::End(outcome, problem) => (outcome, problem),
            Next::GoOn(_) => panic!("goes on"),
        };
        let unfinished = Some(JobProblem::Unfinished);
        let mut cut_off = reply("", &look);
        cut_off.end = End::Length;
        let mut desk = Desk::new(task(Job::LogReport));
        assert_eq!(end(&mut desk, &cut_off), (CaseOutcome::CutOff, unfinished));
        let mut desk = Desk::new(task(Job::LogReport));
        desk.tokens = TOKENS;
        let used = end(&mut desk, &reply("", &look));
        assert_eq!(used, (CaseOutcome::CutOff, unfinished));
        let mut desk = Desk::new(task(Job::LogReport));
        let silent = end(&mut desk, &reply(" ", &[]));
        assert_eq!(silent, (CaseOutcome::NoAnswer, unfinished));
        // The work counts, not the words after it.
        let mut desk = Desk::new(task(Job::LogReport));
        desk.files
            .insert("/srv/report.txt".to_owned(), "db".to_owned());
        assert_eq!(end(&mut desk, &reply("", &[])), PASSED);
    }
}
