//! The Models screen: all models on this Mac with their memory verdict.

mod actions;
mod connection;
mod details;
mod edit;
mod files;
mod list;
mod start;
mod state;
mod sync;
#[cfg(test)]
mod tests;

use dioxus::prelude::*;
use llm_core::i18n::{Language, Texts};
use llm_core::import_zsh::Notice;
use llm_core::memory::{DEFAULT_CONTEXT, Verdict};
use llm_core::model::{Missing, Model, Source, Status};
use llm_core::overview::{Filter, Overview, Sort};
use llm_core::paths::Paths;
use llm_core::scan::Problem;

use self::details::Details;
use self::list::ModelList;
pub use self::state::ModelsState;
use self::state::{ListProblem, ListState};
use self::sync::SyncNotice;
#[cfg(test)]
pub use self::{edit::Step, sync::error_text};
use crate::server::{ServerProblem, ServerQuestion};
use crate::state::AppState;

#[component]
pub fn ModelsScreen() -> Element {
    let texts = use_context::<AppState>().texts();
    let models = use_context::<ModelsState>();
    let overview = models.overview.read();
    let selected = models.selected_id();

    rsx! {
        Header {}
        ListNotices {}
        SyncNotice {}
        ServerProblem {}
        ServerQuestion {}
        match overview.as_ref() {
            None if (models.scan_failed)() => rsx! { ScanFailed {} },
            None => rsx! {
                div { class: "state", role: "status", p { {texts.searching} } }
            },
            Some(overview) if overview.scan.models.is_empty() => {
                if overview.scan.problems.iter().any(is_unreadable) {
                    rsx! { ScanFailed {} }
                } else {
                    rsx! { NoModels {} }
                }
            }
            Some(_) => rsx! {
                Toolbar {}
                div { class: "panes",
                    ModelList {}
                    // The key makes sure that nothing of one model is left when showing another.
                    for id in selected {
                        Details { key: "{id}", id: id.clone() }
                    }
                }
            },
        }
    }
}

#[component]
fn Header() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let models = use_context::<ModelsState>();
    let overview = models.overview.read();
    let refreshing = (models.refreshing)();

    rsx! {
        header { class: "head",
            div {
                h1 { {texts.nav_models} }
                if let Some(overview) = overview.as_ref().filter(|o| !o.scan.models.is_empty()) {
                    p { class: "summary", {summary(overview, language)} }
                }
            }
            button {
                r#type: "button",
                class: "button refresh",
                tabindex: "0",
                aria_busy: if refreshing { "true" },
                onclick: move |_| models.refresh(),
                if refreshing { {texts.refreshing} } else { {texts.refresh} }
            }
        }
    }
}

fn summary(overview: &Overview, language: Language) -> String {
    let texts = language.texts();
    let mut parts = vec![
        (texts.models)(overview.scan.models.len()),
        (texts.used)(&language.size(overview.model_bytes())),
    ];
    if let Ok(bytes) = overview.free_bytes {
        parts.push((texts.free)(&language.size(bytes)));
    }
    parts.join(" · ")
}

