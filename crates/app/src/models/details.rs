//! Everything about one model: what it needs, how it starts, and its files.

use std::collections::HashSet;
use std::path::PathBuf;

use dioxus::prelude::*;
use llm_core::draft::Input;
use llm_core::flags;
use llm_core::memory::{DEFAULT_CONTEXT, Judgement, context_choices};
use llm_core::model::{Format, Model, Source, Status};
use llm_core::overview::{Configured, judge};
use llm_core::paths::Paths;
use llm_core::registry;
use tokio::task::spawn_blocking;

use super::connection::Connection;
use super::edit::{AddEntry, EditForm, EntryActions, Report};
use super::files::Files;
use super::removal::Delete;
use super::start::Controls;
use super::state::{ListState, ModelsState};
use super::{actions, reasons};
use crate::downloads::{DownloadsState, OwnDownload};
use crate::parts::{Answer, Calculation, VerdictLabel};
use crate::server::Place;
use crate::state::AppState;
use crate::status::RoomNow;
use crate::tests_state::LastTest;

#[component]
pub fn Details(id: String) -> Element {
    let texts = use_context::<AppState>().texts();
    let models = use_context::<ModelsState>();
    let overview = models.overview.read();
    let Some(model) = overview.as_ref().and_then(|overview| overview.model(&id)) else {
        return rsx! {};
    };
    let form = {
        let form = models.editing.form.read();
        let form = form.as_ref().filter(|form| form.model == id);
        form.map(|form| form.number)
    };
    let mut subtitle = vec![model.source.name(), model.format.name()];
    subtitle.extend(model.quantization.as_deref());

    rsx! {
        section {
            class: "details",
            aria_labelledby: "details-title",
            onkeydown: move |event| {
                // Some keyboards for other languages end a word with Escape.
                if event.key() != Key::Escape || event.is_composing() {
                    return;
                }
                if models.editing.form.peek().is_some() {
                    models.leave_form();
                } else {
                    models.close_details();
                }
            },
            header {
                div {
                    h2 { id: "details-title", "{model.name}" }
                    p { class: "hint", {subtitle.join(" · ")} }
                }
                button {
                    r#type: "button",
                    class: "close",
                    tabindex: "0",
                    aria_label: texts.close_details,
                    title: texts.close_details,
                    onclick: move |_| models.close_details(),
                    span { aria_hidden: "true", "×" }
                }
            }
            for number in form {
                EditForm { key: "{number}", id: id.clone() }
            }
            if form.is_none() {
                Controls { id: id.clone() }
                // The part above stays. This one scrolls, so the keyboard must be able to reach it.
                div {
                    class: "details-body",
                    role: "group",
                    aria_labelledby: "details-title",
                    tabindex: "0",
                    Connection { id: id.clone() }
                    if let Some(path) = model.location() {
                        Actions { path: path.to_owned() }
                    }
                    LastTest { id: id.clone() }
                    if model.status == Status::Ready {
                        Memory { id: id.clone() }
                        Entries { id: id.clone() }
                    } else {
                        NotReady { id: id.clone() }
                    }
                    Facts { id: id.clone() }
                    Files { id: id.clone() }
                    Delete { id: id.clone() }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Copied,
    CopyFailed,
    ShowFailed,
}

#[component]
fn Actions(path: PathBuf) -> Element {
    let texts = use_context::<AppState>().texts();
    let mut outcome = use_signal(|| None::<Outcome>);
    let to_show = path.clone();

    rsx! {
        div { class: "actions",
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                onclick: move |_| {
                    let path = to_show.clone();
                    async move {
                        outcome.set(None);
                        let shown = spawn_blocking(move || actions::show_in_finder(&path)).await;
                        if !succeeded("show in Finder", shown) {
                            outcome.set(Some(Outcome::ShowFailed));
                        }
                    }
                },
                {texts.show_in_finder}
            }
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                onclick: move |_| {
                    let path = path.clone();
                    async move {
                        // Also makes a second click visible.
                        outcome.set(None);
                        let copied = spawn_blocking(move || actions::copy_path(&path)).await;
                        outcome.set(Some(if succeeded("copy path", copied) {
                            Outcome::Copied
                        } else {
                            Outcome::CopyFailed
                        }));
                    }
                },
                {texts.copy_path}
            }
            p { role: "status",
                match outcome() {
                    Some(Outcome::Copied) => texts.path_copied,
                    Some(Outcome::CopyFailed) => texts.copy_failed,
                    Some(Outcome::ShowFailed) => texts.show_failed,
                    None => "",
                }
            }
        }
    }
}

pub(in crate::models) fn succeeded(
    action: &str,
    result: Result<std::io::Result<()>, tokio::task::JoinError>,
) -> bool {
    match result {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            error!("{action}: {error}");
            false
        }
        Err(error) => {
            error!("{action} crashed: {error}");
            false
        }
    }
}

/// Replaces the calculation, which would only show how much of the model is already there.
#[component]
fn NotReady(id: String) -> Element {
    let texts = use_context::<AppState>().texts();
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let downloads = use_context::<DownloadsState>();
    let own = use_memo(use_reactive!(|id| downloads
        .of_model(&id)
        .map(|own| own.id)));
    let overview = models.overview.read();
    let Some(model) = overview.as_ref().and_then(|overview| overview.model(&id)) else {
        return rsx! {};
    };
    if let Some(id) = own() {
        return rsx! { OwnDownload { id } };
    }

    rsx! {
        section { class: "part",
            h3 { {texts.unusable} }
            ul { class: "reasons",
                for reason in reasons(model, texts) {
                    li { {reason} }
                }
            }
            if let Status::Unreadable { file, error } = &model.status {
                p { class: "technical", lang: "en", {paths.short(file)} ": {error}" }
            }
            p { class: "hint", {texts.why_not_ready} }
        }
    }
}

#[component]
fn Memory(id: String) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let models = use_context::<ModelsState>();
    let overview = models.overview.read();
    let list = models.list.read();
    let selection = models.selection.read();
    let Some((overview, model, selection)) = overview
        .as_ref()
        .and_then(|overview| Some((overview, overview.model(&id)?, selection.as_ref()?)))
    else {
        return rsx! {};
    };

    // What a start in Splash needs is interesting before the first one too.
    let new = match &*list {
        ListState::Open(list) => list.new_splash_entry(model),
        ListState::Reading | ListState::Failed { .. } => None,
    };
    let new = new.map(|entry| Configured::new(entry, None));
    let mut entries = entries_for(&list, model);
    let main = match &*list {
        ListState::Open(list) => list.main_entry(model),
        ListState::Reading | ListState::Failed { .. } => None,
    };
    entries.extend(&new);
    let is_chosen =
        |configured: &&&Configured| Some(&configured.entry.key) == selection.key.as_ref();
    let used = entries.iter().find(is_chosen).copied().or(main);
    let programs = programs_of(&entries);
    let used_key = used.map(|configured| configured.entry.key.clone());
    let has_flags = used.is_some_and(|configured| !configured.entry.extra_flags.is_empty());
    let judgement = judge(model, used, selection.context, overview.limit());
    let too_small = selection.context < DEFAULT_CONTEXT;
    let mut choices = context_choices(model);
    // The form for the entry takes other numbers too.
    if let Err(index) = choices.binary_search(&selection.context) {
        choices.insert(index, selection.context);
    }

    rsx! {
        section { class: "part",
            h3 { {texts.memory} }
            Answer { judgement: judgement.clone() }
            RoomNow { id: id.clone(), judgement: judgement.clone() }

            fieldset { class: "segments", aria_describedby: "hermes",
                legend { {texts.context} }
                div {
                    for context in choices {
                        label { key: "{context}",
                            input {
                                r#type: "radio",
                                name: "context",
                                tabindex: "0",
                                value: "{context}",
                                checked: context == selection.context,
                                onchange: move |_| {
                                    models.change_selection(|selection| selection.context = context);
                                },
                            }
                            span { {language.context(context)} }
                        }
                    }
                }
                p { id: "hermes", class: if too_small { "warning" } else { "hint" },
                    if too_small { {texts.too_small_for_hermes} } else { {texts.hermes_hint} }
                }
            }

            if entries.len() > 1 {
                fieldset { class: "segments",
                    legend { {texts.flags_of} }
                    div {
                        for (key, program) in entries.iter().map(|c| (c.entry.key.clone(), c.entry.runner.program())) {
                            label { key: "{key}",
                                input {
                                    r#type: "radio",
                                    name: "entry",
                                    tabindex: "0",
                                    value: "{key}",
                                    checked: used_key.as_ref() == Some(&key),
                                    onchange: {
                                        let key = key.clone();
                                        move |_| {
                                            let key = Some(key.clone());
                                            models.change_selection(|selection| selection.key = key);
                                        }
                                    },
                                }
                                span {
                                    if programs > 1 {
                                        {(texts.key_in_program)(&key, program)}
                                    } else {
                                        {key.clone()}
                                    }
                                }
                            }
                        }
                    }
                }
            }

            Calculation { judgement }
            p { class: "hint",
                if let (1, true, Some(key)) = (entries.len(), has_flags, &used_key) {
                    {(texts.calculated_with)(key)}
                    " "
                }
                {texts.not_measured}
            }
        }
    }
}

