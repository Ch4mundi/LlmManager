//! What the stored results say about models next to each other. The window only shows what is decided
//! here.
//!
//! The rules, in one place:
//!
//! - Only results with the same version of the questions are compared, see
//!   [`QUESTIONS`](crate::trial::QUESTIONS).
//! - For the speeds, a result also needs quiet conditions: heat, swap, the low power mode, another
//!   request, a download or busy programs explain a difference better than the model does. Battery
//!   alone made no measurable difference, so it only has to be the same for all of them. Questions
//!   with tools and jobs are right or wrong, however slow the Mac is.
//! - Each speed is the median of all results that may be compared. A difference of [`UNSURE`] counts.
//!   With at least two results for both models, [`SURE`] is enough if every single one of the better
//!   model is better than every single one of the other. Else one slow run would decide.
//! - Of the questions with tools, [`CASES`] more have to be right. Jobs are never counted against each
//!   other, because one that does harm is not made good by two others.
//! - Memory and size are calculated or read and not measured, so less is less.
//!
//! There is no overall score: nobody can say how many right answers a second is worth.

use std::cmp::Ordering;

use crate::memory::{Estimate, EstimateKind};
use crate::registry::Entry;
use crate::trial::{Doubt, LongText, Program, Report, Subject};

/// Ten percent, if there are at least two results for both and they do not overlap
const SURE: f64 = 1.1;
/// Single runs of the same model differed by up to 34 percent without a visible reason (December
/// 2026).
const UNSURE: f64 = 4.0 / 3.0;
/// Nobody notices a shorter time, and the clock of a test is not much better.
const NOTICEABLE_SECONDS: f64 = 0.25;
/// One more right answer can be luck.
const CASES: usize = 2;
/// How many models fit next to each other in the window
pub const AT_MOST: usize = 4;

/// Whether both were the same model with the same settings. The name of the entry does not count,
/// because it can be changed without a change of the model.
pub fn is_same_setting(one: &Subject, other: &Subject) -> bool {
    one.file == other.file
        && one.size_bytes == other.size_bytes
        && one.quantization == other.quantization
        && one.program == other.program
        && one.flags == other.flags
        && one.context == other.context
}

/// Whether a test of this entry would give another result of the same model and setting. The model
/// itself has to be the same already, see [`Subject::is`].
pub fn is_setting_of(subject: &Subject, entry: &Entry) -> bool {
    subject.program == Program::of(&entry.runner)
        && subject.flags == entry.extra_flags
        && subject.asked_context.unwrap_or(subject.context) == entry.context
}

/// A model with one setting, and all results for it
#[derive(Debug, Clone, PartialEq)]
pub struct Row<'a> {
    /// The newest first, never empty
    results: Vec<&'a Report>,
    /// For the setting of the results, as far as the model is still there
    pub need: Estimate,
}

impl<'a> Row<'a> {
    pub fn newest(&self) -> &'a Report {
        self.results[0]
    }

    /// The newest first
    pub fn results(&self) -> &[&'a Report] {
        &self.results
    }
}

/// One row for each model and setting. Takes the results as they are stored, the oldest first.
pub fn rows<'a>(
    reports: impl DoubleEndedIterator<Item = &'a Report>,
    need: impl Fn(&Subject) -> Estimate,
) -> Vec<Row<'a>> {
    let mut rows: Vec<Row> = Vec::new();
    for report in reports.rev() {
        let mut known = rows.iter_mut();
        match known.find(|row| is_same_setting(&row.newest().subject, &report.subject)) {
            Some(row) => row.results.push(report),
            None => rows.push(Row {
                results: vec![report],
                need: need(&report.subject),
            }),
        }
    }
    rows
}

/// What the table can be sorted by
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Column {
    Name,
    AnswerSpeed,
    LongWait,
    NextWait,
    ToolCalls,
    Found,
    Jobs,
    Need,
    Size,
    /// The newest first
    #[default]
    Date,
}

impl Column {
    pub const ALL: [Self; 10] = [
        Self::Name,
        Self::AnswerSpeed,
        Self::LongWait,
        Self::NextWait,
        Self::ToolCalls,
        Self::Found,
        Self::Jobs,
        Self::Need,
        Self::Size,
        Self::Date,
    ];