/// Messages about the app's own model list. They never replace the models.
#[component]
fn ListNotices() -> Element {
    let texts = use_context::<AppState>().texts();
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let list = models.list.read();
    let mut report = models.import_report;

    rsx! {
        div { role: "status",
            if (models.scan_failed)() && models.overview.read().is_some() {
                div { class: "notice", p { {texts.scan_failed} } }
            }
            if let ListState::Failed { problem, detail } = &*list {
                div { class: "notice",
                    div {
                        p { {list_problem(*problem, texts)} " " {texts.list_problem_effect} }
                        details {
                            summary { tabindex: "0", {texts.technical_details} }
                            // The message of the program that failed is always English.
                            p { class: "technical", lang: "en", {detail.clone()} }
                        }
                    }
                }
            }
            if let Some((count, notices)) = report.read().as_ref() {
                div { class: "notice info",
                    div {
                        p { {(texts.list_imported)(*count)} }
                        if !notices.is_empty() {
                            ul {
                                for notice in notices {
                                    li { {import_notice(notice, texts, &paths)} }
                                }
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| report.set(None),
                        {texts.close}
                    }
                }
            }
        }
    }
}

fn list_problem(problem: ListProblem, texts: &Texts) -> &'static str {
    match problem {
        ListProblem::Damaged => texts.list_damaged,
        ListProblem::Newer => texts.list_newer,
        ListProblem::NotRead => texts.list_not_read,
        ListProblem::NotSaved => texts.list_not_saved,
        ListProblem::NotImported => texts.list_not_imported,
    }
}

fn import_notice(notice: &Notice, texts: &Texts, paths: &Paths) -> String {
    match notice {
        Notice::NoEntry(key) => (texts.notice_no_entry)(key),
        Notice::NotInOrder(key) => (texts.notice_not_in_order)(key),
        Notice::UnknownDefault(key) => (texts.notice_unknown_default)(key),
        Notice::OtherStateFile(path) => (texts.notice_state_file)(&paths.short(path)),
    }
}

#[component]
fn Toolbar() -> Element {
    let texts = use_context::<AppState>().texts();
    let models = use_context::<ModelsState>();
    let mut filter = models.filter;
    let mut sort = models.sort;
    let Filter {
        search,
        source,
        verdict,
    } = filter();

    rsx! {
        div { class: "toolbar",
            input {
                r#type: "search",
                tabindex: "0",
                aria_label: texts.search,
                placeholder: texts.search,
                autocomplete: "off",
                spellcheck: "false",
                value: search,
                oninput: move |event| filter.write().search = event.value(),
            }
            select {
                tabindex: "0",
                aria_label: texts.source,
                onchange: move |event| filter.write().source = chosen(&Source::ALL, &event),
                option { value: "", selected: source.is_none(), {texts.all_sources} }
                for (index, option) in Source::ALL.into_iter().enumerate() {
                    option { value: "{index}", selected: source == Some(option), {option.name()} }
                }
            }
            select {
                tabindex: "0",
                aria_label: texts.verdict,
                onchange: move |event| filter.write().verdict = chosen(&Verdict::ALL, &event),
                option { value: "", selected: verdict.is_none(), {texts.all_verdicts} }
                for (index, option) in Verdict::ALL.into_iter().enumerate() {
                    option { value: "{index}", selected: verdict == Some(option),
                        {verdict_name(option, texts)}
                    }
                }
            }
            select {
                tabindex: "0",
                aria_label: texts.sort,
                onchange: move |event| sort.set(chosen(&Sort::ALL, &event).unwrap_or_default()),
                for (index, option) in Sort::ALL.into_iter().enumerate() {
                    option { value: "{index}", selected: sort() == option,
                        {sort_name(option, texts)}
                    }
                }
            }
        }
    }
}

/// The options have their position as value. Anything else means "all".
fn chosen<T: Copy>(options: &[T], event: &FormEvent) -> Option<T> {
    let index: usize = event.value().parse().ok()?;
    options.get(index).copied()
}

fn sort_name(sort: Sort, texts: &Texts) -> &'static str {
    match sort {
        Sort::Name => texts.by_name,
        Sort::Size => texts.by_size,
        Sort::Verdict => texts.by_verdict,
    }
}

fn verdict_name(verdict: Verdict, texts: &Texts) -> &'static str {
    match verdict {
        Verdict::Fits => texts.fits,
        Verdict::Tight => texts.tight,
        Verdict::TooBig => texts.too_big,
        Verdict::Unknown => texts.verdict_unknown,
    }
}

/// The color only repeats what the word says.
#[component]
fn VerdictLabel(verdict: Verdict) -> Element {
    let texts = use_context::<AppState>().texts();
    let color = match verdict {
        Verdict::Fits => "fits",
        Verdict::Tight => "tight",
        Verdict::TooBig => "too-big",
        Verdict::Unknown => "unknown",
    };
    rsx! {
        span { class: "verdict {color}", {verdict_name(verdict, texts)} }
    }
}

#[component]
fn NoModels() -> Element {
    let texts = use_context::<AppState>().texts();

    rsx! {
        div { class: "state",
            div { role: "status", h2 { {texts.no_models} } }
            p { {texts.searched_folders} }
            Folders {}
            p { {texts.no_models_hint} }
            Leftovers {}
        }
    }
}