fn entries_for<'a>(list: &'a ListState, model: &Model) -> Vec<&'a Configured> {
    match list {
        ListState::Open(list) => list.entries_for(model).collect(),
        ListState::Reading | ListState::Failed { .. } => Vec::new(),
    }
}

/// How many different programs start these entries
fn programs_of(entries: &[&Configured]) -> usize {
    let programs: HashSet<&str> = entries.iter().map(|c| c.entry.runner.program()).collect();
    programs.len()
}

/// How the model is started: its entries in `models.toml`.
#[component]
fn Entries(id: String) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let models = use_context::<ModelsState>();
    let mut place: Place = use_signal(|| None);
    let overview = models.overview.read();
    let list = models.list.read();
    let selection = models.selection.read();
    let Some((overview, model)) = overview
        .as_ref()
        .and_then(|overview| Some((overview, overview.model(&id)?)))
    else {
        return rsx! {};
    };
    let entries = entries_for(&list, model);
    let context = selection
        .as_ref()
        .map_or(DEFAULT_CONTEXT, |selection| selection.context);
    let missing = match &*list {
        _ if !entries.is_empty() => None,
        _ if model.source == Source::Ollama => Some(texts.ollama_only_listed),
        ListState::Reading => Some(texts.reading_list),
        ListState::Open(_) if model.format == Format::Mlx && model.lms_key.is_some() => {
            Some(texts.mlx_without_entry)
        }
        ListState::Open(_) => Some(texts.no_list_entry),
        // The message above the list already says it.
        ListState::Failed { .. } => return rsx! {},
    };
    let programs = programs_of(&entries);
    // The first start in Splash makes an entry of its own, but llama.cpp needs one too.
    let is_splash = |c: &&Configured| matches!(c.entry.runner, registry::Runner::Splash { .. });
    let is_only_splash = !entries.is_empty() && entries.iter().all(is_splash);

    rsx! {
        // Gets the keyboard focus when an entry is gone.
        section {
            class: "part",
            aria_labelledby: "entries-title",
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            h3 { id: "entries-title", {texts.model_list} }
            Report {}
            if let Some(missing) = missing {
                p { class: "hint", {missing} }
                AddEntry { id: id.clone() }
            }
            for configured in &entries {
                Entry {
                    key: "{configured.entry.key}",
                    title: configured.entry.key.clone(),
                    program: (programs > 1 || is_only_splash)
                        .then(|| configured.entry.runner.program()),
                    is_default: configured.is_default,
                    alias: configured.entry.model_name(),
                    context: language.number(configured.entry.context),
                    flags: configured.entry.extra_flags.clone(),
                    description: configured.entry.description.clone(),
                    notes: configured.entry.notes.clone(),
                    // With one entry, it would only repeat what is written above.
                    judgement: (entries.len() > 1)
                        .then(|| judge(model, Some(configured), context, overview.limit())),
                    OldPrompts { id: id.clone(), entry: configured.entry.clone() }
                    EntryActions {
                        id: id.clone(),
                        entry: configured.entry.clone(),
                        is_default: configured.is_default,
                        is_only: entries.len() == 1,
                        near: place,
                    }
                }
            }
            if is_only_splash {
                p { class: "hint", {texts.no_entry_for_llama_cpp} }
                AddEntry { id: id.clone() }
            }
        }
    }
}

