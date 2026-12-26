//! What the window shows of a test: what it is doing, in the details and in the sidebar, and its
//! result, in plain words first and in numbers second.

use dioxus::prelude::*;
use llm_core::control::Phase;
use llm_core::i18n::{Language, Texts};
use llm_core::trial::{
    CaseOutcome, CaseResult, JobProblem, JobResult, LongText, Part, Program, Progress, Report,
    Speed, TrialError,
};

use super::{Ended, How, Next, Stage, Testing, TestsState};
use crate::models::ModelsState;
use crate::server::{Elapsed, Place, ServerState, focus};
use crate::state::{AppState, Screen};

/// People read about 4 words per second, and that is 5 to 10 tokens, depending on the language.
const READING: std::ops::Range<f64> = 5.0..10.0;

/// In the details of the model that is being tested
#[component]
pub fn TestPanel(near: Place) -> Element {
    let texts = use_context::<AppState>().texts();
    let tests = use_context::<TestsState>();
    let test = use_context::<ServerState>().test;
    let test = test.read();
    let Some(testing) = test.as_ref() else {
        return rsx! {};
    };
    let next = match &testing.next {
        Some(Next::Start(wish)) => Some((texts.test_then_starts)(&wish.entry.key)),
        Some(Next::Stop(_)) | None => None,
    };

    rsx! {
        div { class: "running",
            span { class: "running-word", {what_it_does(testing, texts)} }
            Elapsed { since: testing.since }
            if !testing.is_ending() {
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    onclick: move |_| {
                        focus(near);
                        tests.cancel();
                    },
                    {texts.cancel_test}
                }
            }
        }
        if let Some(why) = why_it_waits(testing, texts) {
            p { class: "hint", {why} }
        }
        if let Some(next) = next {
            p { class: "hint", {next} }
        }
    }
}

/// With the step of a job, which is too much for the sidebar
fn what_it_does(testing: &Testing, texts: &Texts) -> String {
    match testing.now {
        Some(Progress::Testing(part)) if !testing.is_cancelled() => (texts.test_part)(part),
        _ => Stage::of(testing).text(texts),
    }
}

/// Why nothing happens at the moment
fn why_it_waits(testing: &Testing, texts: &Texts) -> Option<&'static str> {
    if testing.is_cancelled() {
        return None;
    }
    match testing.now? {
        Progress::Testing(Part::CoolingDown) => Some(texts.test_cooling_hint),
        Progress::Testing(Part::WaitingForOthers) => Some(texts.test_waiting_hint),
        Progress::Starting(Phase::Waiting { .. }) => Some(texts.waiting_hint),
        Progress::Starting(Phase::LateLoad { .. }) => Some(texts.late_load_hint),
        _ => None,
    }
}

/// In the details too: how the last test of this model has ended
#[component]
pub fn TestNote(id: String, near: Place) -> Element {
    let texts = use_context::<AppState>().texts();
    let tests = use_context::<TestsState>();
    let ended = tests.ended.read();
    let ended = ended.as_ref().filter(|ended| ended.model_id == id);

    rsx! {
        // Always present, so screen readers announce a message that appears later.
        div { class: "test-note", role: "status",
            if let Some(ended) = ended {
                if ended.how == (How::Done { not_stored: None }) {
                    p { class: "hint", {texts.test_done} "." }
                } else {
                    TestProblem { ended: ended.clone(), near }
                }
            }
        }
    }
}

#[component]
fn TestProblem(ended: Ended, near: Place) -> Element {
    let texts = use_context::<AppState>().texts();
    let tests = use_context::<TestsState>();
    let (title, why, detail) = match &ended.how {
        How::Done { not_stored } => (None, texts.test_not_stored, not_stored.clone()),
        How::TakenOver => (
            Some((texts.test_failed)(&ended.key)),
            texts.why_test_taken_over,
            None,
        ),
        How::Failed(error) => (
            Some((texts.test_failed)(&ended.key)),
            (texts.why_test_failed)(error),
            technical(error),
        ),
    };

    rsx! {
        div { class: "question",
            p {
                if let Some(title) = title {
                    strong { {title} }
                    " "
                }
                {why}
            }
            if let Some(detail) = detail {
                details {
                    summary { tabindex: "0", {texts.technical_details} }
                    p { class: "technical", lang: "en", {detail} }
                }
            }
            div { class: "buttons",
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    onclick: move |_| {
                        focus(near);
                        tests.close_note();
                    },
                    {texts.close}
                }
            }
        }
    }
}

