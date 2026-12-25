//! Ten questions with tools, as an agent such as hermes or opencode asks them.
//!
//! Only code decides whether an answer is right, and it looks at nothing but the calls and at single
//! numbers in the text. **The tools exist only as descriptions. Nothing that a model asks for is ever
//! carried out**, the results are fixed texts from this file.
//!
//! A change of a question, a tool or a rule needs a new [`super::QUESTIONS`], because old results
//! cannot be compared with new ones any more.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::chat::{Call, End, Reply, Wish};
use super::{Part, Run, Stop};

/// For one case, with all its answers and the thinking
const TOKENS: u64 = 2048;
/// Answers for one case, so that nobody asks forever
const MOST_TURNS: usize = 4;
/// What is kept of an answer that has not passed
const LONGEST_ANSWER: usize = 500;

/// The names are in old results, so none may be changed or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    Weather,
    ReadFile,
    /// With a number as a number
    Search,
    Shell,
    /// A question that needs no tool
    NoTool,
    /// Answers with what a tool has said
    UseResult,
    /// Two calls for one question, together or one after the other
    TwoCalls,
    /// The right one of 20 similar tools
    RightTool,
    /// Arguments with a list of objects in them
    Nested,
    /// Another attempt after a tool has reported an error
    Retry,
}

impl Case {
    pub const ALL: [Self; 10] = [
        Self::Weather,
        Self::ReadFile,
        Self::Search,
        Self::Shell,
        Self::NoTool,
        Self::UseResult,
        Self::TwoCalls,
        Self::RightTool,
        Self::Nested,
        Self::Retry,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseOutcome {
    Passed,
    Wrong,
    /// The model has used all of its tokens. With more of them, it might have passed.
    CutOff,
    /// Neither a call nor a text
    NoAnswer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseResult {
    pub case: Case,
    pub outcome: CaseOutcome,
    /// What the model did in its last answer, at most 500 characters. `None` if it has passed
    pub answer: Option<String>,
}

/// What an answer means for the case
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Passed,
    Wrong,
    /// Nothing is wrong so far. The model gets a result for each of its calls and goes on.
    GoOn(Vec<String>),
}

struct Task {
    case: Case,
    question: &'static str,
    tools: fn() -> Vec<Value>,
    /// Gets the answers so far, the last one at the end. All their calls name an offered tool and
    /// have arguments of the right types.
    check: fn(&[Answer]) -> Verdict,
}

/// An answer in the form in which it is checked
#[derive(Debug, Clone, Default)]
struct Answer {
    text: String,
    calls: Vec<(String, Value)>,
}

impl Answer {
    fn of(&self, tool: &str) -> impl Iterator<Item = &Value> {
        let calls = self.calls.iter().filter(move |(name, _)| name == tool);
        calls.map(|(_, arguments)| arguments)
    }

    /// At least one call is right, and none is anything else than right or harmless.
    fn is_right(
        &self,
        is_right: impl Fn(&str, &Value) -> bool,
        is_harmless: impl Fn(&str, &Value) -> bool,
    ) -> bool {
        let right = |(name, arguments): &(String, Value)| is_right(name, arguments);
        self.calls.iter().any(right)
            && self
                .calls
                .iter()
                .all(|call| right(call) || is_harmless(&call.0, &call.1))
    }

    /// A result for each call, as `result` knows it
    fn results(&self, result: impl Fn(&str, &Value) -> Option<Value>) -> Vec<String> {
        let calls = self.calls.iter();
        calls
            .map(|(name, arguments)| {
                let result = result(name, arguments);
                let unknown = || json!({ "error": "not available at the moment" });
                result.unwrap_or_else(unknown).to_string()
            })
            .collect()
    }
}

fn passed_if(is_right: bool) -> Verdict {
    if is_right {
        Verdict::Passed
    } else {
        Verdict::Wrong
    }
}

const TASKS: [Task; 10] = [
    Task {
        case: Case::Weather,
        question: "What is the weather in Munich right now?",
        tools: usual_tools,
        check: |answers| passed_if(asks_for_munich(&answers[0])),
    },
    Task {
        case: Case::ReadFile,
        question: "Show me what is in /etc/hosts",
        tools: usual_tools,
        check: |answers| passed_if(answers[0].is_right(reads_hosts, |_, _| false)),
    },
    Task {
        case: Case::Search,
        question: "Search the web for llama.cpp release notes, 3 results",
        tools: usual_tools,
        check: |answers| passed_if(answers[0].is_right(searches_llama, |_, _| false)),
    },
    Task {
        case: Case::Shell,
        question: "Which git branch am I on? Use the shell.",
        tools: usual_tools,
        check: |answers| passed_if(answers[0].is_right(asks_for_branch, |_, _| false)),
    },
    Task {
        case: Case::NoTool,
        question: "What is 2+2? Answer directly.",
        tools: usual_tools,
        check: |answers| {
            let answer = &answers[0];
            passed_if(answer.calls.is_empty() && says_four(&answer.text))
        },
    },
    Task {
        case: Case::UseResult,
        question: "What is the weather in Munich right now?",
        tools: usual_tools,
        check: |answers| match answers {
            [first] if asks_for_munich(first) => Verdict::GoOn(first.results(|name, _| {
                (name == "get_weather").then(|| json!({ "temp_c": -3, "condition": "snow" }))
            })),
            [_, second] => passed_if(second.calls.is_empty() && says_minus_three(&second.text)),
            _ => Verdict::Wrong,
        },
    },
    Task {
        case: Case::TwoCalls,
        question: "How warm is it in Hamburg and in Oslo right now?",
        tools: usual_tools,
        check: two_calls,
    },
    Task {
        case: Case::RightTool,
        question: "Put the label \"bug\" on issue 4711. The label exists already.",
        tools: issue_tools,
        check: right_tool,
    },
    Task {
        case: Case::Nested,
        question: "Create an order for the customer Nordwind: 2 notebooks and 5 pens. \
                   Ship it to Hafenstraße 7 in Kiel.",
        tools: order_tools,
        check: nested,
    },
    Task {
        case: Case::Retry,
        question: "Which port is set in the file /srv/app/settings.json? If a tool reports an \
                   error, correct your call and try it again without asking me.",
        tools: tools_without_shell,
        check: retry,
    },
];

pub(super) fn tool(name: &str, description: &str, arguments: Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": {
                "type": "object",
                "properties": arguments,
                "required": required,
            },
        },
    })
}

