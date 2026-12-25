//! The Find screen: search on Hugging Face, and which version of a model fits on this Mac.
//!
//! Everything from there is shown as plain text. Nothing else is loaded, no pictures either.

mod results;
mod state;
#[cfg(test)]
pub mod tests;
mod versions;

use std::time::Duration;

use dioxus::prelude::*;
use llm_core::hugging_face::{HuggingFaceError, Order};
use llm_core::i18n::{Language, Texts};
use llm_core::model::Format;

use self::results::ResultList;
pub use self::state::FindState;
use self::state::Unusable;
use self::versions::Versions;
use crate::downloads::DownloadList;
use crate::parts::chosen;
use crate::state::AppState;

const ORDERS: [Order; 2] = [Order::Downloads, Order::Newest];

#[component]
pub fn FindScreen() -> Element {
    let texts = use_context::<AppState>().texts();
    let find = use_context::<FindState>();
    // Not the whole state: the list and the versions look after their own changes.
    let search = use_memo(move || find.results.read().as_ref().map(|results| results.number));
    let opened = use_memo(move || find.opened.read().as_ref().map(|opened| opened.number));

    rsx! {
        header { class: "head",
            h1 { {texts.nav_find} }
        }
        SearchForm {}
        DownloadList {}
        if search().is_none() {
            div { class: "state",
                h2 { {texts.find_title} }
                p { {texts.find_intro} }
                p { {texts.formats} }
                p { class: "hint", {texts.find_privacy} }
            }
        }
        for number in search() {
            div { key: "{number}", class: "panes",
                // Each search starts at the top, and nothing of one model is left when showing
                // another.
                ResultList { number }
                for number in opened() {
                    Versions { key: "{number}" }
                }
            }
        }
    }
}

/// Nothing is sent while the user types.
#[component]
fn SearchForm() -> Element {
    let texts = use_context::<AppState>().texts();
    let find = use_context::<FindState>();
    let mut text = find.text;
    let mut unusable = find.unusable;

    rsx! {
        form {
            class: "toolbar",
            role: "search",
            onsubmit: move |event| {
                // Else the window would load a new page.
                event.prevent_default();
                find.submit();
            },
            input {
                id: "find-field",
                r#type: "search",
                tabindex: "0",
                aria_label: texts.find_field,
                aria_describedby: "find-problem",
                placeholder: texts.find_field,
                autocomplete: "off",
                spellcheck: "false",
                value: text(),
                oninput: move |event| {
                    text.set(event.value());
                    if unusable.peek().is_some() {
                        unusable.set(None);
                    }
                },
            }
            select {
                id: "find-format",
                tabindex: "0",
                aria_label: texts.format,
                title: texts.formats,
                onchange: move |event| {
                    find.choose_format(chosen(&Format::ALL, &event).unwrap_or(Format::Gguf));
                },
                for (index, option) in Format::ALL.into_iter().enumerate() {
                    option { value: "{index}", selected: (find.format)() == option,
                        {option.name()}
                    }
                }
            }
            select {
                id: "find-order",
                tabindex: "0",
                aria_label: texts.sort,
                onchange: move |event| {
                    find.choose_order(chosen(&ORDERS, &event).unwrap_or_default());
                },
                for (index, option) in ORDERS.into_iter().enumerate() {
                    option { value: "{index}", selected: (find.order)() == option,
                        {order_name(option, texts)}
                    }
                }
            }
            button { r#type: "submit", class: "button primary", tabindex: "0", {texts.find_go} }
        }
        // Always present, so screen readers announce a message that appears later.
        p { id: "find-problem", class: "wrong field-problem", role: "status",
            match unusable() {
                Some(Unusable::Empty) => texts.nothing_typed,
                Some(Unusable::OtherAddress) => texts.other_address,
                None => "",
            }
        }
    }
}

fn order_name(order: Order, texts: &Texts) -> &'static str {
    match order {
        Order::Downloads => texts.most_downloads,
        Order::Newest => texts.newest,
    }
}

/// The program that runs a format. The same in every language
fn program(format: Format) -> &'static str {
    match format {
        Format::Gguf => "llama.cpp",
        Format::Mlx => "LM Studio",
    }
}

pub fn error_text(error: &HuggingFaceError, language: Language) -> String {
    let texts = language.texts();
    let text = match error {
        HuggingFaceError::Offline => texts.hf_offline,
        HuggingFaceError::NotFound => texts.hf_not_found,
        HuggingFaceError::Gated => texts.hf_gated,
        HuggingFaceError::TooManyRequests { wait } => {
            // Rounded up: who comes too early has to wait again.
            let minutes = |wait: Duration| wait.as_secs().div_ceil(60).max(1);
            let wait = wait.map(|wait| Duration::from_secs(minutes(wait) * 60));
            let wait = wait.map(|wait| language.duration(wait));
            return (texts.hf_busy)(wait.as_deref());
        }
        HuggingFaceError::Server(_) => texts.hf_server,
        HuggingFaceError::OtherFormat => texts.hf_other_format,
        HuggingFaceError::Unreadable(_) => texts.hf_unreadable,
        // Whoever cancels does not look at the answer.
        HuggingFaceError::Unexpected(_) | HuggingFaceError::Cancelled => texts.hf_unexpected,
    };
    text.to_owned()
}

/// What went wrong, for everybody who wants to know more. The other errors say it all.
pub fn technical(error: &HuggingFaceError) -> Option<String> {
    let has_more = matches!(
        error,
        HuggingFaceError::Server(_)
            | HuggingFaceError::Unreadable(_)
            | HuggingFaceError::Unexpected(_)
    );
    has_more.then(|| error.to_string())
}

#[component]
fn Problem(error: HuggingFaceError, onretry: EventHandler) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());

    rsx! {
        p { {error_text(&error, language)} }
        if let Some(technical) = technical(&error) {
            details {
                summary { tabindex: "0", {texts.technical_details} }
                p { class: "technical", lang: "en", {technical} }
            }
        }
        button {
            r#type: "button",
            class: "button",
            tabindex: "0",
            onclick: move |_| onretry.call(()),
            {texts.try_again}
        }
    }
}
