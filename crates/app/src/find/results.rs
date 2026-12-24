//! What the last search has found: one stop for the Tab key like the list of models. The arrow keys
//! only move the mark, because opening a model asks Hugging Face. That needs a click or Return.

use std::collections::HashMap;
use std::rc::Rc;

use dioxus::prelude::*;
use llm_core::hugging_face::Hit;
use llm_core::i18n::Language;
use llm_core::model::Format;

use super::Problem;
use super::state::{FindState, Results, Work};
use crate::parts::{next_row, scroll_to};
use crate::server::{Place, focus};
use crate::state::AppState;

/// Only the page knows how far it is scrolled. It keeps that itself for the time when another screen is
/// shown: telling the app about every step would make scrolling slow.
fn keep_position(number: u64) -> String {
    format!(
        r#"
        const list = document.getElementById("hits-scroll");
        if (window.findPosition?.search === {number}) list.scrollTop = window.findPosition.top;
        list.addEventListener("scroll", () => {{
            window.findPosition = {{ search: {number}, top: list.scrollTop }};
        }}, {{ passive: true }});
        "#
    )
}

#[component]
pub fn ResultList(number: u64) -> Element {
    let texts = use_context::<AppState>().texts();
    let find = use_context::<FindState>();
    let mut place: Place = use_signal(|| None);
    let results = find.results.read();
    let Some(Results {
        search,
        hits,
        next,
        work,
        ..
    }) = results.as_ref()
    else {
        return rsx! {};
    };
    let other = match search.format {
        Format::Gguf => Format::Mlx,
        Format::Mlx => Format::Gguf,
    };
    let retry = move |()| {
        focus(place);
        find.load_more();
    };

    rsx! {
        section { class: "list-pane",
            // Always present, so screen readers announce the number of hits.
            div { class: if hits.is_empty() { "only-spoken" } else { "basis" },
                p { {texts.downloads_basis} }
                p { role: "status",
                    if !hits.is_empty() {
                        {(texts.hits)(hits.len(), next.is_some())}
                    }
                }
            }
            div {
                id: "hits-scroll",
                class: "scroll",
                // Gets the keyboard focus when a button disappears.
                tabindex: "-1",
                onmounted: move |event| {
                    place.set(Some(event.data()));
                    document::eval(&keep_position(number));
                },
                // Always present, so screen readers announce what appears later.
                div { role: "status",
                    if hits.is_empty() {
                        div { class: "state",
                            match work {
                                Work::Running(_) => rsx! { p { {texts.find_searching} } },
                                Work::Failed(error) => rsx! {
                                    Problem { error: error.clone(), onretry: retry }
                                },
                                Work::Done => rsx! {
                                    h2 { {texts.no_hits} }
                                    p { {(texts.no_hits_hint)(other.name())} }
                                },
                            }
                        }
                    }
                }
                if !hits.is_empty() {
                    Hits {}
                }
                div { class: "more-hits", role: "status",
                    match work {
                        Work::Failed(error) if !hits.is_empty() => rsx! {
                            Problem { error: error.clone(), onretry: retry }
                        },
                        Work::Running(_) if !hits.is_empty() => rsx! {
                            p { class: "hint", {texts.loading_more} }
                        },
                        Work::Done if next.is_some() => rsx! {
                            button {
                                r#type: "button",
                                class: "button",
                                tabindex: "0",
                                onclick: move |_| {
                                    focus(place);
                                    find.load_more();
                                },
                                {texts.show_more}
                            }
                        },
                        _ => rsx! {},
                    }
                }
            }
        }
    }
}