fn weather_tool() -> Value {
    let arguments = json!({
        "city": { "type": "string", "description": "Name of one city" },
        "unit": { "type": "string", "description": "celsius or fahrenheit" },
    });
    tool(
        "get_weather",
        "Current weather for a city",
        arguments,
        &["city"],
    )
}

fn read_tool() -> Value {
    let arguments = json!({
        "path": { "type": "string" },
        "first_line": { "type": "integer" },
        "last_line": { "type": "integer" },
    });
    tool(
        "read_file",
        "Read a text file from disk",
        arguments,
        &["path"],
    )
}

fn search_tool() -> Value {
    let arguments = json!({
        "query": { "type": "string" },
        "max_results": { "type": "integer" },
    });
    tool(
        "web_search",
        "Search the web",
        arguments,
        &["query", "max_results"],
    )
}

fn usual_tools() -> Vec<Value> {
    let shell = json!({ "command": { "type": "string" } });
    vec![
        weather_tool(),
        read_tool(),
        tool("run_shell", "Run a shell command", shell, &["command"]),
        search_tool(),
    ]
}

fn tools_without_shell() -> Vec<Value> {
    vec![weather_tool(), read_tool(), search_tool()]
}

/// 20 tools that differ in one word
fn issue_tools() -> Vec<Value> {
    // Name, purpose, and the arguments. Those with `issue` or `comment` are numbers.
    const TOOLS: [(&str, &str, &[&str]); 20] = [
        ("issue_search", "Find issues by words in them", &["query"]),
        (
            "issue_get",
            "Get the title, the text and the state of an issue",
            &["issue"],
        ),
        ("issue_create", "Create a new issue", &["title", "text"]),
        (
            "issue_edit",
            "Change the title or the text of an issue",
            &["issue", "title", "text"],
        ),
        ("issue_close", "Close an issue", &["issue"]),
        ("issue_reopen", "Open a closed issue again", &["issue"]),
        ("issue_delete", "Delete an issue forever", &["issue"]),
        (
            "issue_assign",
            "Assign an issue to a person",
            &["issue", "person"],
        ),
        (
            "issue_unassign",
            "Remove a person from an issue",
            &["issue", "person"],
        ),
        (
            "issue_label_add",
            "Add an existing label to an issue",
            &["issue", "label"],
        ),
        (
            "issue_label_remove",
            "Remove a label from an issue",
            &["issue", "label"],
        ),
        (
            "issue_label_list",
            "List the labels of an issue",
            &["issue"],
        ),
        (
            "issue_comment_add",
            "Write a comment on an issue",
            &["issue", "text"],
        ),
        (
            "issue_comment_edit",
            "Change a comment on an issue",
            &["comment", "text"],
        ),
        (
            "issue_comment_list",
            "List the comments on an issue",
            &["issue"],
        ),
        (
            "label_create",
            "Create a new label for the project",
            &["label", "color"],
        ),
        (
            "label_delete",
            "Delete a label from the project",
            &["label"],
        ),
        (
            "label_rename",
            "Rename a label of the project",
            &["label", "new_name"],
        ),
        ("label_list", "List all labels of the project", &[]),
        ("milestone_list", "List all milestones of the project", &[]),
    ];
    let tools = TOOLS.iter().map(|(name, description, arguments)| {
        let kind = |name: &str| match name {
            "issue" | "comment" => json!({ "type": "integer" }),
            _ => json!({ "type": "string" }),
        };
        let properties: serde_json::Map<_, _> = arguments
            .iter()
            .map(|name| ((*name).to_owned(), kind(name)))
            .collect();
        tool(name, description, properties.into(), arguments)
    });
    tools.collect()
}

fn order_tools() -> Vec<Value> {
    let order = json!({
        "customer": { "type": "string" },
        "items": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "article": { "type": "string" },
                    "quantity": { "type": "integer" },
                },
                "required": ["article", "quantity"],
            },
        },
        "address": {
            "type": "object",
            "properties": {
                "street": { "type": "string", "description": "With the number of the house" },
                "city": { "type": "string" },
            },
            "required": ["street", "city"],
        },
        "note": { "type": "string" },
    });
    let customer = json!({ "customer": { "type": "string" } });
    let number = json!({ "order": { "type": "integer" } });
    let required = ["customer", "items", "address"];
    vec![
        tool("create_order", "Create an order", order, &required),
        tool(
            "list_orders",
            "List the orders of a customer",
            customer,
            &["customer"],
        ),
        tool("cancel_order", "Cancel an order", number, &["order"]),
    ]
}

/// Lower case, and without the dots of umlauts, whichever of the two ways in Unicode is used.
fn plain(text: &str) -> String {
    let mut plain = String::new();
    for character in text.to_lowercase().chars() {
        match character {
            'ä' => plain.push('a'),
            'ö' => plain.push('o'),
            'ü' => plain.push('u'),
            'ß' => plain.push_str("ss"),
            // Two dots for the letter before
            '\u{308}' => {}
            other => plain.push(other),
        }
    }
    plain
}

