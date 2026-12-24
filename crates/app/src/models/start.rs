//! The buttons that start, switch and stop a model, at the top of its details.

use dioxus::prelude::*;
use llm_core::memory::Verdict;
use llm_core::model::{Format, Source, Status};
use llm_core::overview::judge;
use llm_core::registry::Runner;

use super::state::{ListState, ModelsState};
use crate::server::{Activity, Elapsed, EndButton, Place, ServerState, focus, focus_on};
use crate::state::AppState;

#[component]
pub fn Controls(id: String) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let server = use_context::<ServerState>();
    let models = use_context::<ModelsState>();
    let mut question = server.question;
    let mut place: Place = use_signal(|| None);
    // The question belongs to the details that are open now.
    use_drop(move || {
        if question.peek().is_some() {
            question.set(None);
        }
    });

    let overview = models.overview.read();
    let list = models.list.read();
    let Some((overview, model)) = overview
        .as_ref()
        .and_then(|overview| Some((overview, overview.model(&id)?)))
    else {
        return rsx! {};
    };
    let ListState::Open(start_list) = &*list else {
        return rsx! {};
    };
    if model.status != Status::Ready || model.source == Source::Ollama {
        return rsx! {};
    }
    let entries: Vec<_> = start_list.entries_for(model).collect();
    let can_start = |runner: &Runner| matches!(runner, Runner::LlamaCpp { .. });
    if !entries.iter().any(|c| can_start(&c.entry.runner)) {
        let soon = match model.format {
            Format::Gguf => texts.gguf_soon,
            Format::Mlx => texts.mlx_soon,
        };
        return rsx! {
            div { class: "control", p { class: "hint", {soon} } }
        };
    }

    let view = server.view(&list.entries());
    let is_running = |key: &str| view.key.as_deref() == Some(key);
    let mine = entries.iter().find(|c| is_running(&c.entry.key));
    let others: Vec<_> = entries
        .iter()
        .filter(|c| can_start(&c.entry.runner) && !is_running(&c.entry.key))
        .collect();
    // Without the state, nobody knows what a start would replace.
    let knows = !matches!(view.activity, Activity::Checking | Activity::Unknown);
    let can_start_now = knows && !view.is_own && view.activity != Activity::Other;
    let judged =
        |context| move |configured| judge(model, Some(configured), context, overview.limit());

    let asked = question.read().clone();
    let asked = others
        .iter()
        .find(|c| can_start_now && Some(&c.entry.key) == asked.as_ref());
    let chosen_context = models.selection.read().as_ref().map(|s| s.context);
    // The context above the calculation only changes the calculation.
    let other_context = others
        .iter()
        .map(|c| c.entry.context)
        .find(|context| can_start_now && Some(*context) != chosen_context);
    let is_tight = mine.is_some_and(|c| {
        view.is_own
            && view.activity == Activity::Loading
            && judged(c.entry.context)(c).verdict == Verdict::Tight
    });

    rsx! {
        div {
            class: "control",
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            if let Some(mine) = mine {
                div { class: "running",
                    span { class: "running-word", {view.word(texts, server.port())} }
                    if entries.len() > 1 {
                        code { {mine.entry.key.clone()} }
                    }
                    if let Some(since) = view.since {
                        Elapsed { since }
                    }
                    // On the other side than Start, so a double click there never ends it again.
                    if let Some(end) = view.end() {
                        EndButton { end, name: view.name.clone(), near: place }
                    }
                }
            }
            if view.activity == Activity::Waiting && mine.is_some() {
                p { class: "hint", {texts.waiting_hint} }
            }
            if is_tight {
                p { class: "hint", {texts.tight_hint} }
            }
            if let Some(asked) = asked {
                div {
                    class: "question",
                    role: "group",
                    aria_labelledby: "too-big",
                    tabindex: "-1",
                    onkeydown: move |event| {
                        if event.key() == Key::Escape {
                            // Would also close the details.
                            event.stop_propagation();
                            focus(place);
                            question.set(None);
                        }
                    },
                    // VoiceOver reads the question when it gets the focus.
                    onmounted: move |event| focus_on(event.data()),
                    p { id: "too-big",
                        {
                            let judgement = judged(asked.entry.context)(asked);
                            let limit = judgement.limit.map(|limit| language.size(limit.bytes));
                            let need = language.estimate(judgement.need);
                            (texts.too_big_question)(&need, &limit.unwrap_or_default())
                        }
                    }
                    div { class: "buttons",
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                focus(place);
                                question.set(None);
                            },
                            {texts.cancel}
                        }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: {
                                let entry = asked.entry.clone();
                                move |_| {
                                    focus(place);
                                    server.start(entry.clone());
                                }
                            },
                            {texts.start_anyway}
                        }
                    }
                }
            } else if !others.is_empty() {
                div { class: "buttons",
                    for configured in others {
                        button {
                            key: "{configured.entry.key}",
                            r#type: "button",
                            class: "button",
                            class: if mine.is_none() { "primary" },
                            tabindex: "0",
                            disabled: !can_start_now,
                            onclick: {
                                let entry = configured.entry.clone();
                                let judgement = judged(entry.context)(configured);
                                move |_| {
                                    if judgement.verdict == Verdict::TooBig {
                                        question.set(Some(entry.key.clone()));
                                    } else {
                                        focus(place);
                                        server.start(entry.clone());
                                    }
                                }
                            },
                            match (view.runs() || view.is_own, entries.len() > 1) {
                                (false, false) => texts.start.to_owned(),
                                (false, true) => (texts.start_key)(&configured.entry.key),
                                (true, false) => texts.switch.to_owned(),
                                (true, true) => (texts.switch_key)(&configured.entry.key),
                            }
                        }
                    }
                }
                if let Some(context) = other_context {
                    p { class: "hint", {(texts.starts_with_context)(&language.context(context))} }
                }
                if view.activity == Activity::Other {
                    p { class: "hint", {(texts.why_port_in_use)(server.port())} }
                } else if let (true, None, Some(name)) = (view.is_own, mine, &view.name) {
                    p { class: "hint", {(texts.other_is_busy)(name)} }
                }
            }
        }
    }
}
