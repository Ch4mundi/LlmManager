//! The buttons that start, switch and stop a model, at the top of its details.

use dioxus::prelude::*;
use llm_core::memory::{Verdict, default_context};
use llm_core::model::{Format, Model, Source, Status};
use llm_core::overview::{StartList, judge};
use llm_core::registry::{Entry, Runner};
use llm_core::zsh_sync;

use super::state::{ListState, ModelsState};
use crate::server::{
    Activity, Elapsed, EndButton, Host, Place, ServerState, View, focus, focus_on,
};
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
    if model.status != Status::Ready {
        return rsx! {};
    }
    let views = server.views(&list.entries());
    let mine = views.of(model);
    if model.source == Source::Ollama {
        return match &mine[..] {
            [] => rsx! {},
            [view, ..] => rsx! {
                div { class: "control",
                    div { class: "running",
                        span { class: "running-word", {view.word(texts, 0)} }
                    }
                    p { class: "hint", {(texts.ollama_hint)(&model.name)} }
                }
            },
        };
    }

    let chosen_context = models.selection.read().as_ref().map(|s| s.context);
    let candidates = candidates(start_list, model, chosen_context);
    let entries = candidates.len();
    // It runs, but with the settings from before a change.
    let is_outdated = |candidate: &Candidate| {
        let mut views = mine.iter();
        views.any(|view| view.is_outdated && candidate.is_running(view))
    };
    let has_outdated = candidates.iter().any(is_outdated);
    // llama-serve reads the list of the terminal commands, so without the change there, a restart
    // would be refused. The message above the list of models says what to do.
    let can_restart = {
        let look = models.sync.look.read();
        let state = look.as_ref().map(|look| &look.state);
        state == Some(&zsh_sync::State::Same)
    };
    let others: Vec<_> = candidates
        .iter()
        .filter(|candidate| {
            !mine.iter().any(|view| candidate.is_running(view))
                || can_restart && is_outdated(candidate)
        })
        .collect();
    let can_start_now = |candidate: &Candidate| {
        let knows = match (candidate.is_lm_studio(), views.llama) {
            // Without the state, nobody knows what a start would replace.
            (_, Activity::Checking) => false,
            // LM Studio works without llama-server and its port.
            (true, _) => true,
            (false, activity) => !matches!(activity, Activity::Unknown | Activity::Other),
        };
        knows && !views.main.is_own
    };
    let judged = |entry: &Entry| {
        let configured = start_list.entry_or_main(model, Some(&entry.key));
        judge(model, configured, entry.context, overview.limit())
    };

    let asked = question.read().clone();
    let asked = others
        .iter()
        .find(|c| can_start_now(c) && Some(&c.entry.key) == asked.as_ref());
    // What the context above the calculation means: nothing for llama-server, whose entry decides.
    let context_hint = others.iter().filter(|c| can_start_now(c)).find_map(|c| {
        let context = language.context(c.entry.context);
        if c.is_lm_studio() {
            Some((texts.starts_with_chosen)(&context))
        } else {
            (Some(c.entry.context) != chosen_context).then(|| (texts.starts_with_context)(&context))
        }
    });
    let is_tight = |view: &View| {
        let loads = view.is_own && view.activity == Activity::Loading;
        let entry = view.entry.as_ref().filter(|_| loads);
        entry.is_some_and(|entry| judged(entry).verdict == Verdict::Tight)
    };
    let in_lm_studio = |view: &&View| matches!(view.host, Host::LmStudio(Some(_)));
    let is_in_lm_studio = mine.iter().any(in_lm_studio);
    let cannot_start = match model.format {
        _ if !candidates.is_empty() => None,
        Format::Gguf => Some(texts.gguf_without_entry),
        Format::Mlx => Some(texts.mlx_without_key),
    };
    let needs_port = others.iter().any(|candidate| !candidate.is_lm_studio());

    rsx! {
        div {
            class: "control",
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            for view in mine.iter() {
                div { class: "running",
                    span { class: "running-word", {view.word(texts, server.llama_port())} }
                    if let Some(entry) = view.entry.as_ref().filter(|_| entries > 1) {
                        code { {entry.key.clone()} }
                    }
                    if let Some(since) = view.since {
                        Elapsed { since }
                    }
                    // On the other side than Start, so a double click there never ends it again.
                    if let Some(end) = view.end() {
                        EndButton { end, name: view.name.clone(), near: place }
                    }
                }
                if view.activity == Activity::Waiting {
                    p { class: "hint", {texts.waiting_hint} }
                }
                if view.activity == Activity::LateLoad {
                    p { class: "hint", {texts.late_load_hint} }
                }
                if let Host::LmStudio(Some(instance)) = &view.host && !instance.is_own() {
                    p { class: "hint",
                        {texts.not_from_app}
                        if instance.identifier.is_none() {
                            " "
                            {texts.unload_it_there}
                        }
                    }
                }
                if is_tight(view) {
                    p { class: "hint", {texts.tight_hint} }
                }
            }
            if has_outdated {
                p { class: "hint", role: "status", {texts.changes_after_restart} }
            }
            if let Some(why) = cannot_start {
                p { class: "hint", {why} }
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
                            let judgement = judged(&asked.entry);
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
                    for candidate in &others {
                        button {
                            key: "{candidate.entry.key}",
                            r#type: "button",
                            class: "button",
                            class: if mine.is_empty() { "primary" },
                            tabindex: "0",
                            disabled: !can_start_now(candidate),
                            onclick: {
                                let entry = candidate.entry.clone();
                                let judgement = judged(&entry);
                                move |_| {
                                    if judgement.verdict == Verdict::TooBig {
                                        question.set(Some(entry.key.clone()));
                                    } else {
                                        focus(place);
                                        server.start(entry.clone());
                                    }
                                }
                            },
                            match (views.runs(), entries > 1) {
                                _ if is_outdated(candidate) => texts.restart.to_owned(),
                                _ if is_in_lm_studio && candidate.is_lm_studio() => {
                                    let context = language.context(candidate.entry.context);
                                    (texts.restart_with_context)(&context)
                                }
                                (_, false) if is_in_lm_studio => {
                                    texts.start_in_llama_cpp.to_owned()
                                }
                                (false, false) => texts.start.to_owned(),
                                (false, true) => (texts.start_key)(&candidate.entry.key),
                                (true, false) => texts.switch.to_owned(),
                                (true, true) => (texts.switch_key)(&candidate.entry.key),
                            }
                        }
                    }
                }
                if let Some(hint) = context_hint.filter(|_| !is_in_lm_studio) {
                    p { class: "hint", {hint} }
                }
                if views.llama == Activity::Other && needs_port {
                    p { class: "hint", {(texts.why_port_in_use)(server.llama_port())} }
                } else if let (true, [], Some(name)) = (views.main.is_own, &mine[..], &views.main.name) {
                    p { class: "hint", {(texts.other_is_busy)(name)} }
                }
            }
        }
    }
}

