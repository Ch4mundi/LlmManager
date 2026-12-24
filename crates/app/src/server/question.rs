//! The one question before a start or stop: the model is too big, other apps use too much memory, or
//! something is loaded that the app has not loaded itself. All of it in one box, so nobody has to
//! answer twice.

use dioxus::prelude::*;
use llm_core::control::Occupant;
use llm_core::i18n::Language;
use llm_core::lm_studio::Instance;

use super::{Place, ServerState, Wish, focus, focus_on};
use crate::state::AppState;
use crate::status::Front;

/// What needs a yes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Consent {
    /// All of this is in the way of the model. Nothing at all if it is only too big.
    Start(Wish, Vec<Occupant>),
    /// The user has clicked "Stop" for a model that the app has not loaded.
    Unload(Instance),
}

/// Above the list of models, because it can appear a minute after the click, when the details of
/// another model may be open.
#[component]
pub fn ServerQuestion() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let server = use_context::<ServerState>();
    let mut consent = server.consent;
    let mut place: Place = use_signal(|| None);

    let port = server.llama_port();
    let is_first = Front::now() == Some(Front::Question);
    let asked = consent.read();
    let asked = asked
        .as_ref()
        .filter(|_| is_first)
        .map(|asked| describe(asked, language, port));

    rsx! {
        // Gets the keyboard focus when the question disappears.
        div { tabindex: "-1", onmounted: move |event| place.set(Some(event.data())),
            if let Some(Asked { lines, question, yes }) = asked {
                div {
                    class: "notice question",
                    role: "group",
                    aria_labelledby: "consent",
                    tabindex: "-1",
                    onkeydown: move |event| {
                        if event.key() == Key::Escape {
                            focus(place);
                            consent.set(None);
                        }
                    },
                    // VoiceOver reads the question when it gets the focus.
                    onmounted: move |event| focus_on(event.data()),
                    div { id: "consent",
                        match &lines[..] {
                            [] => rsx! { p { {question} } },
                            [line] => rsx! { p { {line.clone()} " " {question} } },
                            lines => rsx! {
                                ul {
                                    for line in lines {
                                        li { {line.clone()} }
                                    }
                                }
                                p { {question} }
                            },
                        }
                    }
                    div { class: "buttons",
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                focus(place);
                                consent.set(None);
                            },
                            {texts.cancel}
                        }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                focus(place);
                                server.agree();
                            },
                            {yes}
                        }
                    }
                }
            }
        }
    }
}

/// The question in words
struct Asked {
    /// What is in the way, one sentence for each
    lines: Vec<String>,
    question: String,
    /// The button that agrees
    yes: &'static str,
}

fn describe(asked: &Consent, language: Language, port: u16) -> Asked {
    let texts = language.texts();
    match asked {
        Consent::Unload(instance) => Asked {
            lines: Vec::new(),
            question: (texts.unload_foreign_question)(&with_size(instance, language)),
            yes: texts.unload,
        },
        Consent::Start(wish, occupants) => {
            let key = &wish.entry.key;
            let unloads = |occupant: &&Occupant| matches!(occupant, Occupant::LmStudio(_));
            let count = occupants.iter().filter(unloads).count();
            let mut lines: Vec<&Occupant> = occupants.iter().collect();
            lines.sort_by_key(|occupant| match occupant {
                // The same subject as the model that is too big, which comes before all of them
                Occupant::OtherApps(_) => 0,
                Occupant::Ollama(_) | Occupant::OtherProgram | Occupant::Unclear(_) => 1,
                // Next to the question, which says "it"
                Occupant::LmStudio(_) => 2,
            });
            let too_big = wish.too_big.map(|limit| {
                let need = language.estimate(wish.need);
                (texts.too_big_question)(&need, &language.size(limit.bytes))
            });
            let lines = lines.into_iter().map(|o| sentence(o, language, port));
            Asked {
                lines: too_big.into_iter().chain(lines).collect(),
                question: if count > 0 {
                    (texts.unload_question)(count, key)
                } else {
                    (texts.start_anyway_question)(key)
                },
                yes: if count > 0 {
                    texts.unload_and_start
                } else {
                    texts.start_anyway
                },
            }
        }
    }
}

fn with_size(instance: &Instance, language: Language) -> String {
    let name = instance.name().unwrap_or(language.texts().unknown);
    sized(name, instance.size_bytes, language)
}

/// `Gemma 4 (15,6 GB)`
fn sized(name: &str, bytes: Option<u64>, language: Language) -> String {
    match bytes {
        Some(bytes) => format!("{name} ({})", language.size(bytes)),
        None => name.to_owned(),
    }
}

fn sentence(occupant: &Occupant, language: Language, port: u16) -> String {
    let texts = language.texts();
    match occupant {
        Occupant::LmStudio(instance) => {
            (texts.is_loaded_in)(&with_size(instance, language), "LM Studio")
        }
        Occupant::Ollama(model) => {
            let name = sized(&model.name, model.size_bytes, language);
            let loaded = (texts.is_loaded_in)(&name, "Ollama");
            format!("{loaded} {}", (texts.ollama_hint)(&model.name))
        }
        Occupant::OtherProgram => (texts.port_is_taken)(port),
        Occupant::Unclear(program) => (texts.maybe_loaded)(program.name()),
        Occupant::OtherApps(short) => {
            (texts.short_of_memory)(&language.size(short.missing), &language.size(short.apps))
        }
    }
}
