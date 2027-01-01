//! The one question before a start or stop: the model is too big, other apps use too much memory, or
//! something is loaded that the app has not loaded itself. All of it in one box, so nobody has to
//! answer twice.

use dioxus::prelude::*;
use llm_core::control::{Occupant, Target};
use llm_core::i18n::Language;
use llm_core::lm_studio::Instance;
use llm_core::splash::Holder;

use super::{Place, ServerState, Wish, focus, focus_on};
use crate::state::AppState;
use crate::status::Front;
use crate::tests_state::{Next, TestWish, TestsState};

/// What needs a yes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Consent {
    /// All of this is in the way of the model. Nothing at all if it is only too big.
    Start(Wish, Vec<Occupant>),
    /// The user has clicked "Stop" for a model that the app has not loaded.
    Unload(Instance),
    /// The same for a Splash that somebody has started in the terminal
    EndSplash(Holder),
    /// The same as for a start, for a model that is going to be tested
    Test(Box<TestWish>, Vec<Occupant>),
    /// The test of `tested` would have to end first, or several of them for `None`. `name`: what
    /// starts or stops then
    EndTest {
        tested: Option<String>,
        name: Option<String>,
        next: Next,
    },
}

/// Above the list of models, because it can appear a minute after the click, when the details of
/// another model may be open.
#[component]
pub fn ServerQuestion() -> Element {
    let state = use_context::<AppState>();
    let language = state.language();
    let server = use_context::<ServerState>();
    let tests = use_context::<TestsState>();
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
            if let Some(Asked { lines, question, no, yes }) = asked {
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
                            {no}
                        }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                focus(place);
                                tests.agree();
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
    /// The button that changes nothing
    no: &'static str,
    /// The button that agrees
    yes: &'static str,
}

fn describe(asked: &Consent, language: Language, port: u16) -> Asked {
    let texts = language.texts();
    match asked {
        Consent::Unload(instance) => Asked {
            lines: Vec::new(),
            question: (texts.unload_foreign_question)(&with_size(instance, language)),
            no: texts.cancel,
            yes: texts.unload,
        },
        Consent::EndSplash(holder) => Asked {
            lines: Vec::new(),
            question: (texts.end_foreign_splash_question)(holder.model.as_deref(), holder.port),
            no: texts.cancel,
            yes: texts.end_splash,
        },
        Consent::Start(wish, occupants) => {
            let key = &wish.entry.key;
            let count = to_unload(occupants);
            Asked {
                lines: in_the_way(wish, occupants, language, port),
                question: if count > 0 {
                    (texts.unload_question)(count, key)
                } else {
                    (texts.start_anyway_question)(key)
                },
                no: texts.cancel,
                yes: if count > 0 {
                    texts.unload_and_start
                } else {
                    texts.start_anyway
                },
            }
        }
        Consent::Test(wish, occupants) => {
            let key = &wish.wish.entry.key;
            let count = to_unload(occupants);
            let mut lines = in_the_way(&wish.wish, occupants, language, port);
            let replaced = wish.replaces.iter();
            lines.extend(replaced.map(|other| (texts.stopped_for_test)(other)));
            if count > 0 {
                lines.push(texts.not_loaded_again.to_owned());
            }
            Asked {
                lines,
                question: if count > 0 {
                    (texts.unload_and_test_question)(count, key)
                } else {
                    (texts.test_anyway_question)(key)
                },
                no: texts.cancel,
                yes: if count > 0 {
                    texts.unload_and_test
                } else {
                    texts.test_anyway
                },
            }
        }
        Consent::EndTest { tested, name, next } => {
            let name = name.as_deref().unwrap_or(texts.the_model);
            let is_one = tested.is_some();
            let stop = if is_one {
                texts.end_test_and_stop
            } else {
                texts.end_queue_and_stop
            };
            let (question, yes) = match next {
                Next::Start(_) if is_one => (
                    (texts.end_test_and_start_question)(name),
                    texts.end_test_and_start,
                ),
                Next::Start(_) => (
                    (texts.end_queue_and_start_question)(name),
                    texts.end_queue_and_start,
                ),
                // One question is enough for both.
                Next::Stop(Target::LmStudio { instance, .. }) if !instance.is_own() => {
                    let foreign = with_size(instance, language);
                    ((texts.unload_foreign_question)(&foreign), stop)
                }
                Next::Stop(Target::OtherSplash { holder, .. }) => {
                    let model = holder.model.as_deref();
                    (
                        (texts.end_foreign_splash_question)(model, holder.port),
                        stop,
                    )
                }
                Next::Stop(_) if is_one => ((texts.end_test_and_stop_question)(name), stop),
                Next::Stop(_) => ((texts.end_queue_and_stop_question)(name), stop),
            };
            Asked {
                lines: vec![match tested {
                    Some(tested) => (texts.is_being_tested)(tested),
                    None => texts.queue_is_running.to_owned(),
                }],
                question,
                // "Cancel" next to "Cancel test" would be a riddle.
                no: texts.keep_testing,
                yes,
            }
        }
    }
}

/// Number of models that go with a yes
fn to_unload(occupants: &[Occupant]) -> usize {
    let unloads =
        |occupant: &&Occupant| matches!(occupant, Occupant::LmStudio(_) | Occupant::Splash(_));
    occupants.iter().filter(unloads).count()
}

/// One sentence for everything that speaks against the start
fn in_the_way(wish: &Wish, occupants: &[Occupant], language: Language, port: u16) -> Vec<String> {
    let mut sorted: Vec<&Occupant> = occupants.iter().collect();
    sorted.sort_by_key(|occupant| match occupant {
        // The same subject as the model that is too big, which comes before all of them
        Occupant::OtherApps(_) => 0,
        Occupant::Ollama(_) | Occupant::OtherProgram | Occupant::Unclear(_) => 1,
        // Next to the question, which says "it"
        Occupant::LmStudio(_) | Occupant::Splash(_) => 2,
    });
    let too_big = wish.too_big.map(|limit| {
        let need = language.estimate(wish.need);
        (language.texts().too_big_question)(&need, &language.size(limit.bytes))
    });
    let sentences = sorted.into_iter().map(|o| sentence(o, language, port));
    too_big.into_iter().chain(sentences).collect()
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

pub fn sentence(occupant: &Occupant, language: Language, port: u16) -> String {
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
        Occupant::Splash(holder) => (texts.in_foreign_splash)(holder.model.as_deref(), holder.port),
        Occupant::OtherProgram => (texts.port_is_taken)(port),
        Occupant::Unclear(program) => (texts.maybe_loaded)(program.name()),
        Occupant::OtherApps(short) => {
            (texts.short_of_memory)(&language.size(short.missing), &language.size(short.apps))
        }
    }
}