#[component]
fn ScanFailed() -> Element {
    let texts = use_context::<AppState>().texts();

    rsx! {
        div { class: "state",
            div { role: "status", h2 { {texts.scan_failed} } }
            Folders {}
            p { {texts.scan_failed_hint} }
            Leftovers {}
        }
    }
}

#[component]
fn Folders() -> Element {
    let paths = use_context::<Paths>();

    rsx! {
        ul { class: "folders",
            for folder in [&paths.lmstudio_models, &paths.ollama_models] {
                li { code { {paths.short(folder)} } }
            }
        }
    }
}

/// Everything the scan found that is not a model. Without this, space on the disk and models in
/// unreadable folders would be missing without a word.
#[component]
fn Leftovers() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let overview = models.overview.read();
    let list = models.list.read();

    let without_file: Vec<&str> = match &*list {
        ListState::Open(list) => list
            .entries
            .iter()
            .filter(|configured| configured.is_file_missing)
            .map(|configured| configured.entry.key.as_str())
            .collect(),
        ListState::Reading | ListState::Failed { .. } => Vec::new(),
    };
    let Some(scan) = overview.as_ref().map(|overview| &overview.scan) else {
        return rsx! {};
    };
    if scan.unassigned.is_empty() && scan.problems.is_empty() && without_file.is_empty() {
        return rsx! {};
    }
    let unassigned_bytes = scan.unassigned.iter().map(|file| file.size_bytes).sum();

    rsx! {
        div { class: "leftovers",
            if !scan.unassigned.is_empty() {
                details {
                    summary { tabindex: "0",
                        {(texts.unassigned)(scan.unassigned.len(), &language.size(unassigned_bytes))}
                    }
                    ul {
                        for file in &scan.unassigned {
                            li { {paths.short(&file.path)} " · " {language.size(file.size_bytes)} }
                        }
                    }
                }
            }
            if !scan.problems.is_empty() {
                details {
                    summary { tabindex: "0", {(texts.scan_problems)(scan.problems.len())} }
                    ul {
                        for problem in &scan.problems {
                            li { {describe_problem(problem, texts, &paths)} }
                        }
                    }
                }
            }
            if !without_file.is_empty() {
                p { {(texts.entries_without_file)(&without_file.join(", "))} }
            }
        }
    }
}

fn is_unreadable(problem: &Problem) -> bool {
    !matches!(problem, Problem::Ignored { .. })
}

fn describe_problem(problem: &Problem, texts: &Texts, paths: &Paths) -> String {
    let (path, reason) = match problem {
        Problem::UnreadableFolder { path, error } | Problem::UnreadableFile { path, error } => {
            (path, error.as_str())
        }
        Problem::Ignored { path } => (path, texts.link_ignored),
    };
    format!("{}: {reason}", paths.short(path))
}

/// Why a model cannot be used. Empty for a model that is ready.
fn reasons(model: &Model, texts: &Texts) -> Vec<String> {
    match &model.status {
        Status::Ready => Vec::new(),
        Status::Downloading => vec![texts.download_unfinished.to_owned()],
        Status::Unreadable { .. } => vec![texts.unreadable.to_owned()],
        Status::Incomplete { missing } => missing
            .iter()
            .map(|missing| match missing {
                Missing::Parts { numbers, of } => (texts.parts_missing)(numbers, *of),
                Missing::Weights => texts.weights_missing.to_owned(),
                Missing::Config => texts.config_missing.to_owned(),
                Missing::Tokenizer => texts.tokenizer_missing.to_owned(),
                Missing::Blobs { count } => (texts.blobs_missing)(*count),
            })
            .collect(),
    }
}

/// `Verdict for 64K context and 21.5 GB memory limit`
fn verdict_basis(overview: &Overview, language: Language) -> String {
    let texts = language.texts();
    let limit = match overview.limit() {
        // The default of macOS is only known roughly.
        Some(limit) if limit.macos_default => {
            format!("{} {}", texts.about, language.size(limit.bytes))
        }
        Some(limit) => language.size(limit.bytes),
        None => texts.limit_unknown.to_owned(),
    };
    (texts.verdict_basis)(&language.context(DEFAULT_CONTEXT), &limit)
}
