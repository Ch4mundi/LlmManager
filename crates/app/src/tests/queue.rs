//! Several tests in one go, as the Tests screen shows them: the questions before, what is going on, and
//! what has become of each model.

use dioxus::prelude::*;
use llm_core::compare::AT_MOST;
use llm_core::control::Occupant;
use llm_core::i18n::Language;
use llm_core::paths::Paths;
use llm_core::trial::{Ending, Former, PowerHint};

use crate::server::{
    Elapsed, Place, ServerState, focus, focus_on, reason_text, sentence, technical_lines,
};
use crate::state::AppState;
use crate::tests_state::{
    Before, CancelButtons, TestsState, Turn, Waiting, technical, what_it_does,
};

/// Everything that needs a yes before the first test, in one place
#[component]
pub fn QueueQuestion(near: Place) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let tests = use_context::<TestsState>();
    let port = use_context::<ServerState>().llama_port();
    let is_preparing = (tests.is_preparing)();
    let before = tests.before.read();

    rsx! {
        // Always present, so screen readers announce it.
        div { class: "tests-more", role: "status",
            if is_preparing {
                p { class: "hint", {texts.preparing_tests} }
            }
        }
        if let Some(before) = before.as_ref() {
            div {
                id: "before-tests-question",
                class: "notice question",
                role: "group",
                aria_labelledby: "before-tests",
                tabindex: "-1",
                onkeydown: move |event| {
                    if event.key() == Key::Escape {
                        focus(near);
                        tests.close_question();
                    }
                },
                // VoiceOver reads the question when it gets the focus.
                onmounted: move |event| focus_on(event.data()),
                div { id: "before-tests",
                    ul {
                        for line in lines(before, language, port) {
                            li { key: "{line}", {line.clone()} }
                        }
                    }
                    p {
                        {(texts.test_these_question)(before.wishes.len())}
                        " "
                        {(texts.takes_about)(&language.minutes(before.minutes.clone()))}
                    }
                }
                div { class: "buttons",
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| {
                            focus(near);
                            tests.close_question();
                        },
                        {texts.cancel}
                    }
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| {
                            focus(near);
                            tests.agree_to_all();
                        },
                        if unloads(before) {
                            {texts.unload_and_test}
                        } else if speaks_against(before) {
                            {texts.test_anyway}
                        } else {
                            {texts.test}
                        }
                    }
                }
            }
        }
    }
}

fn unloads(before: &Before) -> bool {
    let mut occupants = before.occupants.iter().flatten();
    occupants.any(|occupant| matches!(occupant, Occupant::LmStudio(_)))
}

fn speaks_against(before: &Before) -> bool {
    let is_too_big = before.wishes.iter().any(|(wish, _)| wish.too_big.is_some());
    is_too_big
        || before
            .occupants
            .iter()
            .any(|occupants| !occupants.is_empty())
}

/// One sentence for everything that speaks against the tests. What is the same for several models is
/// only there once.
fn lines(before: &Before, language: Language, port: u16) -> Vec<String> {
    let texts = language.texts();
    let (mut own, mut shared) = (Vec::new(), Vec::new());
    for ((wish, _), occupants) in before.wishes.iter().zip(&before.occupants) {
        let key = &wish.entry.key;
        if let Some(limit) = wish.too_big {
            let need = language.estimate(wish.need);
            let too_big = (texts.too_big_question)(&need, &language.size(limit.bytes));
            own.push(format!("{key}: {too_big}"));
        }
        for occupant in occupants {
            let sentence = sentence(occupant, language, port);
            if matches!(occupant, Occupant::OtherApps(_)) {
                // How much is missing depends on the model.
                own.push(format!("{key}: {sentence}"));
            } else if !shared.contains(&sentence) {
                shared.push(sentence);
            }
        }
    }
    let former = before.makes_room().map(|former| match former.entry {
        Some(_) => (texts.former_comes_back)(&former.name),
        None => (texts.stopped_for_test)(&former.name),
    });
    let not_again = unloads(before).then(|| texts.not_loaded_again.to_owned());
    let power = before.power.iter().map(|hint| match hint {
        PowerHint::LowBattery(percent) => (texts.low_battery)(*percent),
        PowerHint::LowPowerMode => texts.low_power_mode.to_owned(),
    });
    let shared = own.into_iter().chain(shared).chain(not_again);
    shared.chain(former).chain(power).collect()
}

/// What the queue is doing right now
#[component]
pub fn QueueRunning(near: Place) -> Element {
    let texts = use_context::<AppState>().texts();
    let tests = use_context::<TestsState>();
    let test = use_context::<ServerState>().test;
    let test = test.read();
    let queue = tests.queue.read();
    let testing = test.as_ref();
    let Some((testing, place)) = testing.and_then(|t| Some((t, t.in_queue.as_ref()?))) else {
        return rsx! {};
    };
    let former = tests.starting_former();
    // Then all tests are over.
    let current = former.is_none().then_some(place.number);
    let title = match (former, testing.position()) {
        (Some(former), _) => former,
        (None, Some((number, of))) => format!("{}: {}", (texts.test_of)(number, of), testing.key),
        (None, None) => testing.key.clone(),
    };

    rsx! {
        section { class: "queue", aria_labelledby: "queue-title",
            div { class: "running",
                h2 { id: "queue-title", {title} }
                Elapsed { since: testing.since }
            }
            p { class: "running-word", {what_it_does(testing, texts)} }
            Waiting {}
            if let Some(queue) = queue.as_ref().filter(|queue| queue.turns.len() > 1) {
                Turns { turns: queue.turns.clone(), current }
            }
            p { class: "hint", {texts.mac_stays_awake} }
            CancelButtons { near }
        }
    }
}