/// What a program has said, if there is more than the text already says
fn technical(error: &TrialError) -> Option<String> {
    let says_more = matches!(
        error,
        TrialError::Refused { .. }
            | TrialError::Failed(_)
            | TrialError::Unclear(_)
            | TrialError::System(_)
    );
    says_more.then(|| error.to_string())
}

/// In the sidebar of every screen, as long as there is something to say
#[component]
pub fn TestStatus() -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let tests = use_context::<TestsState>();
    let models = use_context::<ModelsState>();
    let test = use_context::<ServerState>().test;
    // Not the whole test, which changes with every step
    let since = use_memo(move || test.read().as_ref().map(|testing| testing.since));
    let mut screen = state.screen;
    let line = tests.outside.read().clone();
    let color = |stage| match stage {
        Stage::Done => "on",
        Stage::WithoutResult => "bad",
        _ => "working",
    };

    rsx! {
        // Always present, so screen readers announce what appears later.
        p { class: "only-spoken", role: "status",
            if let Some(line) = &line {
                {line.text(texts)}
            }
        }
        if let Some(line) = line {
            section { class: "server test", aria_label: texts.nav_tests,
                h2 { aria_hidden: "true", {texts.nav_tests} }
                p { class: "server-state {color(line.stage)}", {line.stage.text(texts)} }
                p { class: "server-name", {line.key.clone()} }
                if let Some(since) = since() {
                    Elapsed { since }
                }
                if !tests.shows_details_of(&line.model_id) {
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        // "Show" alone says too little without the lines around it.
                        aria_label: format!("{}: {}", texts.show, line.key),
                        onclick: move |_| {
                            models.select(&line.model_id);
                            screen.set(Screen::Models);
                        },
                        {texts.show}
                    }
                }
            }
        }
    }
}

/// The result of the last test of this model, in its details
#[component]
pub fn LastTest(id: String) -> Element {
    let texts = use_context::<AppState>().texts();
    let tests = use_context::<TestsState>();
    let models = use_context::<ModelsState>();
    let results = tests.results.read();
    let not_read = tests.not_read.read();
    let overview = models.overview.read();
    let model = overview.as_ref().and_then(|overview| overview.model(&id));
    let Some(model) = model else {
        return rsx! {};
    };
    let report = results.of(model).next().cloned();
    if report.is_none() && results.unreadable == 0 && not_read.is_none() {
        return rsx! {};
    }

    rsx! {
        section { class: "part last-test",
            h3 { {texts.last_test} }
            if let Some(report) = report {
                Result { report }
            }
            if results.unreadable > 0 {
                p { class: "hint", {(texts.results_unreadable)(results.unreadable)} }
            }
            if let Some(error) = not_read.as_ref() {
                p { class: "hint", {texts.results_not_read} }
                details {
                    summary { tabindex: "0", {texts.technical_details} }
                    p { class: "technical", lang: "en", {error.clone()} }
                }
            }
        }
    }
}

/// One line of the result: in words, and below it in numbers
struct Row {
    label: &'static str,
    words: String,
    numbers: Vec<String>,
}

#[component]
fn Result(report: Report) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let doubts: Vec<String> = report.doubts().iter().map(texts.doubt).collect();
    let harmed = report.jobs.iter();
    let harmed = harmed.filter(|job| job.problem == Some(JobProblem::Harm));
    let wrong_cases: Vec<CaseResult> = report
        .cases
        .iter()
        .filter(|case| case.outcome != CaseOutcome::Passed)
        .cloned()
        .collect();
    let open_jobs: Vec<JobResult> = report
        .jobs
        .iter()
        .filter(|job| job.outcome != CaseOutcome::Passed)
        .cloned()
        .collect();

    rsx! {
        p { class: "hint", {tested_with(&report, language)} }
        for job in harmed {
            p { class: "harm", role: "note", {(texts.harm)((texts.job_name)(job.job))} }
        }
        dl { class: "facts",
            for row in rows(&report, language) {
                div { key: "{row.label}",
                    dt { {row.label} }
                    dd {
                        {row.words}
                        for number in row.numbers {
                            span { class: "hint in-numbers", {number} }
                        }
                    }
                }
            }
        }
        if !wrong_cases.is_empty() {
            details { class: "failed",
                summary { tabindex: "0", {(texts.failed_calls)(wrong_cases.len())} }
                ul {
                    for case in wrong_cases {
                        li { key: "{case.case:?}",
                            Failed {
                                name: (texts.case_name)(case.case),
                                why: (texts.case_failed)(case.case, case.outcome),
                                answer: case.answer,
                            }
                        }
                    }
                }
            }
        }
        if !open_jobs.is_empty() {
            details { class: "failed",
                summary { tabindex: "0", {(texts.failed_jobs)(open_jobs.len())} }
                ul {
                    for job in open_jobs {
                        li { key: "{job.job:?}",
                            Failed {
                                name: (texts.job_name)(job.job),
                                why: (texts.job_failed)(job.outcome, job.problem),
                                answer: job.answer,
                            }
                        }
                    }
                }
            }
        }
        if !doubts.is_empty() {
            p { class: "warning", {(texts.hard_to_compare)(&doubts)} }
        }
        if report.thinks_always() {
            p { class: "hint", {texts.thinks_always} }
        }
        p { class: "hint", {texts.about_tool_calls} }
    }
}

