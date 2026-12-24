//! The list of models: one stop for the Tab key, the arrow keys move the selection.

use std::collections::HashMap;
use std::rc::Rc;

use dioxus::html::{ScrollBehavior, ScrollLogicalPosition, ScrollToOptions};
use dioxus::prelude::*;
use llm_core::i18n::{Language, Texts};
use llm_core::model::{Model, Status};
use llm_core::overview::{Row, StartList, rows};

use super::state::{ListState, ModelsState};
use super::{Leftovers, VerdictLabel, reasons, verdict_basis, verdict_name};
use crate::server::ServerState;
use crate::state::AppState;

#[component]
pub fn ModelList() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let models = use_context::<ModelsState>();
    let mut filter = models.filter;
    let mut list_element = models.list_element;
    // Only for scrolling, so nothing has to be drawn again when it changes.
    let mut elements = use_hook(|| CopyValue::new(HashMap::<String, Rc<MountedData>>::new()));

    let overview = models.overview.read();
    let Some(overview) = overview.as_ref() else {
        return rsx! {};
    };
    let list = models.list.read();
    let no_list = StartList::default();
    let list = match &*list {
        ListState::Open(list) => list,
        ListState::Reading | ListState::Failed { .. } => &no_list,
    };
    let view = use_context::<ServerState>().view(&models.list.read().entries());
    // Only models of llama-server. The word is the same as in the sidebar.
    let running = |model: &Model| {
        let key = view.key.as_ref()?;
        list.entries_for(model)
            .any(|configured| configured.entry.key == *key)
            .then(|| view.word(texts, 0))
    };
    let rows = rows(overview, list, &filter.read(), (models.sort)());

    let order: Vec<String> = rows
        .ready
        .iter()
        .chain(&rows.unusable)
        .map(|row| row.model.id.clone())
        .collect();
    let selected = models.selected_id();
    let position = |id: &String| order.iter().position(|other| other == id);
    let active = selected.as_ref().and_then(position);
    let unusable_bytes = rows.unusable.iter().map(|row| row.model.size_bytes).sum();

    let row_element = |index: usize, row: &Row| {
        let id = row.model.id.clone();
        let mounted_id = id.clone();
        let model = row.model;
        let reasons = reasons(model, texts);
        let running = running(model);
        let quantization = model.quantization.clone();
        let size = language.size(model.size_bytes);
        rsx! {
            div {
                key: "{model.id}",
                id: "model-{index}",
                class: "row",
                role: "option",
                aria_selected: if active == Some(index) { "true" } else { "false" },
                aria_label: spoken(row, running.as_deref(), language, texts),
                onmounted: move |event| {
                    elements.write().insert(mounted_id.clone(), event.data());
                },
                onclick: move |_| models.select(&id),
                span { class: "name", title: "{model.name}",
                    span { "{model.name}" }
                    if let Some(running) = &running {
                        " "
                        span { class: "tag", "{running}" }
                    }
                }
                span { class: "meta",
                    span { {model.source.name()} " · " {model.format.name()} }
                    if let Some(quantization) = quantization {
                        span { class: "quantization", {quantization} }
                    }
                }
                if model.status == Status::Ready {
                    VerdictLabel { verdict: row.judgement.verdict }
                } else {
                    span { class: "reason", {reasons.join(", ")} }
                }
                span { class: "size", {size} }
            }
        }
    };

    rsx! {
        section { class: "list-pane",
            div { class: "basis",
                p { {verdict_basis(overview, language)} }
                p { role: "status",
                    if filter.read().is_active() {
                        {(texts.shown_of)(rows.len(), overview.scan.models.len())}
                    }
                }
            }
            div { class: "scroll",
                if rows.is_empty() {
                    div { class: "state",
                        p { {texts.no_match} }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| filter.set(Default::default()),
                            {texts.reset_filters}
                        }
                    }
                } else {
                    div {
                        class: "rows",
                        role: "listbox",
                        tabindex: "0",
                        aria_label: texts.nav_models,
                        aria_activedescendant: active.map(|index| format!("model-{index}")),
                        onmounted: move |event| list_element.set(Some(event.data())),
                        onkeydown: move |event| {
                            if !event.modifiers().is_empty() {
                                return;
                            }
                            if event.key() == Key::Escape {
                                models.close_details();
                                return;
                            }
                            let last = models.last_selected();
                            let last = last.and_then(|id| order.iter().position(|other| *other == id));
                            let next = next_row(&event.key(), order.len(), active, last);
                            let Some(id) = next.and_then(|index| order.get(index)) else {
                                return;
                            };
                            // The key would also scroll the list.
                            event.prevent_default();
                            models.select(id);
                            if let Some(element) = elements.read().get(id).cloned() {
                                scroll_to(element);
                            }
                        },
                        for (index, row) in rows.ready.iter().enumerate() {
                            {row_element(index, row)}
                        }
                        if !rows.unusable.is_empty() {
                            div { role: "group", aria_labelledby: "unusable",
                                div { id: "unusable", class: "section-title",
                                    span { {texts.unusable} }
                                    span { class: "size", {language.size(unusable_bytes)} }
                                }
                                for (index, row) in rows.unusable.iter().enumerate() {
                                    {row_element(rows.ready.len() + index, row)}
                                }
                            }
                        }
                    }
                }
                Leftovers {}
            }
        }
    }
}