/// Which models have a result now, and which have none and why
#[component]
pub fn QueueSummary(near: Place) -> Element {
    let texts = use_context::<AppState>().texts();
    let tests = use_context::<TestsState>();
    let queue = tests.queue.read();
    let over = queue.as_ref().filter(|queue| queue.is_over());
    let tested = over.map_or_else(Vec::new, |queue| tests.compared_after(queue));

    rsx! {
        // Always present, so screen readers announce it.
        div { role: "status",
            if let Some(queue) = over {
                section { class: "queue", aria_labelledby: "summary-title",
                    div { class: "running",
                        h2 { id: "summary-title",
                            if queue.is_cancelled {
                                {texts.tests_cancelled}
                            } else if queue.turns.len() > 1 {
                                {(texts.tests_done)(queue.with_result(), queue.turns.len())}
                            } else if queue.with_result() == 1 {
                                {texts.test_done}
                            } else {
                                {texts.test_without_result}
                            }
                        }
                        div { class: "buttons",
                            if (2..=AT_MOST).contains(&tested.len()) {
                                button {
                                    r#type: "button",
                                    class: "button",
                                    tabindex: "0",
                                    aria_label: texts.compare_tested,
                                    // The comparison gets the focus by itself.
                                    onclick: move |_| tests.compare(tested.clone()),
                                    {texts.compare}
                                }
                            }
                            button {
                                r#type: "button",
                                class: "button",
                                tabindex: "0",
                                onclick: move |_| {
                                    focus(near);
                                    tests.close_summary();
                                },
                                {texts.close}
                            }
                        }
                    }
                    Turns { turns: queue.turns.clone(), current: None }
                    if let (Some(name), Some(outcome)) = (queue.former_key(), &queue.outcome) {
                        match outcome {
                            Former::AsBefore => rsx! {},
                            Former::Started => rsx! { p { {(texts.former_started)(&name)} } },
                            Former::LeftAlone => rsx! { p { {(texts.former_left_alone)(&name)} } },
                            Former::Unknown => rsx! { p { {(texts.former_unknown)(&name)} } },
                            Former::NotStarted(failure) => rsx! {
                                p { {(texts.former_not_started)(&name)} }
                                Reason { failure: failure.clone() }
                            },
                        }
                    }
                }
            }
        }
    }
}

/// Every model of the queue. `current`: the one that is being tested
#[component]
fn Turns(turns: Vec<Turn>, current: Option<usize>) -> Element {
    let texts = use_context::<AppState>().texts();
    let word = |number: usize, turn: &Turn| match &turn.ended {
        None if current == Some(number) => ("working", texts.turn_runs),
        None => ("off", texts.turn_waits),
        Some(ended) => match ended.tested.ending {
            Ending::Done { .. } => ("on", texts.turn_done),
            Ending::Cancelled => ("off", texts.turn_cancelled),
            _ => ("bad", texts.turn_failed),
        },
    };

    rsx! {
        ul { class: "turns",
            for (number, turn) in turns.into_iter().enumerate() {
                li { key: "{number}",
                    span { class: "turn-name", {turn.key.clone()} }
                    span { class: "server-state {word(number, &turn).0}", {word(number, &turn).1} }
                    if let Some(ended) = &turn.ended {
                        WhyNot { ended: ended.clone() }
                    }
                }
            }
        }
    }
}

/// Why there is no result, or what is wrong with it
#[component]
fn WhyNot(ended: llm_core::trial::Turn) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let port = use_context::<ServerState>().llama_port();
    let has_result = matches!(ended.tested.ending, Ending::Done { .. });
    let why = match &ended.tested.ending {
        Ending::Done { not_stored, .. } => not_stored
            .as_ref()
            .map(|detail| (texts.test_not_stored.to_owned(), Some(detail.clone()))),
        Ending::Cancelled | Ending::NotStarted(_) => None,
        Ending::Asks(occupants) => {
            let occupants = occupants.iter();
            let sentences: Vec<String> = occupants.map(|o| sentence(o, language, port)).collect();
            Some((
                format!("{} {}", texts.why_turn_asks, sentences.join(" ")),
                None,
            ))
        }
        Ending::TakenOver => Some((texts.why_test_taken_over.to_owned(), None)),
        Ending::Occupied => Some((texts.why_turn_occupied.to_owned(), None)),
        Ending::Failed(error) => {
            Some(((texts.why_test_failed)(error).to_owned(), technical(error)))
        }
    };

    rsx! {
        div { class: "why",
            if let Some((why, detail)) = why {
                p { {why} }
                if let Some(detail) = detail {
                    details {
                        summary { tabindex: "0", {texts.technical_details} }
                        p { class: "technical", lang: "en", {detail} }
                    }
                }
            }
            if let Ending::NotStarted(failure) = &ended.tested.ending {
                Reason { failure: failure.clone() }
            }
            if ended.began_warm && has_result {
                p { class: "hint", {texts.began_warm} }
            }
            if let Some(failure) = &ended.tested.left {
                p { {texts.test_left_something} }
                Reason { failure: failure.clone() }
            }
        }
    }
}

/// Why something did not start or stop
#[component]
fn Reason(failure: llm_core::control::Failure) -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let paths = use_context::<Paths>();
    let port = use_context::<ServerState>().llama_port();

    rsx! {
        p { {reason_text(&failure.reason, state.language(), &paths, port)} }
        if let Some(lines) = technical_lines(&failure) {
            details {
                summary { tabindex: "0", {texts.technical_details} }
                // Scrolls, so the keyboard must be able to reach it.
                pre { class: "technical log", tabindex: "0", lang: "en", {lines} }
            }
        }
    }
}