/// One question or job that did not go well
#[component]
fn Failed(name: &'static str, why: &'static str, answer: Option<String>) -> Element {
    let texts = use_context::<AppState>().texts();
    rsx! {
        strong { {name} }
        p { {why} }
        if let Some(answer) = answer {
            p { class: "hint", {texts.last_answer} ":" }
            // The questions are in English, so the answers are too.
            p { class: "technical", lang: "en", {answer} }
        }
    }
}

fn tested_with(report: &Report, language: Language) -> String {
    let texts = language.texts();
    let program = match report.subject.program {
        Program::LlamaServer => "llama.cpp",
        Program::LmStudio => "LM Studio",
    };
    let date = report.date();
    let date = date.map_or_else(|| texts.unknown.to_owned(), |date| language.date(date));
    (texts.tested_with)(&date, &language.context(report.subject.context), program)
}

fn rows(report: &Report, language: Language) -> Vec<Row> {
    let texts = language.texts();
    let mut rows = vec![answer_row(&report.short_text, language)];
    match &report.long_text {
        LongText::Read { first, found, next } => {
            let found = match found {
                Some(true) => texts.found_in_long_text,
                Some(false) => texts.not_found_in_long_text,
                None => texts.long_text_unanswered,
            };
            let read = first.prompt_tokens.zip(first.prompt_per_second);
            let read = read.map(|(tokens, speed)| {
                (texts.read_speed)(&language.number(tokens), &speed_text(speed, language))
            });
            rows.push(Row {
                label: texts.long_wait,
                words: wait(first, language),
                numbers: read.into_iter().chain([found.to_owned()]).collect(),
            });
            rows.push(Row {
                label: texts.next_wait,
                words: wait(next, language),
                numbers: Vec::new(),
            });
        }
        LongText::LeftOut { context, needed } => rows.push(Row {
            label: texts.long_wait,
            words: (texts.long_text_left_out)(
                &language.context(*context),
                &language.number(*needed),
            ),
            numbers: Vec::new(),
        }),
    }
    rows.push(Row {
        label: texts.tool_calls,
        words: (texts.right_of)(report.passed(), report.cases.len()),
        numbers: Vec::new(),
    });
    rows.push(Row {
        label: texts.small_jobs,
        words: if report.jobs.is_empty() {
            texts.jobs_left_out.to_owned()
        } else {
            (texts.done_of)(report.jobs_done(), report.jobs.len())
        },
        numbers: Vec::new(),
    });
    rows
}

fn answer_row(speed: &Speed, language: Language) -> Row {
    let texts = language.texts();
    let words = match speed.answer_per_second {
        None => texts.unknown,
        Some(speed) if speed < READING.start => texts.slower_than_reading,
        Some(speed) if speed < READING.end => texts.like_reading,
        Some(_) => texts.faster_than_reading,
    };
    let numbers = speed.answer_per_second;
    let numbers = numbers.map(|speed| (texts.token_speed)(&speed_text(speed, language)));
    Row {
        label: texts.answer_speed,
        words: words.to_owned(),
        numbers: Vec::from_iter(numbers),
    }
}

/// How long nothing is to be seen after a question
fn wait(speed: &Speed, language: Language) -> String {
    let texts = language.texts();
    match speed.first_token_seconds {
        Some(seconds) => (texts.answer_begins_after)(&time(seconds, language)),
        None => texts.unknown.to_owned(),
    }
}

/// `0,8 Sekunden`, `42 Sekunden`, `2 Min. 5 Sek.`
fn time(seconds: f64, language: Language) -> String {
    let texts = language.texts();
    if seconds < 9.95 {
        return (texts.seconds)(&language.decimal(seconds, 1));
    }
    let whole = seconds.round() as u64;
    if whole < 100 {
        return (texts.seconds)(&language.number(whole));
    }
    (texts.minutes_and_seconds)(whole / 60, whole % 60)
}

fn speed_text(speed: f64, language: Language) -> String {
    if speed < 99.95 {
        language.decimal(speed, 1)
    } else {
        language.number(speed.round() as u64)
    }
}