#[component]
fn Entry(
    title: String,
    program: Option<&'static str>,
    is_default: bool,
    alias: String,
    context: String,
    flags: Vec<String>,
    description: String,
    notes: String,
    judgement: Option<Judgement>,
    children: Element,
) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());

    rsx! {
        article { class: "entry",
            h4 {
                code { {title} }
                if let Some(program) = program {
                    span { class: "tag program", {program} }
                }
                if is_default {
                    span { class: "tag", {texts.default_model} }
                }
            }
            if let Some(judgement) = judgement {
                p { class: "entry-verdict",
                    VerdictLabel {
                        verdict: judgement.verdict,
                        is_partly_on_ssd: judgement.moved_to_ssd > 0,
                    }
                    span { {language.estimate(judgement.need)} }
                }
            }
            if !description.is_empty() {
                p { {description} }
            }
            dl { class: "facts",
                div { dt { {texts.alias} } dd { code { {alias} } } }
                div { dt { {texts.context} } dd { {context} } }
                div { dt { {texts.extra_flags} }
                    dd {
                        if flags.is_empty() {
                            {texts.none}
                        } else {
                            code {
                                // A line break inside `--top-p` would look like two flags.
                                for (index, flag) in flags.iter().enumerate() {
                                    if index > 0 { " " }
                                    span { class: "flag", "{flag}" }
                                }
                            }
                        }
                    }
                }
            }
            if !notes.is_empty() {
                details {
                    summary { tabindex: "0", {texts.notes} }
                    p { class: "notes", {notes} }
                }
            }
            {children}
        }
    }
}

