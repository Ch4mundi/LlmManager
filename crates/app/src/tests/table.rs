//! The results in a table, what is behind each row, and the models without a result.

use dioxus::prelude::*;
use llm_core::compare::{Column, Row, answer_speed, long_wait, rows};
use llm_core::i18n::{Language, Texts};
use llm_core::memory::Estimate;
use llm_core::trial::{Doubt, JobProblem, Program, QUESTIONS, Report};

use super::{Known, New, Setting, blocked, column_name, date_and_time, wishes};
use crate::models::ModelsState;
use crate::parts::VerdictLabel;
use crate::server::{Place, focus, focus_on};
use crate::state::{AppState, Screen};
use crate::tests_state::{TestResult, TestsState, program_name, speed_text};

/// The columns with room for all of them at the smallest width. The other values are in the details of
/// a row and in the comparison, and the table can be sorted by them too.
const COLUMNS: [Column; 6] = [
    Column::Name,
    Column::AnswerSpeed,
    Column::LongWait,
    Column::ToolCalls,
    Column::Jobs,
    Column::Need,
];

#[component]
pub fn ResultTable(known: Known, near: Place) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let tests = use_context::<TestsState>();
    let mut order = tests.order;
    let results = tests.results.read();
    let need = |subject: &_| known.setting(subject).map_or(Estimate::UNKNOWN, |s| s.need);
    let mut rows = rows(results.reports.iter(), need);
    order.read().sort(&mut rows);

    let unit = |column| match column {
        Column::AnswerSpeed => Some(texts.tokens_per_second),
        Column::LongWait => Some(texts.waiting_time),
        _ => None,
    };
    let sorted = |column| match order() {
        current if current.by != column => "none",
        // The best one is first, and only here that is the highest value.
        current => match (column, current.is_reversed) {
            (Column::AnswerSpeed | Column::ToolCalls | Column::Jobs, false) => "descending",
            (Column::AnswerSpeed | Column::ToolCalls | Column::Jobs, true) => "ascending",
            (_, false) => "ascending",
            (_, true) => "descending",
        },
    };

    rsx! {
        table { class: "results",
            thead {
                tr {
                    th { scope: "col", class: "choose",
                        span { class: "only-spoken", {texts.chosen_column} }
                    }
                    for column in COLUMNS {
                        th { key: "{column:?}", scope: "col", aria_sort: sorted(column),
                            button {
                                r#type: "button",
                                tabindex: "0",
                                onclick: move |_| {
                                    let next = order.peek().after_click(column);
                                    order.set(next);
                                },
                                {column_name(column, texts)}
                            }
                            if let Some(unit) = unit(column) {
                                span { class: "unit", {unit} }
                            }
                        }
                    }
                }
            }
            for row in &rows {
                if let Some(setting) = known.setting(&row.newest().subject) {
                    ResultRow {
                        key: "{setting.id}",
                        setting: setting.clone(),
                        reports: row.results().iter().copied().cloned().collect::<Vec<Report>>(),
                        cells: cells(row, language),
                        near,
                    }
                }
            }
        }
    }
}

/// One value in the table
#[derive(Debug, Clone, PartialEq)]
struct Cell {
    /// `None` if it was not measured
    text: Option<String>,
    /// The model did harm in a job.
    is_harmful: bool,
}

fn cells(row: &Row, language: Language) -> Vec<Cell> {
    let texts = language.texts();
    let report = row.newest();
    let cell = |text| Cell {
        text,
        is_harmful: false,
    };
    let jobs = &report.jobs;
    vec![
        cell(answer_speed(report).map(|speed| speed_text(speed, language))),
        cell(long_wait(report).map(|seconds| short_time(seconds, language))),
        cell(Some((texts.number_of)(report.passed(), report.cases.len()))),
        Cell {
            text: (!jobs.is_empty()).then(|| (texts.number_of)(report.jobs_done(), jobs.len())),
            is_harmful: jobs.iter().any(|job| job.problem == Some(JobProblem::Harm)),
        },
        cell(Some(language.estimate(row.need))),
    ]
}

/// `0,8 s`, `42 s`, `2:05 Min.`
fn short_time(seconds: f64, language: Language) -> String {
    let texts = language.texts();
    if seconds < 9.95 {
        return (texts.short_seconds)(&language.decimal(seconds, 1));
    }
    let whole = seconds.round() as u64;
    if whole < 100 {
        return (texts.short_seconds)(&language.number(whole));
    }
    (texts.short_minutes)(whole / 60, whole % 60)
}