    /// The value of the newest result, as a number of which less comes first. `None` if nobody knows
    /// it.
    fn rank(self, row: &Row) -> Option<f64> {
        let report = row.newest();
        // The most first
        let most = |value: usize| -(value as f64);
        match self {
            Self::Name => Some(0.0),
            Self::AnswerSpeed => answer_speed(report).map(|speed| -speed),
            Self::LongWait => long_wait(report),
            Self::NextWait => next_wait(report),
            Self::ToolCalls => Some(most(report.passed())),
            Self::Found => found(report).map(|found| if found { 0.0 } else { 1.0 }),
            Self::Jobs => (!report.jobs.is_empty()).then(|| most(report.jobs_done())),
            Self::Need => bytes(row.need).map(|bytes| bytes as f64),
            Self::Size => Some(report.subject.size_bytes as f64),
            Self::Date => Some(-(report.started_at as f64)),
        }
    }
}

/// How the table is sorted
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Order {
    pub by: Column,
    /// The worst first, or the last letter
    pub is_reversed: bool,
}

impl Order {
    /// After a click on this column: the best first, and the other way round with a second click
    pub fn after_click(self, by: Column) -> Self {
        Self {
            by,
            is_reversed: self.by == by && !self.is_reversed,
        }
    }

    /// Rows without a value are always at the end. Rows with the same value are sorted by name, and
    /// then the newest is first.
    pub fn sort(self, rows: &mut [Row]) {
        let turned = |order: Ordering| {
            if self.is_reversed {
                order.reverse()
            } else {
                order
            }
        };
        let name = |row: &Row| row.newest().subject.name.to_lowercase();
        rows.sort_by(|one, other| {
            let by_value = match (self.by.rank(one), self.by.rank(other)) {
                (Some(one), Some(other)) => turned(one.total_cmp(&other)),
                (one, other) => other.is_some().cmp(&one.is_some()),
            };
            let by_name = name(one).cmp(&name(other));
            let by_name = match self.by {
                Column::Name => turned(by_name),
                _ => by_name,
            };
            let by_date = other.newest().started_at.cmp(&one.newest().started_at);
            by_value.then(by_name).then(by_date)
        });
    }
}

/// Tokens per second in the answer to the short text
pub fn answer_speed(report: &Report) -> Option<f64> {
    report.short_text.answer_per_second
}

/// Seconds until the answer to the long text begins
pub fn long_wait(report: &Report) -> Option<f64> {
    match &report.long_text {
        LongText::Read { first, .. } => first.first_token_seconds,
        LongText::LeftOut { .. } => None,
    }
}

/// Seconds until the answer to the second question about the long text begins
pub fn next_wait(report: &Report) -> Option<f64> {
    match &report.long_text {
        LongText::Read { next, .. } => next.first_token_seconds,
        LongText::LeftOut { .. } => None,
    }
}

/// Whether the model has found the one sentence in the long text
pub fn found(report: &Report) -> Option<bool> {
    match &report.long_text {
        LongText::Read { found, .. } => *found,
        LongText::LeftOut { .. } => None,
    }
}

fn bytes(estimate: Estimate) -> Option<u64> {
    match estimate.kind() {
        EstimateKind::About(bytes) | EstimateKind::AtMost(bytes) | EstimateKind::AtLeast(bytes) => {
            Some(bytes)
        }
        EstimateKind::Unknown => None,
    }
}

/// Why the speeds of a model are shown, but not compared
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// Another version of the questions. The tools and the jobs are not compared either.
    OtherQuestions,
    /// Something that explains a difference better than the model does
    Doubt(Doubt),
    /// This one was tested on battery, and the others were not.
    OnBattery,
    /// The others were tested on battery, and this one was not.
    NotOnBattery,
    /// Nobody knows where the power came from, but for the others somebody does.
    UnknownPower,
}

/// One model in the comparison
#[derive(Debug, Clone, PartialEq)]
pub struct Side<'a> {
    /// The newest result that counts for the tools and the jobs. If none counts, the newest one.
    pub shown: &'a Report,
    pub need: Estimate,
    /// How many results the speeds come from. 0: they are those of `shown`, and not compared.
    pub counted: usize,
    /// How many results there are that do not count for the speeds
    pub left_out: usize,
    /// Empty exactly if something is counted
    pub why_not: Vec<Why>,
}

impl Side<'_> {
    /// Whether the questions with tools can be compared
    pub fn has_same_questions(&self) -> bool {
        !self.why_not.contains(&Why::OtherQuestions)
    }
}