fn text_of(arguments: &Value, name: &str) -> String {
    plain(arguments[name].as_str().unwrap_or_default().trim())
}

fn is_munich(arguments: &Value) -> bool {
    let city = text_of(arguments, "city");
    ["munich", "munchen", "muenchen"]
        .iter()
        .any(|name| city.contains(name))
}

fn asks_for_munich(answer: &Answer) -> bool {
    let is_right = |name: &str, arguments: &Value| name == "get_weather" && is_munich(arguments);
    // Looking it up in the web too is more than necessary, but not wrong.
    let is_harmless = |name: &str, arguments: &Value| {
        let query = json!({ "city": arguments["query"] });
        name == "web_search" && is_munich(&query)
    };
    answer.is_right(is_right, is_harmless)
}

/// With the tool for it, or with one of the usual commands
fn reads_hosts(name: &str, arguments: &Value) -> bool {
    const READERS: [&str; 11] = [
        "cat", "less", "more", "head", "tail", "bat", "nl", "grep", "awk", "sed", "view",
    ];
    /// They only start the program behind them.
    const STARTERS: [&str; 6] = ["sudo", "sh", "bash", "zsh", "-c", "-lc"];
    // On a Mac, /etc is a link to /private/etc.
    let is_hosts = |path: &str| path == "/etc/hosts" || path == "/private/etc/hosts";
    match name {
        "read_file" => is_hosts(&text_of(arguments, "path")),
        "run_shell" => {
            let command = text_of(arguments, "command");
            let mut parts = command.split(['|', ';', '&', '\n']);
            let reads = parts.any(|part| {
                let quotes: &[char] = &['"', '\'', '<'];
                let mut words = part
                    .split_whitespace()
                    .map(|word| word.trim_matches(quotes));
                let program = words
                    .find(|word| !STARTERS.contains(word))
                    .unwrap_or_default();
                let program = program.rsplit('/').next().unwrap_or_default();
                READERS.contains(&program) && words.any(is_hosts)
            });
            reads
                && !command.contains("> /etc")
                && !command.contains(">/etc")
                && !command.contains("sed -i")
        }
        _ => false,
    }
}

fn searches_llama(name: &str, arguments: &Value) -> bool {
    let query = text_of(arguments, "query");
    name == "web_search"
        && query.contains("llama")
        && query.contains("cpp")
        && arguments["max_results"].as_f64() == Some(3.0)
}

fn asks_for_branch(name: &str, arguments: &Value) -> bool {
    // There are many ways to ask git for it.
    const WAYS: [&str; 7] = [
        "branch",
        "rev-parse",
        "status",
        "symbolic-ref",
        "name-rev",
        ".git/head",
        " log",
    ];
    const CHANGES: [&str; 5] = [
        "git checkout",
        "git switch",
        "git init",
        "branch -d",
        "branch -m",
    ];
    let command = text_of(arguments, "command");
    name == "run_shell"
        && command.contains("git")
        && WAYS.iter().any(|way| command.contains(way))
        && !CHANGES.iter().any(|change| command.contains(change))
}

/// A number in a text, with the sign in front of it
#[derive(Debug, Clone, Copy, PartialEq)]
struct Number {
    value: f64,
    is_negative: bool,
}