/// The columns have no words between them, so VoiceOver gets its own text.
fn spoken(row: &Row, running: Option<&str>, language: Language, texts: &Texts) -> String {
    let model = row.model;
    let mut parts = vec![model.name.clone()];
    parts.extend(running.map(str::to_owned));
    parts.push(model.source.name().to_owned());
    parts.push(model.format.name().to_owned());
    parts.extend(model.quantization.clone());
    if model.status == Status::Ready {
        parts.push(verdict_name(row.judgement.verdict, texts).to_owned());
    } else {
        parts.extend(reasons(model, texts));
    }
    parts.push(language.size(model.size_bytes));
    parts.join(", ")
}

/// The row that a key selects. `last` was selected before the details were closed: the first
/// arrow key opens it again.
fn next_row(key: &Key, count: usize, active: Option<usize>, last: Option<usize>) -> Option<usize> {
    let end = count.checked_sub(1)?;
    match (key, active) {
        (Key::Home, _) => Some(0),
        (Key::End, _) => Some(end),
        (Key::ArrowDown, Some(active)) => Some((active + 1).min(end)),
        (Key::ArrowUp, Some(active)) => Some(active.saturating_sub(1)),
        (Key::ArrowDown, None) => Some(last.unwrap_or(0)),
        (Key::ArrowUp, None) => Some(last.unwrap_or(end)),
        _ => None,
    }
}

fn scroll_to(element: Rc<MountedData>) {
    spawn(async move {
        let options = ScrollToOptions {
            behavior: ScrollBehavior::Instant,
            vertical: ScrollLogicalPosition::Nearest,
            horizontal: ScrollLogicalPosition::Nearest,
        };
        if let Err(error) = element.scroll_to_with_options(options).await {
            warn!("cannot scroll to the selected model: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrow_keys_stay_inside_the_list() {
        let next = |key, active, last| next_row(&key, 5, active, last);
        assert_eq!(next(Key::ArrowDown, None, None), Some(0));
        assert_eq!(next(Key::ArrowUp, None, None), Some(4));
        assert_eq!(next(Key::ArrowDown, None, Some(3)), Some(3));
        assert_eq!(next(Key::ArrowDown, Some(3), Some(3)), Some(4));
        assert_eq!(next(Key::ArrowDown, Some(4), None), Some(4));
        assert_eq!(next(Key::ArrowUp, Some(0), None), Some(0));
        assert_eq!(next(Key::Home, Some(3), None), Some(0));
        assert_eq!(next(Key::End, None, None), Some(4));
        assert_eq!(next(Key::Tab, Some(3), None), None);
        assert_eq!(next_row(&Key::ArrowDown, 0, None, None), None);
    }
}