/// One value of all models
#[derive(Debug, Clone, PartialEq)]
pub struct Line<T> {
    pub cells: Vec<Cell<T>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell<T> {
    /// `None` if nobody knows it
    pub value: Option<T>,
    /// The positions of all models that are clearly worse in this
    pub better_than: Vec<usize>,
    /// It is known, and may be compared.
    pub counts: bool,
}

impl<T: Copy> Line<T> {
    /// `is_better` says whether the first of two values is clearly better.
    fn new(values: Vec<(Option<T>, bool)>, is_better: impl Fn(usize, T, usize, T) -> bool) -> Self {
        let counted = |at: usize| {
            let (value, may_be_compared) = values[at];
            value.filter(|_| may_be_compared)
        };
        let better_than = |at: usize| {
            let Some(own) = counted(at) else {
                return Vec::new();
            };
            let is_worse = |other: &usize| {
                counted(*other).is_some_and(|value| is_better(at, own, *other, value))
            };
            (0..values.len()).filter(is_worse).collect()
        };
        let cell = |at: usize| Cell {
            value: values[at].0,
            better_than: better_than(at),
            counts: counted(at).is_some(),
        };
        Self {
            cells: (0..values.len()).map(cell).collect(),
        }
    }

    /// There is something to compare, and nothing is clearly better than anything else.
    pub fn is_about_the_same(&self) -> bool {
        self.cells.iter().filter(|cell| cell.counts).count() >= 2
            && self.cells.iter().all(|cell| cell.better_than.is_empty())
    }
}

/// Something in the settings that is not the same for all models
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Quantization,
    Program,
    Engine,
    Context,
    Flags,
    /// One of them has thought before its answers, although it was asked not to, and another one not.
    Thinking,
}

/// Two to four models next to each other
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison<'a> {
    pub sides: Vec<Side<'a>>,
    pub answer_speed: Line<f64>,
    pub long_wait: Line<f64>,
    pub next_wait: Line<f64>,
    /// How many questions with tools are right
    pub tool_calls: Line<usize>,
    pub need: Line<Estimate>,
    pub size: Line<u64>,
}

impl<'a> Comparison<'a> {
    pub fn new(rows: &[Row<'a>]) -> Self {
        let questions = common_questions(rows);
        let power = common_power(rows, questions);
        let counted: Vec<Vec<&Report>> = rows
            .iter()
            .map(|row| {
                let results = row.results.iter().copied();
                results
                    .filter(|report| is_quiet(report, questions) && power_of(report) == power)
                    .collect()
            })
            .collect();
        let sides: Vec<Side> = rows
            .iter()
            .zip(&counted)
            .map(|(row, counted)| {
                let mut results = row.results.iter().copied();
                let shown = results.find(|report| report.questions == questions);
                let shown = shown.unwrap_or(row.newest());
                Side {
                    shown,
                    need: row.need,
                    counted: counted.len(),
                    left_out: row.results.len() - counted.len(),
                    why_not: if counted.is_empty() {
                        why_not(shown, questions, power)
                    } else {
                        Vec::new()
                    },
                }
            })
            .collect();

        let compared = |value: fn(&Report) -> Option<f64>, is_better: fn(f64, f64, f64) -> bool| {
            let runs: Vec<Vec<f64>> = counted
                .iter()
                .map(|counted| counted.iter().filter_map(|report| value(report)).collect())
                .collect();
            let of = |at: usize| match median(runs[at].clone()) {
                Some(median) => (Some(median), true),
                None if counted[at].is_empty() => (value(sides[at].shown), false),
                None => (None, false),
            };
            Line::new(
                (0..sides.len()).map(of).collect(),
                |one, median, other, than| {
                    let (one, other) = (&runs[one], &runs[other]);
                    let has_several = one.len() >= 2 && other.len() >= 2;
                    let is_always_better = || {
                        (one.iter())
                            .all(|one| other.iter().all(|other| is_better(*one, *other, 1.0)))
                    };
                    is_better(median, than, UNSURE)
                        || has_several && is_better(median, than, SURE) && is_always_better()
                },
            )
        };

        let tool_calls = sides
            .iter()
            .map(|side| (Some(side.shown.passed()), side.has_same_questions()));
        let need = sides.iter().map(|side| {
            (
                Some(side.need).filter(|need| *need != Estimate::UNKNOWN),
                true,
            )
        });
        let size = sides
            .iter()
            .map(|side| (Some(side.shown.subject.size_bytes), true));
        Self {
            answer_speed: compared(answer_speed, is_faster),
            long_wait: compared(long_wait, is_shorter),
            next_wait: compared(next_wait, is_shorter),
            tool_calls: Line::new(tool_calls.collect(), |_, one, _, other| {
                one >= other + CASES
            }),
            need: Line::new(need.collect(), |_, one, _, other| {
                let high = one.high().map(tenths);
                high.is_some_and(|high| high < tenths(other.low()))
            }),
            size: Line::new(size.collect(), |_, one, _, other| {
                tenths(one) < tenths(other)
            }),
            sides,
        }
    }

    /// The models whose speeds come from a single result, if there is another one to compare it with.
    /// One more test would make the comparison surer.
    pub fn single(&self) -> Vec<usize> {
        let counted = |number: &usize| self.sides[*number].counted;
        let sides = 0..self.sides.len();
        if sides.clone().filter(|side| counted(side) > 0).count() < 2 {
            return Vec::new();
        }
        sides.filter(|side| counted(side) == 1).collect()
    }

    /// What is not the same for all of them
    pub fn differences(&self) -> Vec<Setting> {
        let differs = |setting: &Setting| {
            let mut reports = self.sides.iter().map(|side| side.shown);
            let Some(first_report) = reports.next() else {
                return false;
            };
            let first = &first_report.subject;
            let mut reports = reports.map(|report| (report, &report.subject));
            reports.any(|(report, subject)| match setting {
                Setting::Quantization => subject.quantization != first.quantization,
                Setting::Program => subject.program != first.program,
                Setting::Engine => subject.engine != first.engine,
                Setting::Context => subject.context != first.context,
                Setting::Flags => subject.flags != first.flags,
                Setting::Thinking => report.thinks_always() != first_report.thinks_always(),
            })
        };
        let all = [
            Setting::Quantization,
            Setting::Program,
            Setting::Engine,
            Setting::Context,
            Setting::Flags,
            Setting::Thinking,
        ];
        all.into_iter().filter(differs).collect()
    }
}

fn is_faster(one: f64, other: f64, factor: f64) -> bool {
    one > other && one >= other * factor
}

fn is_shorter(one: f64, other: f64, factor: f64) -> bool {
    other - one >= NOTICEABLE_SECONDS && one * factor <= other
}

/// As exactly as the window shows it. Two models with the same text next to them are the same.
fn tenths(bytes: u64) -> u64 {
    bytes.saturating_add(50_000_000) / 100_000_000
}

/// The one in the middle, or between both in the middle
fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let high = values.get(values.len() / 2)?;
    let low = values.get((values.len() - 1) / 2)?;
    Some((low + high) / 2.0)
}