/// A button that starts the model
struct Candidate {
    entry: Entry,
}

impl Candidate {
    fn is_lm_studio(&self) -> bool {
        matches!(self.entry.runner, Runner::LmStudio { .. })
    }

    /// Whether this button would change nothing.
    fn is_running(&self, view: &View) -> bool {
        if let Host::LmStudio(Some(instance)) = &view.host {
            let is_same_context = |context| context == self.entry.context;
            // By name, because there may be no entry for it any more.
            return self.is_lm_studio()
                && instance.identifier.as_ref() == Some(&self.entry.model_name())
                && (view.is_own || instance.context.is_none_or(is_same_context));
        }
        let entry = view.entry.as_ref();
        entry.is_some_and(|entry| entry.key == self.entry.key)
    }
}

/// LM Studio needs no entry and takes the context that is chosen in the details.
fn candidates(list: &StartList, model: &Model, chosen_context: Option<u64>) -> Vec<Candidate> {
    let mut entries: Vec<Entry> = list.entries_for(model).map(|c| c.entry.clone()).collect();
    if let (true, Format::Mlx, Some(lms_key)) = (entries.is_empty(), model.format, &model.lms_key) {
        entries.push(list.lm_studio_entry(lms_key, default_context(model)));
    }
    for entry in &mut entries {
        if let (Runner::LmStudio { .. }, Some(context)) = (&entry.runner, chosen_context) {
            entry.context = context;
        }
    }
    entries
        .into_iter()
        .map(|entry| Candidate { entry })
        .collect()
}