/// Not part of the calculation, so whoever does not limit it would wonder where the memory goes.
#[component]
fn OldPrompts(id: String, entry: registry::Entry) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let models = use_context::<ModelsState>();
    let is_llama_cpp = matches!(entry.runner, registry::Runner::LlamaCpp { .. });
    if !is_llama_cpp || flags::limit_old_prompts(&entry.extra_flags) {
        return rsx! {};
    }

    rsx! {
        div { class: "old-prompts",
            p { class: "hint", {(texts.keeps_prompts)(&language.size(flags::OLD_PROMPTS))} }
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                aria_label: (texts.limit_prompts_of)(&entry.key),
                onclick: move |_| models.edit(&id, Some(&entry.key), Input::Flags),
                {texts.limit_prompts}
            }
        }
    }
}

#[component]
fn Facts(id: String) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let overview = models.overview.read();
    let Some(model) = overview.as_ref().and_then(|overview| overview.model(&id)) else {
        return rsx! {};
    };
    let unknown = || texts.unknown.to_owned();
    let architecture = model.architecture.clone().unwrap_or_else(unknown);
    let max_context = model.max_context.map(|tokens| language.number(tokens));

    rsx! {
        section { class: "part",
            h3 { {texts.about_model} }
            dl { class: "facts",
                div { dt { {texts.architecture} } dd { {architecture} } }
                div { dt { {texts.max_context} } dd { {max_context.unwrap_or_else(unknown)} } }
                if let Some(key) = model.lms_key.clone() {
                    div { dt { {texts.lms_key} } dd { code { {key} } } }
                }
                if let Some(location) = model.location() {
                    div { dt { {texts.location} } dd { code { {paths.short(location)} } } }
                }
            }
        }
    }
}