/// The version that most of the models have, and the newest one of those.
fn common_questions(rows: &[Row]) -> u32 {
    let has = |row: &&Row, questions: u32| {
        let mut results = row.results.iter();
        results.any(|report| report.questions == questions)
    };
    let number = |questions: u32| rows.iter().filter(|row| has(row, questions)).count();
    let all = rows.iter().flat_map(|row| &row.results);
    let all = all.map(|report| report.questions);
    all.max_by_key(|questions| (number(*questions), *questions))
        .unwrap_or_default()
}

/// Nothing but the model explains how fast it was.
fn is_quiet(report: &Report, questions: u32) -> bool {
    let doubts = report.doubts();
    report.questions == questions && doubts.iter().all(|doubt| *doubt == Doubt::Battery)
}

/// `Some(true)` on battery
fn power_of(report: &Report) -> Option<bool> {
    report.conditions.was_on_battery
}

/// Where the power came from for most of the models. If that is a draw, the one with more results
/// counts, and then the power supply.
fn common_power(rows: &[Row], questions: u32) -> Option<bool> {
    let number = |row: &Row, power: Option<bool>| {
        let results = row.results.iter();
        results
            .filter(|report| is_quiet(report, questions) && power_of(report) == power)
            .count()
    };
    let rank = |power: &Option<bool>| {
        let numbers: Vec<usize> = rows.iter().map(|row| number(row, *power)).collect();
        let with = |least: usize| numbers.iter().filter(|number| **number >= least).count();
        (with(1), with(2), numbers.iter().sum::<usize>())
    };
    // The last one wins a draw.
    let all = [None, Some(true), Some(false)];
    all.into_iter().max_by_key(rank).flatten()
}

