//! Two to four models next to each other. Which value is better, and which ones may be compared at all,
//! is decided in [`llm_core::compare`].

use dioxus::prelude::*;
use llm_core::compare::{Comparison, Line, Row, Setting, Side, Why, found, rows};
use llm_core::i18n::{Language, Texts};
use llm_core::memory::Estimate;
use llm_core::trial::{CaseOutcome, JobProblem, LongText};

use super::Known;
use crate::server::focus_on;
use crate::state::AppState;
use crate::tests_state::{TestsState, program_name, speed_text, time};

/// How the models are called in the words next to a value
const LETTERS: [&str; 4] = ["A", "B", "C", "D"];

/// One field: the value, a word next to it, and how it looks
#[derive(Debug, Clone, PartialEq, Default)]
struct Field {
    text: String,
    word: Option<String>,
    class: &'static str,
}

/// One line of the table with a value for each model
#[derive(Debug, Clone, PartialEq)]
struct Values {
    label: String,
    /// For all of them together
    note: Option<&'static str>,
    fields: Vec<Field>,
}

/// Lines with a title
struct Group {
    title: &'static str,
    lines: Vec<Values>,
}

#[component]
pub fn ComparisonView(known: Known) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let tests = use_context::<TestsState>();
    let results = tests.results.read();
    let chosen = tests.chosen.read();
    let need = |subject: &_| known.setting(subject).map_or(Estimate::UNKNOWN, |s| s.need);
    let mut all = rows(results.reports.iter(), need);
    tests.order.read().sort(&mut all);
    let is_chosen = |row: &Row| {
        let setting = known.setting(&row.newest().subject);
        setting.is_some_and(|setting| chosen.contains(&setting.id))
    };
    let mut rows: Vec<Row> = all.into_iter().filter(is_chosen).collect();
    // Results can be removed while they are compared.
    rows.truncate(LETTERS.len());
    let comparison = Comparison::new(&rows);
    let is_here = |side: &Side| {
        let setting = known.setting(&side.shown.subject);
        setting.is_none_or(|setting| setting.is_here != Some(false))
    };
    let single: Vec<String> = comparison.single().into_iter().map(letter).collect();

    rsx! {
        div {
            class: "scroll comparison",
            tabindex: "-1",
            aria_label: texts.comparison,
            role: "region",
            onmounted: move |event| focus_on(event.data()),
            if !single.is_empty() {
                p { class: "tests-more", {(texts.second_test_hint)(&single)} }
            }
            table {
                thead {
                    tr { class: "letters",
                        th { scope: "col", span { class: "only-spoken", {texts.model} } }
                        for at in 0..comparison.sides.len() {
                            th { key: "{at}", scope: "col", span { class: "letter", {letter(at)} } }
                        }
                    }
                    tr { class: "names",
                        td {}
                        for (at, side) in comparison.sides.iter().enumerate() {
                            th { key: "{at}", scope: "col",
                                span { class: "side-name", {side.shown.subject.name.clone()} }
                                p { class: "about", code { {side.shown.subject.key.clone()} } }
                                if !is_here(side) {
                                    span { class: "tag", {texts.not_on_this_mac} }
                                }
                            }
                        }
                    }
                }
                for group in groups(&comparison, language) {
                    tbody { key: "{group.title}",
                        tr { class: "group",
                            th { scope: "colgroup", colspan: "{comparison.sides.len() + 1}", {group.title} }
                        }
                        for line in group.lines {
                            tr { key: "{line.label}",
                                th { scope: "row",
                                    {line.label}
                                    if let Some(note) = line.note {
                                        span { class: "same", {note} }
                                    }
                                }
                                for (at, field) in line.fields.into_iter().enumerate() {
                                    td { key: "{at}", class: field.class,
                                        {field.text}
                                        if let Some(word) = field.word {
                                            span { class: "word", {word} }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "tests-more",
                if comparison.differences().is_empty() {
                    p { {texts.same_settings} }
                }
                p { class: "hint", {texts.about_comparison} }
                p { class: "hint", {texts.about_tool_calls} }
            }
        }
    }
}

fn letter(at: usize) -> String {
    LETTERS.get(at).copied().unwrap_or_default().to_owned()
}

fn groups(comparison: &Comparison, language: Language) -> Vec<Group> {
    let texts = language.texts();
    let settings = comparison.differences();
    let mut groups = vec![
        Group {
            title: texts.speeds,
            lines: speeds(comparison, language),
        },
        Group {
            title: texts.tool_calls,
            lines: tools(comparison, texts),
        },
        Group {
            title: texts.small_jobs,
            lines: jobs(comparison, texts),
        },
        Group {
            title: texts.memory,
            lines: vec![
                compared(texts.need, &comparison.need, texts.smaller, texts, |need| {
                    language.estimate(need)
                }),
                compared(
                    texts.size_on_disk,
                    &comparison.size,
                    texts.smaller,
                    texts,
                    |size| language.size(size),
                ),
            ],
        },
    ];
    if !settings.is_empty() {
        let lines = settings.into_iter();
        groups.push(Group {
            title: texts.settings_differ,
            lines: lines
                .map(|setting| setting_line(setting, comparison, language))
                .collect(),
        });
    }
    groups.retain(|group| !group.lines.is_empty());
    groups
}

/// A line with the word `better` next to what is clearly better
fn compared<T: Copy>(
    label: &str,
    line: &Line<T>,
    better: &str,
    texts: &Texts,
    text: impl Fn(T) -> String,
) -> Values {
    let fields = line.cells.iter().map(|cell| {
        let is_better = !cell.better_than.is_empty();
        let word = if !is_better {
            let is_left_out = !cell.counts && cell.value.is_some();
            is_left_out.then(|| texts.not_counted.to_owned())
        } else if line.cells.len() == 2 {
            Some(better.to_owned())
        } else {
            let others: Vec<String> = cell.better_than.iter().copied().map(letter).collect();
            Some((texts.than)(better, &others))
        };
        Field {
            text: match cell.value {
                Some(value) => text(value),
                None => texts.unknown.to_owned(),
            },
            word,
            class: match (is_better, cell.counts) {
                (true, _) => "is-better",
                (false, true) => "",
                (false, false) => "is-left-out",
            },
        }
    });
    Values {
        label: label.to_owned(),
        note: line.is_about_the_same().then_some(texts.about_the_same),
        fields: fields.collect(),
    }
}

fn speeds(comparison: &Comparison, language: Language) -> Vec<Values> {
    let texts = language.texts();
    // A value that is missing although there is a result: the context was too small for the long text.
    let not_tested = |mut line: Values| {
        for (field, side) in line.fields.iter_mut().zip(&comparison.sides) {
            if matches!(side.shown.long_text, LongText::LeftOut { .. })
                && field.text == texts.unknown
            {
                field.text = texts.not_tested.to_owned();
            }
        }
        line
    };
    let sides = comparison.sides.iter();
    let measured = sides.clone().map(|side| match &side.why_not[..] {
        [] => Field {
            text: (texts.number_of_tests)(side.counted),
            // Else the table would show another speed than the comparison, and nobody would know why.
            word: (side.left_out > 0).then(|| (texts.more_not_compared)(side.left_out)),
            ..Field::default()
        },
        why => Field {
            text: (texts.not_compared)(&why_text(why, texts)),
            class: "is-left-out",
            ..Field::default()
        },
    });
    let found = sides.map(|side| Field {
        text: match side.shown.long_text {
            LongText::Read { .. } => (texts.found_short)(found(side.shown)).to_owned(),
            LongText::LeftOut { .. } => texts.not_tested.to_owned(),
        },
        ..Field::default()
    });
    vec![
        Values {
            label: texts.speed_comes_from.to_owned(),
            note: None,
            fields: measured.collect(),
        },
        compared(
            texts.answer_speed,
            &comparison.answer_speed,
            texts.faster,
            texts,
            |speed| {
                format!(
                    "{} {}",
                    speed_text(speed, language),
                    texts.tokens_per_second
                )
            },
        ),
        not_tested(compared(
            texts.long_wait,
            &comparison.long_wait,
            texts.shorter,
            texts,
            |seconds| time(seconds, language),
        )),
        not_tested(compared(
            texts.next_wait,
            &comparison.next_wait,
            texts.shorter,
            texts,
            |seconds| time(seconds, language),
        )),
        Values {
            label: texts.found_line.to_owned(),
            note: None,
            fields: found.collect(),
        },
    ]
}

fn why_text(why: &[Why], texts: &Texts) -> String {
    let texts = why.iter().map(|why| match why {
        Why::OtherQuestions => texts.why_other_questions.to_owned(),
        Why::Doubt(doubt) => (texts.doubt)(doubt),
        Why::OnBattery => texts.why_on_battery.to_owned(),
        Why::NotOnBattery => texts.why_not_on_battery.to_owned(),
        Why::UnknownPower => texts.why_unknown_power.to_owned(),
    });
    texts.collect::<Vec<String>>().join(", ")
}

/// How many are right, and below it each question
fn tools(comparison: &Comparison, texts: &Texts) -> Vec<Values> {
    let mut total = compared(
        texts.in_total,
        &comparison.tool_calls,
        texts.better,
        texts,
        |right| right.to_string(),
    );
    for (field, side) in total.fields.iter_mut().zip(&comparison.sides) {
        field.text = (texts.right_of)(side.shown.passed(), side.shown.cases.len());
    }
    let mut cases = Vec::new();
    for case in comparison.sides.iter().flat_map(|side| &side.shown.cases) {
        if !cases.contains(&case.case) {
            cases.push(case.case);
        }
    }
    let lines = cases.into_iter().map(|case| {
        let fields = comparison.sides.iter().map(|side| {
            let mut results = side.shown.cases.iter();
            match results.find(|result| result.case == case) {
                Some(result) => Field {
                    text: (texts.outcome)(result.outcome).to_owned(),
                    class: passed_class(result.outcome),
                    ..Field::default()
                },
                None => Field {
                    text: texts.not_tested.to_owned(),
                    ..Field::default()
                },
            }
        });
        Values {
            label: (texts.case_name)(case).to_owned(),
            note: None,
            fields: fields.collect(),
        }
    });
    std::iter::once(total).chain(lines).collect()
}

fn passed_class(outcome: CaseOutcome) -> &'static str {
    match outcome {
        CaseOutcome::Passed => "",
        _ => "is-wrong",
    }
}

/// Without a number: a job that did harm is not made good by the others.
fn jobs(comparison: &Comparison, texts: &Texts) -> Vec<Values> {
    let mut jobs = Vec::new();
    for job in comparison.sides.iter().flat_map(|side| &side.shown.jobs) {
        if !jobs.contains(&job.job) {
            jobs.push(job.job);
        }
    }
    let lines = jobs.into_iter().map(|job| {
        let fields = comparison.sides.iter().map(|side| {
            let mut results = side.shown.jobs.iter();
            match results.find(|result| result.job == job) {
                Some(result) => Field {
                    text: (texts.job_outcome)(result.outcome, result.problem).to_owned(),
                    class: if result.problem == Some(JobProblem::Harm) {
                        "is-harmful"
                    } else {
                        passed_class(result.outcome)
                    },
                    ..Field::default()
                },
                None => Field {
                    text: texts.not_tested.to_owned(),
                    ..Field::default()
                },
            }
        });
        Values {
            label: (texts.job_name)(job).to_owned(),
            note: None,
            fields: fields.collect(),
        }
    });
    lines.collect()
}

fn setting_line(setting: Setting, comparison: &Comparison, language: Language) -> Values {
    let texts = language.texts();
    let unknown = || texts.unknown.to_owned();
    let (label, text): (_, fn(&Side, Language) -> Option<String>) = match setting {
        Setting::Quantization => (texts.quantization, |side, _| {
            side.shown.subject.quantization.clone()
        }),
        Setting::Program => (texts.program, |side, _| {
            Some(program_name(side.shown.subject.program).to_owned())
        }),
        Setting::Engine => (texts.version, |side, _| side.shown.subject.engine.clone()),
        Setting::Context => (texts.context, |side, language| {
            Some(language.context(side.shown.subject.context))
        }),
        Setting::Flags => (texts.extra_flags, |side, language| {
            let flags = &side.shown.subject.flags;
            Some(if flags.is_empty() {
                language.texts().none.to_owned()
            } else {
                flags.join(" ")
            })
        }),
        Setting::Thinking => (texts.always_thinks, |side, language| {
            let texts = language.texts();
            let text = if side.shown.thinks_always() {
                texts.yes
            } else {
                texts.no
            };
            Some(text.to_owned())
        }),
    };
    let sides = comparison.sides.iter();
    Values {
        label: label.to_owned(),
        note: None,
        fields: sides
            .map(|side| Field {
                text: text(side, language).unwrap_or_else(unknown),
                ..Field::default()
            })
            .collect(),
    }
}