/// What makes the newest result less certain, as short as it fits into a row
fn marks(report: &Report, setting: &Setting, texts: &Texts) -> Vec<&'static str> {
    let mut doubts = report.doubts().into_iter();
    let marks = [
        (setting.is_here == Some(false)).then_some(texts.not_on_this_mac),
        (report.questions != QUESTIONS).then_some(texts.older_questions),
        // Battery alone made no difference that could be measured.
        doubts
            .any(|doubt| doubt != Doubt::Battery)
            .then_some(texts.measured_unsure),
    ];
    marks.into_iter().flatten().collect()
}

#[component]
fn ResultRow(setting: Setting, reports: Vec<Report>, cells: Vec<Cell>, near: Place) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let tests = use_context::<TestsState>();
    let mut opened = tests.opened;
    let is_open = opened.read().as_ref() == Some(&setting.id);
    let Some(newest) = reports.first() else {
        return rsx! {};
    };
    let subject = &newest.subject;
    let date = newest.date().map(|date| language.date(date));
    let about = [
        language.context(subject.context),
        program_name(subject.program).to_owned(),
        date.unwrap_or_else(|| texts.unknown.to_owned()),
    ];
    let id = setting.id.clone();

    rsx! {
        tbody { class: if is_open { "open" },
            tr {
                td { class: "choose",
                    Choose { id: setting.id.clone(), name: subject.key.clone() }
                }
                th { scope: "row",
                    button {
                        r#type: "button",
                        class: "result-name",
                        tabindex: "0",
                        aria_expanded: if is_open { "true" } else { "false" },
                        onclick: move |_| opened.set((!is_open).then(|| id.clone())),
                        {subject.name.clone()}
                    }
                    p { class: "about",
                        code { {subject.key.clone()} }
                        for part in about {
                            " · "
                            span { {part} }
                        }
                    }
                    for mark in marks(newest, &setting, texts) {
                        span { key: "{mark}", class: "tag", {mark} }
                        " "
                    }
                }
                for (at, cell) in cells.into_iter().enumerate() {
                    td { key: "{at}",
                        if let Some(text) = cell.text {
                            {text}
                        } else {
                            span { aria_hidden: "true", "–" }
                            span { class: "only-spoken", {texts.not_tested} }
                        }
                        if cell.is_harmful {
                            span { class: "careful", {texts.careful} }
                        }
                    }
                }
            }
            if is_open {
                tr {
                    td { colspan: "7", class: "behind",
                        Behind { setting, reports, near }
                    }
                }
            }
        }
    }
}

#[component]
fn Choose(id: String, name: String) -> Element {
    let texts = use_context::<AppState>().texts();
    let mut chosen = use_context::<TestsState>().chosen;
    let is_chosen = chosen.read().contains(&id);

    rsx! {
        input {
            r#type: "checkbox",
            tabindex: "0",
            aria_label: (texts.choose_key)(&name),
            checked: is_chosen,
            onchange: move |_| {
                let mut chosen = chosen.write();
                if is_chosen {
                    chosen.retain(|other| *other != id);
                } else {
                    chosen.push(id.clone());
                }
            },
        }
    }
}