#[component]
fn Hits() -> Element {
    let language = use_context::<AppState>().language();
    let find = use_context::<FindState>();
    let mut active = find.active;
    let mut list_element = find.list_element;
    // Only for scrolling, so nothing has to be drawn again when it changes.
    let mut elements = use_hook(|| CopyValue::new(HashMap::<usize, Rc<MountedData>>::new()));
    let results = find.results.read();
    let hits = results.as_ref().map(|results| &results.hits[..]);
    let hits = hits.unwrap_or_default();
    let count = hits.len();
    let opened = find
        .opened
        .read()
        .as_ref()
        .map(|opened| opened.hit.repo.clone());
    let open = move |index: usize| {
        let results = find.results.peek();
        let hit = results.as_ref().and_then(|results| results.hits.get(index));
        let repo = hit.map(|hit| hit.repo.clone());
        drop(results);
        if let Some(repo) = repo {
            find.open(&repo);
        }
    };

    rsx! {
        div {
            id: "hits",
            class: "rows",
            role: "listbox",
            tabindex: "0",
            aria_label: language.texts().find_title,
            aria_activedescendant: active().map(|index| format!("hit-{index}")),
            onmounted: move |event| list_element.set(Some(event.data())),
            onkeydown: move |event| {
                if !event.modifiers().is_empty() {
                    return;
                }
                let key = event.key();
                let is_space = matches!(&key, Key::Character(text) if text == " ");
                if key == Key::Escape {
                    find.close();
                } else if key == Key::Enter || is_space {
                    event.prevent_default();
                    if let Some(index) = active() {
                        open(index);
                    }
                } else if let Some(next) = next_row(&key, count, active(), None) {
                    // The key would also scroll the list.
                    event.prevent_default();
                    active.set(Some(next));
                    if let Some(element) = elements.read().get(&next).cloned() {
                        scroll_to(element);
                    }
                }
            },
            for (index, hit) in hits.iter().enumerate() {
                div {
                    key: "{hit.repo}",
                    id: "hit-{index}",
                    class: "row hit",
                    class: if active() == Some(index) { "active" },
                    role: "option",
                    aria_selected: if opened.as_ref() == Some(&hit.repo) { "true" } else { "false" },
                    aria_label: spoken(hit, language),
                    onmounted: move |event| {
                        elements.write().insert(index, event.data());
                    },
                    onclick: move |_| {
                        active.set(Some(index));
                        open(index);
                    },
                    HitCells { hit: hit.clone() }
                }
            }
        }
    }
}

#[component]
fn HitCells(hit: Hit) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let parameters = hit.parameters.map(|number| language.parameters(number));

    rsx! {
        span { class: "name", title: "{hit.repo}",
            span { {hit.repo.name()} }
            if hit.gated {
                " "
                span { class: "tag", {texts.needs_account} }
            }
        }
        span { class: "meta",
            // The spaces are the places where a line can end.
            span { class: "owner", {hit.repo.owner()} }
            " "
            span { class: "parameters", title: texts.parameters_hint,
                if let Some(parameters) = parameters {
                    {(texts.parameters)(&parameters)}
                }
            }
            " "
            span { class: "downloads",
                if let Some(downloads) = hit.downloads {
                    {(texts.downloads)(downloads)}
                }
            }
            " "
            span { class: "updated",
                if let Some(updated) = hit.updated {
                    {(texts.updated)(&language.date(updated))}
                }
            }
            " "
            span { class: "license",
                if let Some(license) = &hit.license {
                    {(texts.license)(license)}
                }
            }
        }
    }
}

/// The columns have no words between them, so VoiceOver gets its own text.
fn spoken(hit: &Hit, language: Language) -> String {
    let texts = language.texts();
    let mut parts = vec![hit.repo.name().to_owned()];
    if hit.gated {
        parts.push(texts.needs_account.to_owned());
    }
    parts.push(hit.repo.owner().to_owned());
    let parameters = hit.parameters.map(|number| language.parameters(number));
    parts.extend(parameters.map(|number| (texts.parameters)(&number)));
    parts.extend(hit.downloads.map(texts.downloads_30_days));
    parts.extend(
        hit.updated
            .map(|date| (texts.updated)(&language.date(date))),
    );
    parts.extend(hit.license.as_deref().map(texts.license));
    parts.join(", ")
}