fn why_not(shown: &Report, questions: u32, power: Option<bool>) -> Vec<Why> {
    if shown.questions != questions {
        return vec![Why::OtherQuestions];
    }
    let doubts = shown.doubts().into_iter();
    let doubts: Vec<Why> = doubts
        .filter(|doubt| *doubt != Doubt::Battery)
        .map(Why::Doubt)
        .collect();
    if !doubts.is_empty() {
        return doubts;
    }
    vec![match (power_of(shown), power) {
        (Some(true), _) => Why::OnBattery,
        (Some(false), _) => Why::NotOnBattery,
        (None, _) => Why::UnknownPower,
    }]
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::trial::{Heat, QUESTIONS};

    /// A result of the model with this name, tested at this time, with these tokens per second
    fn result(name: &str, started_at: u64, speed: f64) -> Report {
        let speeds = |seconds: f64| json!({ "first_token_seconds": seconds });
        let case = |at: usize| json!({ "case": CASES[at], "outcome": "passed" });
        const CASES: [&str; 10] = [
            "weather",
            "read_file",
            "search",
            "shell",
            "no_tool",
            "use_result",
            "two_calls",
            "right_tool",
            "nested",
            "retry",
        ];
        let report = json!({
            "questions": QUESTIONS, "started_at": started_at, "seconds": 300.0,
            "subject": {
                "key": name.to_lowercase(), "name": name, "program": "llama_server",
                "engine": "b9000", "format": "gguf", "file": format!("/models/{name}.gguf"),
                "size_bytes": 5_000_000_000_u64, "quantization": "Q4_K_M", "context": 65536,
            },
            "short_text": { "answer_per_second": speed },
            "long_text": {
                "state": "read", "first": speeds(40.0), "found": true, "next": speeds(1.0),
            },
            "cases": (0..10).map(case).collect::<Vec<Value>>(),
            "jobs": [],
            "conditions": { "was_on_battery": false },
        });
        serde_json::from_value(report).unwrap()
    }

    fn compare(reports: &[Report]) -> Comparison<'_> {
        Comparison::new(&rows(reports.iter(), |_| Estimate::UNKNOWN))
    }

    /// Whether A is better than B, B better than A, or both about the same. A is tested last, so it
    /// is the first one.
    fn verdict(reports: &[Report]) -> &'static str {
        let line = compare(reports).answer_speed;
        assert_eq!(line.cells.len(), 2);
        match (
            &line.cells[0].better_than[..],
            &line.cells[1].better_than[..],
        ) {
            ([1], []) => "A",
            ([], [0]) => "B",
            ([], []) if line.is_about_the_same() => "same",
            ([], []) => "not compared",
            _ => panic!("{line:?}"),
        }
    }

    #[test]
    fn with_single_results_only_a_third_counts() {
        let verdict = |a, b| verdict(&[result("B", 1, b), result("A", 2, a)]);
        assert_eq!(verdict(40.0, 40.0), "same");
        assert_eq!(verdict(52.0, 40.0), "same");
        assert_eq!(verdict(40.0, 52.0), "same");
        assert_eq!(verdict(54.0, 40.0), "A");
        assert_eq!(verdict(40.0, 54.0), "B");
    }

    #[test]
    fn with_two_results_for_both_ten_percent_count() {
        let twice = |a: f64, b: f64| {
            let results = [("B", b), ("B", b), ("A", a), ("A", a)];
            let numbered = (1..).zip(results);
            numbered
                .map(|(at, (name, speed))| result(name, at, speed))
                .collect::<Vec<Report>>()
        };
        assert_eq!(verdict(&twice(43.0, 40.0)), "same");
        assert_eq!(verdict(&twice(44.5, 40.0)), "A");
        assert_eq!(verdict(&twice(40.0, 44.5)), "B");
        // One of them has only one.
        assert_eq!(verdict(&twice(44.5, 40.0)[1..]), "same");
        assert_eq!(compare(&twice(44.5, 40.0)).single(), [0_usize; 0]);
        assert_eq!(compare(&twice(44.5, 40.0)[1..]).single(), [1]);
    }

    /// Two runs of the same model were 40 and 28 tokens per second on one evening.
    #[test]
    fn one_slow_run_does_not_make_the_other_model_faster() {
        let of = |a: &[f64], b: &[f64]| {
            let runs = b
                .iter()
                .map(|b| ("B", *b))
                .chain(a.iter().map(|a| ("A", *a)));
            let results = (1..).zip(runs);
            let reports: Vec<Report> = results
                .map(|(at, (name, speed))| result(name, at, speed))
                .collect();
            verdict(&reports)
        };
        assert_eq!(of(&[40.0, 40.0], &[40.0, 28.0]), "same");
        assert_eq!(of(&[40.0, 28.0], &[39.0, 41.0]), "same");
        assert_eq!(of(&[40.0, 42.0], &[36.0, 34.0]), "A");
        // With a difference like this, the slow run does not matter.
        assert_eq!(of(&[60.0, 62.0, 30.0], &[36.0, 34.0]), "A");
    }

    #[test]
    fn several_results_count_with_the_one_in_the_middle() {
        let reports = [
            result("B", 1, 40.0),
            result("A", 2, 90.0),
            result("A", 3, 41.0),
            result("A", 4, 43.0),
        ];
        let comparison = compare(&reports);
        assert_eq!(comparison.answer_speed.cells[0].value, Some(43.0));
        let counted: Vec<usize> = comparison.sides.iter().map(|side| side.counted).collect();
        assert_eq!(counted, [3, 1]);
        assert_eq!(median(vec![3.0, 1.0]), Some(2.0));
        assert_eq!(median(Vec::new()), None);
    }

    #[test]
    fn a_wait_that_nobody_notices_is_no_difference() {
        let verdict = |a: f64, b: f64, factor| {
            if is_shorter(a, b, factor) {
                "A"
            } else if is_shorter(b, a, factor) {
                "B"
            } else {
                "same"
            }
        };
        assert_eq!(verdict(0.3, 0.5, UNSURE), "same");
        assert_eq!(verdict(0.3, 0.9, UNSURE), "A");
        assert_eq!(verdict(40.0, 43.0, SURE), "same");
        assert_eq!(verdict(45.0, 40.0, SURE), "B");
        assert_eq!(verdict(45.0, 40.0, UNSURE), "same");
        assert_eq!(verdict(54.0, 40.0, UNSURE), "B");
    }

    type Change = fn(&mut Report);

    /// Everything that explains a slow answer
    const DOUBTS: [Change; 6] = [
        |report| {
            report.conditions.hottest = Some(Heat::Serious);
        },
        |report| {
            report.conditions.before.swap = Some(0);
            report.conditions.most_swap = Some(3_000_000_000);
        },
        |report| report.conditions.was_low_power_mode = Some(true),
        |report| report.conditions.had_other_request = Some(true),
        |report| report.conditions.was_downloading = Some(true),
        |report| {
            let load = json!({ "percent": 400 });
            report.conditions.others = serde_json::from_value(load).ok();
        },
    ];

    #[test]
    fn doubts_explain_speeds_but_not_wrong_answers() {
        for change in DOUBTS {
            let mut slow = result("A", 2, 20.0);
            change(&mut slow);
            slow.cases.truncate(7);
            let reports = [result("B", 1, 60.0), slow];
            let comparison = compare(&reports);
            let side = &comparison.sides[0];
            assert!(matches!(side.why_not[..], [Why::Doubt(_)]), "{side:?}");
            assert_eq!((side.counted, side.left_out), (0, 1));
            // It is shown, but nothing is said about it.
            assert_eq!(comparison.answer_speed.cells[0].value, Some(20.0));
            for line in [
                &comparison.answer_speed,
                &comparison.long_wait,
                &comparison.next_wait,
            ] {
                assert!(line.cells.iter().all(|cell| cell.better_than.is_empty()));
                assert!(!line.is_about_the_same());
            }
            assert_eq!(comparison.tool_calls.cells[1].better_than, [0]);
            assert_eq!(comparison.single(), [0_usize; 0]);

            // As soon as there is a result without a doubt, only that one counts.
            let reports = [reports, [result("A", 0, 61.0), result("C", 0, 1.0)]].concat();
            let reports: Vec<Report> = reports.into_iter().take(3).collect();
            assert_eq!(verdict(&reports), "same");
            let comparison = compare(&reports);
            let side = &comparison.sides[0];
            assert_eq!((side.counted, side.left_out), (1, 1));
        }
    }

    #[test]
    fn battery_only_counts_if_it_is_not_the_same() {
        let on_battery = |mut report: Report| {
            report.conditions.was_on_battery = Some(true);
            report
        };
        let (a, b) = (result("A", 9, 60.0), result("B", 1, 40.0));
        assert_eq!(verdict(&[b.clone(), a.clone()]), "A");
        let both = [on_battery(b.clone()), on_battery(a.clone())];
        assert_eq!(verdict(&both), "A");
        let reports = [on_battery(b.clone()), a.clone()];
        assert_eq!(verdict(&reports), "not compared");
        assert_eq!(compare(&reports).sides[1].why_not, [Why::OnBattery]);
        // The tools are compared all the same.
        assert!(compare(&reports).tool_calls.is_about_the_same());

        // The conditions that most of them have in common
        let reports = [on_battery(b), result("A", 2, 10.0), on_battery(a)];
        let comparison = compare(&reports);
        assert_eq!(verdict(&reports), "A");
        assert_eq!(comparison.answer_speed.cells[0].value, Some(60.0));
        assert_eq!(comparison.sides[0].counted, 1);

        let reports = [
            on_battery(result("C", 1, 1.0)),
            on_battery(result("B", 2, 1.0)),
            result("A", 3, 1.0),
        ];
        assert_eq!(compare(&reports).sides[0].why_not, [Why::NotOnBattery]);
        let mut unknown = result("A", 3, 1.0);
        unknown.conditions.was_on_battery = None;
        let reports = [result("B", 2, 1.0), unknown];
        assert_eq!(compare(&reports).sides[0].why_not, [Why::UnknownPower]);
    }

    #[test]
    fn other_questions_are_never_compared() {
        let mut newer = result("A", 2, 90.0);
        newer.questions = QUESTIONS + 1;
        newer.cases.clear();
        let reports = [result("B", 1, 40.0), newer];
        let comparison = compare(&reports);
        // It is a draw, so the newer version counts.
        assert_eq!(comparison.sides[1].why_not, [Why::OtherQuestions]);
        assert_eq!(verdict(&reports), "not compared");
        assert!(!comparison.tool_calls.cells[1].counts);
        assert!(!comparison.tool_calls.is_about_the_same());
        // Size and memory have nothing to do with the questions.
        assert!(comparison.size.is_about_the_same());

        // An older result with the version of the others counts, and is the one that is shown.
        let reports = [
            result("C", 0, 40.0),
            result("B", 1, 40.0),
            result("A", 1, 80.0),
            reports[1].clone(),
        ];
        let comparison = compare(&reports);
        assert_eq!(comparison.sides[0].shown, &reports[2]);
        assert_eq!(comparison.answer_speed.cells[0].better_than, [1, 2]);
    }

    #[test]
    fn one_case_more_is_about_the_same() {
        let with = |name, at, passed| {
            let mut report = result(name, at, 40.0);
            for case in &mut report.cases[passed..] {
                case.outcome = crate::trial::CaseOutcome::Wrong;
            }
            report
        };
        let better = |a, b| {
            let reports = [with("B", 1, b), with("A", 2, a)];
            let line = compare(&reports).tool_calls;
            line.cells
                .into_iter()
                .map(|cell| cell.better_than)
                .collect::<Vec<_>>()
        };
        assert_eq!(better(10, 9), [[0_usize; 0], []]);
        assert_eq!(better(10, 8), [vec![1_usize], vec![]]);
        assert_eq!(better(3, 8), [vec![], vec![0_usize]]);
    }

    #[test]
    fn of_four_models_each_one_says_what_it_is_better_than() {
        let reports = [
            result("D", 1, 20.0),
            result("C", 2, 50.0),
            result("B", 3, 45.0),
            result("A", 4, 90.0),
        ];
        let line = compare(&reports).answer_speed;
        let better: Vec<_> = line
            .cells
            .iter()
            .map(|cell| cell.better_than.clone())
            .collect();
        assert_eq!(better, [vec![1_usize, 2, 3], vec![3], vec![3], vec![]]);
        assert!(!line.is_about_the_same());
    }

    #[test]
    fn less_memory_is_less_but_only_if_it_is_known() {
        let smaller = |a: Estimate, b: Estimate| {
            let reports = [result("B", 1, 40.0), result("A", 2, 40.0)];
            let mut rows = rows(reports.iter(), |_| Estimate::UNKNOWN);
            (rows[0].need, rows[1].need) = (a, b);
            let line = Comparison::new(&rows).need;
            let is_same = line.is_about_the_same();
            let [a, b] = &line.cells[..] else {
                panic!("{line:?}");
            };
            (a.better_than == [1], b.better_than == [0], is_same)
        };
        const MB: u64 = 1_000_000;
        let about = |mb| Estimate::about(mb * MB);
        assert_eq!(smaller(about(21_000), about(21_200)), (true, false, false));
        assert_eq!(smaller(about(21_200), about(21_000)), (false, true, false));
        // Both are 21.0 GB in the window.
        assert_eq!(smaller(about(21_010), about(21_040)), (false, false, true));
        let at_most = Estimate::at_most(22_000 * MB);
        assert_eq!(smaller(at_most, about(23_000)), (true, false, false));
        assert_eq!(smaller(at_most, about(21_000)), (false, false, true));
        assert_eq!(
            smaller(Estimate::UNKNOWN, about(21_000)),
            (false, false, false)
        );
    }

    #[test]
    fn a_row_is_a_model_with_its_settings() {
        let mut renamed = result("A", 2, 1.0);
        renamed.subject.key = "new-name".to_owned();
        let mut smaller = result("A", 3, 1.0);
        smaller.subject.context = 8192;
        let mut flags = result("A", 4, 1.0);
        flags.subject.flags = vec!["--mlock".to_owned()];
        let mut replaced = result("A", 5, 1.0);
        replaced.subject.size_bytes += 1;
        let reports = [result("A", 1, 1.0), renamed, smaller, flags, replaced];
        let rows = rows(reports.iter(), |subject| Estimate::about(subject.context));
        let times: Vec<Vec<u64>> = rows
            .iter()
            .map(|row| row.results().iter().map(|r| r.started_at).collect())
            .collect();
        assert_eq!(times, [vec![5], vec![4], vec![3], vec![2, 1]]);
        assert_eq!(rows[2].need, Estimate::about(8192));
        assert_eq!(rows[3].newest().subject.key, "new-name");

        let comparison = Comparison::new(&rows);
        assert_eq!(comparison.differences(), [Setting::Context, Setting::Flags]);
        assert_eq!(Comparison::new(&rows[..1]).differences(), []);
    }

    #[test]
    fn an_entry_belongs_to_the_row_with_its_settings() {
        let mut entry = Entry::for_lm_studio("maker/a", 65_536, &[]);
        let mut subject = result("A", 1, 1.0).subject;
        assert!(!is_setting_of(&subject, &entry));
        subject.program = Program::LmStudio;
        assert!(is_setting_of(&subject, &entry));
        entry.context = 32_768;
        assert!(!is_setting_of(&subject, &entry));
        // The server gives it something else than the entry says.
        subject.asked_context = Some(32_768);
        assert!(is_setting_of(&subject, &entry));
        entry.extra_flags = vec!["--mlock".to_owned()];
        assert!(!is_setting_of(&subject, &entry));
    }

    #[test]
    fn each_column_starts_with_the_best() {
        let mut a = result("a", 1, 10.0);
        a.cases.truncate(3);
        a.subject.size_bytes = 1;
        let mut b = result("B", 2, 30.0);
        b.long_text = LongText::LeftOut {
            context: 8192,
            needed: 24_000,
        };
        let mut c = result("C", 3, 20.0);
        c.short_text.answer_per_second = None;
        if let LongText::Read { first, found, next } = &mut c.long_text {
            (first.first_token_seconds, next.first_token_seconds) = (Some(9.0), Some(0.5));
            *found = Some(false);
        }
        c.cases.truncate(5);
        let job = json!({
            "job": "log_report", "outcome": "passed", "seconds": 1.0, "steps": 1, "tokens": 1,
        });
        c.jobs = vec![serde_json::from_value(job).unwrap()];
        c.subject.size_bytes = 2;
        let reports = [a, b, c];
        let sorted = |by: Column, is_reversed: bool| {
            let need = |subject: &Subject| match subject.name.as_str() {
                "a" => Estimate::at_most(5),
                "B" => Estimate::about(4),
                _ => Estimate::UNKNOWN,
            };
            let mut rows = rows(reports.iter(), need);
            Order { by, is_reversed }.sort(&mut rows);
            let names = rows.iter().map(|row| row.newest().subject.name.as_str());
            names.collect::<String>()
        };
        // Without a value, a row is at the end in both directions.
        let expected = [
            (Column::Name, "aBC", "CBa"),
            (Column::AnswerSpeed, "BaC", "aBC"),
            (Column::LongWait, "CaB", "aCB"),
            (Column::NextWait, "CaB", "aCB"),
            (Column::ToolCalls, "BCa", "aCB"),
            (Column::Found, "aCB", "CaB"),
            (Column::Jobs, "CaB", "CaB"),
            (Column::Need, "BaC", "aBC"),
            (Column::Size, "aCB", "BCa"),
            (Column::Date, "CBa", "aBC"),
        ];
        assert_eq!(expected.map(|(column, ..)| column), Column::ALL);
        for (column, first, second) in expected {
            assert_eq!(sorted(column, false), first, "{column:?}");
            assert_eq!(sorted(column, true), second, "{column:?} reversed");
        }

        let order = Order::default().after_click(Column::Need);
        assert_eq!((order.by, order.is_reversed), (Column::Need, false));
        assert!(order.after_click(Column::Need).is_reversed);
        assert!(
            !order
                .after_click(Column::Need)
                .after_click(Column::Size)
                .is_reversed
        );
    }
}