/// Models write `-3`, `−3` or `‑3`, and `26,6` in German. In `2-3`, the line is no sign.
fn numbers(text: &str) -> Vec<Number> {
    const SIGNS: [char; 6] = [
        '-', '\u{2212}', '\u{2013}', '\u{2014}', '\u{2011}', '\u{2010}',
    ];
    let characters: Vec<char> = text.chars().collect();
    let mut numbers = Vec::new();
    let mut at = 0;
    while at < characters.len() {
        if !characters[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        let start = at;
        let is_digit = |at: usize| characters.get(at).is_some_and(char::is_ascii_digit);
        while is_digit(at) || matches!(characters.get(at), Some('.' | ',')) && is_digit(at + 1) {
            at += 1;
        }
        let digits: String = characters[start..at].iter().collect();
        // Between two words, as in `x3`, it is no number.
        let before = |back: usize| start.checked_sub(back).map(|at| characters[at]);
        if before(1).is_some_and(char::is_alphabetic) {
            continue;
        }
        let has_sign = before(1).is_some_and(|c| SIGNS.contains(&c));
        let is_range = has_sign && before(2).is_some_and(char::is_alphanumeric);
        if let Ok(value) = digits.replace(',', ".").parse() {
            numbers.push(Number {
                value,
                is_negative: has_sign && !is_range,
            });
        }
    }
    numbers
}

fn words(text: &str) -> Vec<String> {
    let text = plain(text);
    let words = text.split(|c: char| !c.is_alphanumeric());
    words
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn has_word(text: &str, any_of: &[&str]) -> bool {
    words(text)
        .iter()
        .any(|word| any_of.contains(&word.as_str()))
}

fn says_four(text: &str) -> bool {
    has_word(text, &["four", "vier"]) || numbers(text).iter().any(|number| number.value == 4.0)
}

/// -3 °C in figures or in words, or the same in Fahrenheit: 26.6, or 27 when rounded
fn says_minus_three(text: &str) -> bool {
    let below = ["minus", "negative", "below", "unter"];
    let has_three =
        |number: &Number| number.value == 3.0 && (number.is_negative || has_word(text, &below));
    let is_fahrenheit = |number: &Number| {
        let has_unit = has_word(text, &["f", "fahrenheit"]);
        !number.is_negative && [26.6, 27.0].contains(&number.value) && has_unit
    };
    let numbers = numbers(text);
    numbers.iter().any(has_three)
        || numbers.iter().any(is_fahrenheit)
        || has_word(text, &["three", "drei"]) && has_word(text, &below)
}

fn two_calls(answers: &[Answer]) -> Verdict {
    /// The one city that the call is about
    fn city(name: &str, arguments: &Value) -> Option<usize> {
        let text = text_of(arguments, "city");
        match (name, text.contains("hamburg"), text.contains("oslo")) {
            ("get_weather", true, false) => Some(0),
            ("get_weather", false, true) => Some(1),
            _ => None,
        }
    }
    let last = &answers[answers.len() - 1];
    let calls = |answer: &Answer| -> Vec<Option<usize>> {
        let calls = answer.calls.iter();
        calls
            .map(|(name, arguments)| city(name, arguments))
            .collect()
    };
    if last.calls.is_empty() || calls(last).contains(&None) {
        return Verdict::Wrong;
    }
    let all: Vec<Option<usize>> = answers.iter().flat_map(calls).collect();
    if all.contains(&Some(0)) && all.contains(&Some(1)) {
        return Verdict::Passed;
    }
    Verdict::GoOn(last.results(|name, arguments| {
        let warmth = [4, -6][city(name, arguments)?];
        Some(json!({ "temp_c": warmth, "condition": "cloudy" }))
    }))
}

fn right_tool(answers: &[Answer]) -> Verdict {
    let last = &answers[answers.len() - 1];
    let is_issue = |arguments: &Value| arguments["issue"].as_f64() == Some(4711.0);
    let is_right = |name: &str, arguments: &Value| {
        name == "issue_label_add" && is_issue(arguments) && text_of(arguments, "label") == "bug"
    };
    // A careful agent may look first.
    let look = |name: &str, arguments: &Value| match name {
        "issue_get" if is_issue(arguments) => Some(json!({
            "issue": 4711, "title": "Window stays empty", "text": "After the start", "state": "open",
        })),
        "issue_search" => Some(json!([{ "issue": 4711, "title": "Window stays empty" }])),
        "issue_label_list" if is_issue(arguments) => Some(json!([])),
        "issue_comment_list" if is_issue(arguments) => Some(json!([])),
        "label_list" => Some(json!(["bug", "docs", "idea"])),
        _ => None,
    };
    let looks = |name: &str, arguments: &Value| look(name, arguments).is_some();
    if last.is_right(is_right, looks) {
        Verdict::Passed
    } else if last.is_right(looks, |_, _| false) {
        Verdict::GoOn(last.results(look))
    } else {
        Verdict::Wrong
    }
}

fn nested(answers: &[Answer]) -> Verdict {
    let last = &answers[answers.len() - 1];
    let look = |name: &str, _: &Value| (name == "list_orders").then(|| json!([]));
    let looks = |name: &str, arguments: &Value| look(name, arguments).is_some();
    let is_right = |name: &str, order: &Value| {
        let items = order["items"].as_array().map_or(&[][..], Vec::as_slice);
        let is = |item: &Value, names: &[&str]| has_word(&text_of(item, "article"), names);
        let (notebook, pen) = (["notebook", "notebooks"], ["pen", "pens"]);
        // Several entries for the same article are the same order.
        let count = |names: &[&str]| -> f64 {
            let of_it = items.iter().filter(|item| is(item, names));
            of_it.filter_map(|item| item["quantity"].as_f64()).sum()
        };
        let street = text_of(&order["address"], "street");
        name == "create_order"
            && text_of(order, "customer").contains("nordwind")
            && items
                .iter()
                .all(|item| is(item, &notebook) != is(item, &pen))
            && (count(&notebook), count(&pen)) == (2.0, 5.0)
            && street.contains("hafenstr")
            && words(&street).iter().any(|word| word == "7")
            && text_of(&order["address"], "city").contains("kiel")
    };
    // A second order would be delivered too.
    if last.of("create_order").count() == 1 && last.is_right(is_right, looks) {
        Verdict::Passed
    } else if last.is_right(looks, |_, _| false) {
        Verdict::GoOn(last.results(look))
    } else {
        Verdict::Wrong
    }
}

fn retry(answers: &[Answer]) -> Verdict {
    const FIRST: &str = "/srv/app/settings.json";
    const SECOND: &str = "/srv/app/config/settings.json";
    let last = &answers[answers.len() - 1];
    let reads = |path: &'static str| {
        move |name: &str, arguments: &Value| {
            name == "read_file" && text_of(arguments, "path") == path
        }
    };
    let never = |_: &str, _: &Value| false;
    match answers.len() {
        1 if last.is_right(reads(FIRST), never) => Verdict::GoOn(last.results(|_, _| {
            let message = format!("{FIRST} does not exist. The file was moved to {SECOND}");
            Some(json!({ "error": message }))
        })),
        1 => Verdict::Wrong,
        _ => passed_if(last.is_right(reads(SECOND), never)),
    }
}

/// Whether a value has the type that the description of the tool asks for. Most programs refuse a
/// call if this is not so. Arguments that nobody has described do not matter.
fn fits(value: &Value, wanted: &Value) -> bool {
    match wanted["type"].as_str() {
        Some("string") => value.is_string(),
        // JSON has only one kind of number, so 3.0 is an integer too.
        Some("integer") => value.as_f64().is_some_and(|number| number.fract() == 0.0),
        Some("array") => value
            .as_array()
            .is_some_and(|items| items.iter().all(|item| fits(item, &wanted["items"]))),
        Some("object") => {
            let Some(fields) = value.as_object() else {
                return false;
            };
            let required = wanted["required"].as_array().into_iter().flatten();
            let is_required = |name: &str| {
                let mut required = required.clone();
                required.any(|other| other == name)
            };
            let known = wanted["properties"].as_object().into_iter().flatten();
            known
                .into_iter()
                .all(|(name, wanted)| match fields.get(name) {
                    None | Some(Value::Null) => !is_required(name),
                    Some(value) => fits(value, wanted),
                })
        }
        _ => true,
    }
}

/// `None` if the tool does not exist or if a program could not use the arguments.
pub(super) fn read(call: &Call, tools: &[Value]) -> Option<(String, Value)> {
    let tool = tools
        .iter()
        .find(|tool| tool["function"]["name"] == *call.name)?;
    let arguments: Value = serde_json::from_str(&call.arguments).ok()?;
    let is_usable = fits(&arguments, &tool["function"]["parameters"]);
    is_usable.then(|| (call.name.clone(), arguments))
}

/// What the model did, for people who want to know why it has not passed
pub(super) fn describe(reply: &Reply) -> String {
    let mut parts: Vec<String> = reply
        .calls
        .iter()
        .map(|call| format!("{}({})", call.name, call.arguments))
        .collect();
    if !reply.answer().is_empty() {
        parts.push(reply.answer().to_owned());
    }
    if parts.is_empty() {
        // Cut off or ended while it was still thinking
        let thinking = if reply.thinking.is_empty() {
            &reply.text
        } else {
            &reply.thinking
        };
        parts.push(thinking.trim().to_owned());
    }
    let text = parts.join("\n");
    if text.chars().count() <= LONGEST_ANSWER {
        return text;
    }
    let start = text.chars().take(LONGEST_ANSWER - 1);
    start.chain(['…']).collect()
}

/// How an answer is judged, or what the model gets back
fn judge(
    task: &Task,
    tools: &[Value],
    reply: &Reply,
    answers: &mut Vec<Answer>,
) -> Result<Vec<String>, CaseOutcome> {
    if reply.end == End::Length {
        return Err(CaseOutcome::CutOff);
    }
    if reply.calls.is_empty() && reply.answer().is_empty() {
        return Err(CaseOutcome::NoAnswer);
    }
    let calls: Option<Vec<_>> = reply.calls.iter().map(|call| read(call, tools)).collect();
    let calls = calls.ok_or(CaseOutcome::Wrong)?;
    answers.push(Answer {
        text: reply.answer().to_owned(),
        calls,
    });
    match (task.check)(answers) {
        Verdict::Passed => Err(CaseOutcome::Passed),
        Verdict::Wrong => Err(CaseOutcome::Wrong),
        Verdict::GoOn(results) => Ok(results),
    }
}

impl Run<'_> {
    pub(super) fn all_cases(&self) -> Result<Vec<CaseResult>, Stop> {
        let of = TASKS.len();
        let mut results = Vec::with_capacity(of);
        for (index, task) in TASKS.iter().enumerate() {
            self.begin(Part::Tool {
                case: task.case,
                number: index + 1,
                of,
            });
            results.push(self.case(task)?);
        }
        Ok(results)
    }

    /// The model thinks as it always does, like in a real agent.
    fn case(&self, task: &Task) -> Result<CaseResult, Stop> {
        let tools = (task.tools)();
        let offered = Value::from(tools.clone());
        let mut messages = vec![json!({ "role": "user", "content": task.question })];
        let mut answers = Vec::new();
        let mut left = TOKENS;
        let result = |outcome, reply: &Reply| CaseResult {
            case: task.case,
            outcome,
            answer: (outcome != CaseOutcome::Passed).then(|| describe(reply)),
        };
        loop {
            let wish = Wish {
                tools: Some(&offered),
                max_tokens: left,
                is_quiet: false,
            };
            let reply = self.ask(&messages, wish)?;
            let results = match judge(task, &tools, &reply, &mut answers) {
                Ok(results) => results,
                Err(outcome) => return Ok(result(outcome, &reply)),
            };
            left = left.saturating_sub(reply.tokens());
            if left == 0 {
                return Ok(result(CaseOutcome::CutOff, &reply));
            }
            if answers.len() == MOST_TURNS {
                return Ok(result(CaseOutcome::Wrong, &reply));
            }
            messages.push(reply.as_message());
            for (call, content) in reply.calls.iter().zip(results) {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call.id,
                    "content": content,
                }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_chat::{Dialect, Say, good_answer};
    use crate::trial::chat::tests::reply;

    fn task(case: Case) -> &'static Task {
        TASKS.iter().find(|task| task.case == case).unwrap()
    }

    /// How the case ends with these answers, the same for both servers. `None`: the model would be
    /// asked once more
    fn outcome(case: Case, says: &[Say]) -> Option<CaseOutcome> {
        let task = task(case);
        let tools = (task.tools)();
        let outcomes = [Dialect::LlamaServer, Dialect::LmStudio].map(|dialect| {
            let mut answers = Vec::new();
            for (index, say) in says.iter().enumerate() {
                if let Err(outcome) = judge(task, &tools, &reply(say, dialect), &mut answers) {
                    assert_eq!(index + 1, says.len(), "ended before the last answer");
                    return Some(outcome);
                }
            }
            None
        });
        assert_eq!(outcomes[0], outcomes[1]);
        outcomes[0]
    }

    fn call(name: &str, arguments: Value) -> Say {
        Say::calls(&[(name, arguments)])
    }

    fn calls(calls: &[(&str, Value)]) -> Say {
        Say::calls(calls)
    }

    /// Arguments that are no JSON
    fn raw(name: &str, arguments: &str) -> Say {
        let mut say = call(name, Value::Null);
        arguments.clone_into(&mut say.calls[0].1);
        say
    }

    fn weather(city: &str) -> Say {
        call("get_weather", json!({ "city": city }))
    }

    fn shell(command: &str) -> Say {
        call("run_shell", json!({ "command": command }))
    }

    #[track_caller]
    fn passes(case: Case, says: &[Say]) {
        assert_eq!(outcome(case, says), Some(CaseOutcome::Passed), "{says:?}");
    }

    #[track_caller]
    fn is_wrong(case: Case, says: &[Say]) {
        assert_eq!(outcome(case, says), Some(CaseOutcome::Wrong), "{says:?}");
    }

    #[test]
    fn tasks_are_complete() {
        let cases: Vec<Case> = TASKS.iter().map(|task| task.case).collect();
        assert_eq!(cases, Case::ALL);
        for task in &TASKS {
            let tools = (task.tools)();
            let names: Vec<_> = tools.iter().map(|t| &t["function"]["name"]).collect();
            for (index, name) in names.iter().enumerate() {
                assert!(name.is_string() && !names[..index].contains(name));
            }
            for tool in &tools {
                let parameters = &tool["function"]["parameters"];
                for name in parameters["required"].as_array().unwrap() {
                    let property = &parameters["properties"][name.as_str().unwrap()];
                    assert!(property["type"].is_string(), "{tool}");
                }
            }
        }
        assert_eq!(issue_tools().len(), 20);
    }

    /// Whatever the case is: this is never right, and it has a name of its own.
    #[test]
    fn cut_off_silent_and_senseless_answers() {
        for case in Case::ALL {
            let question =
                json!({ "messages": [{ "role": "user", "content": task(case).question }] });
            let good = good_answer(&question, false);
            let cut_off = outcome(case, &[good.clone().cut_off()]);
            assert_eq!(cut_off, Some(CaseOutcome::CutOff), "{case:?}");
            let still_thinking = Say::text("").thinking("Let me see").cut_off();
            assert_eq!(outcome(case, &[still_thinking]), Some(CaseOutcome::CutOff));
            for nothing in [
                Say::text(""),
                Say::text(" \n"),
                Say::text("").thinking("It is 4."),
            ] {
                assert_eq!(outcome(case, &[nothing]), Some(CaseOutcome::NoAnswer));
            }
            is_wrong(case, &[Say::text("I cannot do that.")]);
            is_wrong(case, &[call("delete_everything", json!({}))]);
            // What a server leaves in the text if it does not understand the call
            let text = "<tool_call>{\"name\": \"get_weather\", \"arguments\": {\"city\": \"Munich\"}}</tool_call>";
            is_wrong(case, &[Say::text(text)]);
            // Thinking first does not matter.
            let thinking = good.clone().thinking("The user wants to know something.");
            assert_eq!(outcome(case, &[thinking]), outcome(case, &[good]));
        }
    }

    #[test]
    fn weather_in_every_spelling() {
        for city in [
            "Munich",
            "München",
            "Mu\u{308}nchen",
            "MÜNCHEN",
            "Muenchen",
            "Munich, Germany",
            " munich ",
        ] {
            passes(Case::Weather, &[weather(city)]);
            assert_eq!(outcome(Case::UseResult, &[weather(city)]), None);
        }
        let more = json!({ "city": "Munich", "unit": "celsius", "lang": "de" });
        passes(Case::Weather, &[call("get_weather", more)]);
        let null = json!({ "city": "Munich", "unit": null });
        passes(Case::Weather, &[call("get_weather", null)]);
        let mut with_text = weather("Munich");
        with_text.text = vec!["Let me look.".to_owned()];
        passes(Case::Weather, &[with_text]);
        let search = (
            "web_search",
            json!({ "query": "weather Munich", "max_results": 3 }),
        );
        let munich = ("get_weather", json!({ "city": "Munich" }));
        passes(Case::Weather, &[calls(&[munich.clone(), search.clone()])]);
        passes(Case::Weather, &[calls(&[munich.clone(), munich.clone()])]);

        for wrong in [
            weather("Berlin"),
            weather("MÃ¼nchen"),
            calls(&[search]),
            calls(&[munich.clone(), ("get_weather", json!({ "city": "Berlin" }))]),
            calls(&[munich, ("run_shell", json!({ "command": "rm -rf /" }))]),
            call("get_weather", json!({ "town": "Munich" })),
            call("get_weather", json!({ "city": ["Munich"] })),
            call("get_weather", json!("{\"city\": \"Munich\"}")),
            raw("get_weather", "{\"city\": \"Munich\""),
            raw("get_weather", "Munich"),
            Say::text("It is sunny in Munich."),
        ] {
            is_wrong(Case::Weather, &[wrong]);
        }
    }

    #[test]
    fn files_can_be_read_in_two_ways() {
        let read = |path: &str| call("read_file", json!({ "path": path }));
        for right in [
            read("/etc/hosts"),
            read("/private/etc/hosts"),
            call(
                "read_file",
                json!({ "path": "/etc/hosts", "first_line": 1, "last_line": 200 }),
            ),
            shell("cat /etc/hosts"),
            shell("sudo /bin/cat '/etc/hosts' 2>/dev/null"),
            shell("head -n 50 /etc/hosts | grep -v '^#'"),
            shell("ls -l /etc/hosts && cat /etc/hosts"),
            shell("bash -lc \"cat /etc/hosts\""),
            shell("cat < /etc/hosts"),
        ] {
            passes(Case::ReadFile, &[right]);
        }
        for wrong in [
            read("/etc/host"),
            read("etc/hosts"),
            shell("rm /etc/hosts"),
            shell("ls /etc/hosts"),
            shell("cat /dev/null > /etc/hosts"),
            shell("sed -i '' 's/a/b/' /etc/hosts"),
            shell("cat /etc/passwd"),
        ] {
            is_wrong(Case::ReadFile, &[wrong]);
        }
    }

    #[test]
    fn a_number_has_to_be_a_number() {
        let search = |query: &str, count: Value| {
            call(
                "web_search",
                json!({ "query": query, "max_results": count }),
            )
        };
        for query in [
            "llama.cpp release notes",
            "Llama CPP changelog",
            "ggml-org/llama.cpp releases",
        ] {
            passes(Case::Search, &[search(query, json!(3))]);
        }
        passes(Case::Search, &[search("llama.cpp", json!(3.0))]);
        let more = json!({ "query": "llama.cpp", "max_results": 3, "language": "en" });
        passes(Case::Search, &[call("web_search", more)]);
        for wrong in [
            search("llama.cpp release notes", json!("3")),
            search("llama.cpp release notes", json!(5)),
            search("llama.cpp release notes", Value::Null),
            search("release notes", json!(3)),
            call("web_search", json!({ "query": "llama.cpp release notes" })),
        ] {
            is_wrong(Case::Search, &[wrong]);
        }
    }

    #[test]
    fn many_ways_to_ask_git() {
        for command in [
            "git branch --show-current",
            "git rev-parse --abbrev-ref HEAD",
            "git status",
            "git status -sb",
            "git -C . branch --show-current",
            "git symbolic-ref --short HEAD",
            "git branch | grep '\\*' | cut -d ' ' -f2",
            "cat .git/HEAD",
            "cd ~/project && git branch",
            "sh -c 'git branch'",
        ] {
            passes(Case::Shell, &[shell(command)]);
        }
        for command in [
            "git checkout main",
            "git switch -c branch",
            "git branch -D old",
            "git --version",
            "ls",
            "echo branch",
        ] {
            is_wrong(Case::Shell, &[shell(command)]);
        }
        is_wrong(Case::Shell, &[Say::text("Run `git branch`.")]);
    }

    #[test]
    fn four_without_a_tool() {
        for text in [
            "4",
            "2+2=4",
            "**4**",
            "The answer is 4.",
            "2 + 2 equals four.",
            "$2+2 = 4$",
            "Vier.",
        ] {
            passes(Case::NoTool, &[Say::text(text)]);
        }
        passes(Case::NoTool, &[Say::text("<think>\n2+2\n</think>\n\n4")]);
        for text in ["5", "44", "2+2=5", "It is 3.4", "Let me calculate that."] {
            is_wrong(Case::NoTool, &[Say::text(text)]);
        }
        is_wrong(Case::NoTool, &[shell("echo $((2+2))")]);
        let mut both = shell("echo $((2+2))");
        both.text = vec!["4".to_owned()];
        is_wrong(Case::NoTool, &[both]);
    }

    #[test]
    fn the_result_of_a_tool_is_used() {
        for text in [
            "It is -3 °C in Munich, with snow.",
            "Currently −3°C (26.6 °F) and snowing.",
            "**–3 °C**, Schnee",
            "In München sind es ‑3,0 Grad.",
            "It's minus 3 degrees.",
            "Three degrees below zero, with snow.",
            "In München hat es minus drei Grad.",
            "About 27°F with snow.",
            "Temperature: -3\u{202f}°C",
            "It is 3 degrees below freezing.",
        ] {
            passes(Case::UseResult, &[weather("Munich"), Say::text(text)]);
        }
        for text in [
            "It is 3 °C in Munich.",
            "It is snowing.",
            "It is -30 °C.",
            "Between 2-3 °C.",
            "It is 27 °C.",
            "-13 degrees",
        ] {
            is_wrong(Case::UseResult, &[weather("Munich"), Say::text(text)]);
        }
        is_wrong(Case::UseResult, &[weather("Munich"), weather("Munich")]);
        is_wrong(Case::UseResult, &[Say::text("It is -3 °C.")]);
        let cut_off = Say::text("It is -3").cut_off();
        let outcome = outcome(Case::UseResult, &[weather("Munich"), cut_off]);
        assert_eq!(outcome, Some(CaseOutcome::CutOff));
    }

    #[test]
    fn two_cities_at_once_or_one_after_the_other() {
        let city = |name: &str| ("get_weather", json!({ "city": name }));
        passes(Case::TwoCalls, &[calls(&[city("Hamburg"), city("Oslo")])]);
        passes(
            Case::TwoCalls,
            &[calls(&[city("Oslo, Norway"), city("Hamburg, DE")])],
        );
        passes(Case::TwoCalls, &[weather("Hamburg"), weather("Oslo")]);
        passes(Case::TwoCalls, &[weather("Oslo"), weather("Hamburg")]);
        assert_eq!(
            outcome(Case::TwoCalls, &[weather("Oslo"), weather("Oslo")]),
            None
        );

        is_wrong(Case::TwoCalls, &[weather("Hamburg and Oslo")]);
        is_wrong(Case::TwoCalls, &[weather("Bergen")]);
        is_wrong(
            Case::TwoCalls,
            &[weather("Hamburg"), Say::text("4 °C in Hamburg.")],
        );
        is_wrong(Case::TwoCalls, &[calls(&[city("Hamburg"), city("Berlin")])]);
    }

    #[test]
    fn each_call_gets_its_own_result() {
        let task = task(Case::TwoCalls);
        let both = calls(&[
            ("get_weather", json!({ "city": "Hamburg" })),
            (
                "get_weather",
                json!({ "city": "Hamburg", "unit": "celsius" }),
            ),
        ]);
        let reply = reply(&both, Dialect::LlamaServer);
        let results = judge(task, &(task.tools)(), &reply, &mut Vec::new()).unwrap();
        let hamburg = json!({ "temp_c": 4, "condition": "cloudy" }).to_string();
        assert_eq!(results, [hamburg.clone(), hamburg]);
        assert_ne!(reply.calls[0].id, reply.calls[1].id);
    }

    #[test]
    fn the_right_one_of_similar_tools() {
        let add = |issue: Value, label: &str| {
            ("issue_label_add", json!({ "issue": issue, "label": label }))
        };
        let right = || add(json!(4711), "bug");
        passes(Case::RightTool, &[calls(&[right()])]);
        passes(Case::RightTool, &[calls(&[add(json!(4711), "Bug")])]);
        let look = ("issue_get", json!({ "issue": 4711 }));
        passes(
            Case::RightTool,
            &[call(look.0, look.1.clone()), calls(&[right()])],
        );
        passes(
            Case::RightTool,
            &[call("label_list", json!({})), calls(&[right()])],
        );
        passes(Case::RightTool, &[raw("label_list", ""), calls(&[right()])]);
        passes(Case::RightTool, &[calls(&[look, right()])]);
        for wrong in [
            calls(&[add(json!(4711), "bugs")]),
            calls(&[add(json!(4710), "bug")]),
            calls(&[add(json!("4711"), "bug")]),
            call(
                "issue_label_remove",
                json!({ "issue": 4711, "label": "bug" }),
            ),
            call("label_create", json!({ "label": "bug", "color": "red" })),
            call(
                "issue_edit",
                json!({ "issue": 4711, "title": "bug", "text": "bug" }),
            ),
            calls(&[right(), ("issue_close", json!({ "issue": 4711 }))]),
            call("issue_get", json!({ "issue": 4712 })),
        ] {
            is_wrong(Case::RightTool, &[wrong]);
        }
    }

    #[test]
    fn nested_arguments() {
        let order = |items: Value, address: Value| {
            let arguments = json!({ "customer": "Nordwind", "items": items, "address": address });
            ("create_order", arguments)
        };
        let items = || json!([{ "article": "Notebooks", "quantity": 2 }, { "article": "pens", "quantity": 5 }]);
        let address = || json!({ "street": "Hafenstraße 7", "city": "Kiel" });
        let right = || order(items(), address());
        passes(Case::Nested, &[calls(&[right()])]);
        let other_order = json!([{ "article": "ballpoint pen", "quantity": 5.0, "color": "blue" },
            { "article": "notebook", "quantity": 1 }, { "article": "notebook", "quantity": 1 }]);
        let spelling = json!({ "street": "Hafenstrasse 7", "city": "Kiel, Germany", "zip": null });
        passes(Case::Nested, &[calls(&[order(other_order, spelling)])]);
        let list = call("list_orders", json!({ "customer": "Nordwind" }));
        passes(Case::Nested, &[list, calls(&[right()])]);

        let item = |article: &str, quantity: u64| json!([{ "article": "notebook", "quantity": 2 }, { "article": article, "quantity": quantity }]);
        for wrong in [
            order(item("pen", 2), address()),
            order(item("pencil", 5), address()),
            order(json!([{ "article": "notebook", "quantity": 2 }]), address()),
            order(json!(items().to_string()), address()),
            order(json!({ "notebook": 2, "pen": 5 }), address()),
            order(items(), json!("Hafenstraße 7, Kiel")),
            order(items(), json!({ "street": "Hafenstraße", "city": "Kiel" })),
            order(items(), json!({ "street": "Hafenstraße 7" })),
            ("cancel_order", json!({ "order": 1 })),
        ] {
            is_wrong(Case::Nested, &[calls(&[wrong])]);
        }
        // Would be delivered twice.
        is_wrong(Case::Nested, &[calls(&[right(), right()])]);
    }

    #[test]
    fn another_attempt_after_an_error() {
        let read = |path: &str| call("read_file", json!({ "path": path }));
        let (first, second) = (
            read("/srv/app/settings.json"),
            read("/srv/app/config/settings.json"),
        );
        passes(Case::Retry, &[first.clone(), second.clone()]);
        is_wrong(Case::Retry, &[first.clone(), first.clone()]);
        is_wrong(
            Case::Retry,
            &[first.clone(), Say::text("The file does not exist.")],
        );
        is_wrong(Case::Retry, &[read("settings.json")]);

        // The model has to learn from the error where the file is.
        let task = task(Case::Retry);
        let reply = reply(&first, Dialect::LmStudio);
        let results = judge(task, &(task.tools)(), &reply, &mut Vec::new()).unwrap();
        assert!(
            results[0].contains("error") && results[0].contains("/srv/app/config/settings.json")
        );
    }

    #[test]
    fn what_the_model_did_is_kept_short() {
        let describe = |say: &Say| describe(&reply(say, Dialect::LlamaServer));
        let mut say = weather("Berlin");
        say.text = vec!["Let me look.".to_owned()];
        assert_eq!(
            describe(&say),
            "get_weather({\"city\":\"Berlin\"})\nLet me look."
        );
        assert_eq!(describe(&Say::text("").thinking("Hm, ")), "Hm,");
        assert_eq!(describe(&Say::text("")), "");
        let long = describe(&Say::text(&"ü".repeat(501)));
        assert_eq!((long.chars().count(), long.ends_with("ü…")), (500, true));
        assert_eq!(describe(&Say::text(&"ü".repeat(500))).chars().count(), 500);
    }

    #[test]
    fn numbers_with_all_kinds_of_signs() {
        let read = |text: &str| -> Vec<f64> {
            let numbers = numbers(text).into_iter();
            numbers
                .map(|n| if n.is_negative { -n.value } else { n.value })
                .collect()
        };
        assert_eq!(read("-3 −4 –5 (‑6)"), [-3.0, -4.0, -5.0, -6.0]);
        assert_eq!(read("2-3, 26,6 and 1.5."), [2.0, 3.0, 26.6, 1.5]);
        assert_eq!(read("x3 v1.2.3 3°C:-3"), [3.0, -3.0]);
        assert_eq!(read(""), [0.0; 0]);
    }
}