/// The whole newest result of a row, and the older ones
#[component]
fn Behind(setting: Setting, reports: Vec<Report>, near: Place) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let tests = use_context::<TestsState>();
    let models = use_context::<ModelsState>();
    let mut screen = state.screen;
    // The time of the older result that is shown completely
    let mut shown = use_signal(|| None::<u64>);
    // The one that would be removed after a yes
    let mut asked = use_signal(|| None::<Report>);
    // Gets the keyboard focus when the question disappears.
    let mut place: Place = use_signal(|| None);
    let Some((newest, older)) = reports.split_first() else {
        return rsx! {};
    };
    let is_blocked = blocked(texts).is_some();
    let (again, model_id) = (setting.again, setting.model_id);
    let question = asked.read().clone();
    let removed = newest.clone();

    rsx! {
        div {
            class: "last-test",
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            TestResult { report: newest.clone() }
            dl { class: "facts",
                div { dt { {texts.memory} } dd { {language.estimate(setting.need)} } }
                div { dt { {texts.size_on_disk} } dd { {language.size(newest.subject.size_bytes)} } }
            }
            div { class: "buttons",
                if let Some(again) = again {
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        disabled: is_blocked,
                        onclick: move |_| {
                            focus(near);
                            tests.prepare(wishes(std::slice::from_ref(&again)));
                        },
                        {texts.test_again}
                    }
                }
                if let Some(id) = model_id {
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| {
                            models.select(&id);
                            screen.set(Screen::Models);
                        },
                        {texts.show_in_models}
                    }
                }
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    onclick: move |_| asked.set(Some(removed.clone())),
                    {texts.remove_result}
                }
            }
            if let Some(report) = question {
                RemoveQuestion { key: "{report.started_at}", report, asked, near: place, after: near }
            }
            if !older.is_empty() {
                details { class: "older",
                    summary { tabindex: "0", {(texts.older_results)(older.len())} }
                    ul {
                        for report in older {
                            li { key: "{report.started_at}",
                                div { class: "older-row",
                                    span { class: "older-date", {date_and_time(report, language)} }
                                    span { class: "hint", {in_short(report, language)} }
                                    button {
                                        r#type: "button",
                                        class: "button",
                                        tabindex: "0",
                                        aria_label: (texts.show_result_of)(&date_and_time(report, language)),
                                        aria_expanded: if shown() == Some(report.started_at) { "true" } else { "false" },
                                        onclick: {
                                            let time = report.started_at;
                                            move |_| {
                                                let is_shown = *shown.peek() == Some(time);
                                                shown.set((!is_shown).then_some(time));
                                            }
                                        },
                                        {texts.show}
                                    }
                                    button {
                                        r#type: "button",
                                        class: "button",
                                        tabindex: "0",
                                        aria_label: (texts.remove_result_of)(&date_and_time(report, language)),
                                        onclick: {
                                            let report = report.clone();
                                            move |_| asked.set(Some(report.clone()))
                                        },
                                        {texts.remove_yes}
                                    }
                                }
                                if shown() == Some(report.started_at) {
                                    TestResult { report: report.clone() }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `42,1 Tokens pro Sekunde · 9 von 10 richtig · 3 von 3 erledigt`
fn in_short(report: &Report, language: Language) -> String {
    let texts = language.texts();
    let speed = answer_speed(report);
    let speed = speed.map(|speed| (texts.token_speed)(&speed_text(speed, language)));
    let jobs = &report.jobs;
    let jobs = (!jobs.is_empty()).then(|| (texts.done_of)(report.jobs_done(), jobs.len()));
    let tools = Some((texts.right_of)(report.passed(), report.cases.len()));
    let parts: Vec<String> = [speed, tools, jobs].into_iter().flatten().collect();
    parts.join(" · ")
}

/// `after` gets the focus with a yes, because `near` may disappear together with the last result.
#[component]
fn RemoveQuestion(
    report: Report,
    asked: Signal<Option<Report>>,
    near: Place,
    after: Place,
) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let tests = use_context::<TestsState>();
    let mut asked = asked;
    let date = date_and_time(&report, language);

    rsx! {
        div {
            id: "remove-result-question",
            class: "question",
            role: "group",
            aria_labelledby: "remove-result",
            tabindex: "-1",
            onkeydown: move |event| {
                if event.key() == Key::Escape {
                    focus(near);
                    asked.set(None);
                }
            },
            // VoiceOver reads the question when it gets the focus.
            onmounted: move |event| focus_on(event.data()),
            p { id: "remove-result", {(texts.remove_result_question)(&report.subject.name, &date)} }
            div { class: "buttons",
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    onclick: move |_| {
                        focus(near);
                        asked.set(None);
                    },
                    {texts.cancel}
                }
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    onclick: move |_| {
                        focus(after);
                        asked.set(None);
                        tests.remove(report.clone());
                    },
                    {texts.remove_yes}
                }
            }
        }
    }
}

/// The models that could be tested, but were not yet
#[component]
pub fn Untested(known: Known, is_first: bool, near: Place) -> Element {
    let texts = use_context::<AppState>().texts();
    let tests = use_context::<TestsState>();
    let is_blocked = blocked(texts).is_some();

    rsx! {
        section { class: "untested",
            h2 { class: "section-title", {texts.without_result} }
            if is_first {
                p { class: "tests-intro hint", {texts.tests_intro} }
            }
            ul {
                for New { id, testable, is_known } in known.new {
                    li { key: "{id}",
                        Choose { id, name: testable.wish.entry.key.clone() }
                        div { class: "new-name",
                            strong { {testable.model.name.clone()} }
                            p { class: "about",
                                code { {testable.wish.entry.key.clone()} }
                                " · "
                                {program_name(Program::of(&testable.wish.entry.runner))}
                                if is_known {
                                    " · "
                                    {texts.tested_differently}
                                }
                            }
                        }
                        VerdictLabel { verdict: testable.verdict }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            aria_label: (texts.test_key)(&testable.wish.entry.key),
                            disabled: is_blocked,
                            onclick: move |_| {
                                focus(near);
                                tests.prepare(wishes(std::slice::from_ref(&testable)));
                            },
                            {texts.test}
                        }
                    }
                }
            }
        }
    }
}
