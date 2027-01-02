//! How other programs reach the model that runs: address and name, ready to be copied.

use dioxus::prelude::*;
use llm_core::memory::DEFAULT_CONTEXT;
use llm_core::splash;
use tokio::task::spawn_blocking;

use super::actions;
use super::details::succeeded;
use super::state::ModelsState;
use crate::server::{Activity, Host, ServerState, View};
use crate::state::AppState;

#[component]
pub fn Connection(id: String) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let models = use_context::<ModelsState>();
    let server = use_context::<ServerState>();
    let overview = models.overview.read();
    let Some(model) = overview.as_ref().and_then(|overview| overview.model(&id)) else {
        return rsx! {};
    };

    let views = server.views(&models.list.read().entries());
    // Splash answers too while its memory is free. It only needs longer.
    let is_running = |view: &&View| matches!(view.activity, Activity::Running | Activity::Released);
    let mut running = views.of(model).into_iter().filter(is_running);
    let running = running.find_map(|view| {
        let (port, context) = match &view.host {
            Host::LlamaServer => (server.llama_port(), view.entry.as_ref().map(|e| e.context)),
            // What LM Studio says, not what the app wanted
            Host::LmStudio(Some(instance)) => (server.lm_studio_port(), instance.context),
            Host::Splash(None) => (server.splash_port(), view.context),
            Host::Splash(Some(other)) => (other.port, None),
            Host::LmStudio(None) | Host::Ollama(_) => return None,
        };
        let is_splash = matches!(view.host, Host::Splash(_));
        Some((port, view.model_name.clone(), context, is_splash))
    });
    let Some((port, name, context, is_splash)) = running else {
        return rsx! {};
    };
    let is_too_small = context.is_some_and(|context| context < DEFAULT_CONTEXT);
    let context = context.map(|context| language.number(context));

    rsx! {
        section { class: "part connection",
            h3 { {texts.for_programs} }
            dl { class: "facts",
                Copyable {
                    title: texts.address,
                    text: "http://127.0.0.1:{port}/v1",
                    copy: texts.copy_address,
                    copied: texts.address_copied,
                }
                if let Some(name) = name {
                    Copyable {
                        title: texts.model_name,
                        text: name,
                        copy: texts.copy_model_name,
                        copied: texts.model_name_copied,
                    }
                }
                div {
                    dt { {texts.context} }
                    dd { {context.unwrap_or_else(|| texts.unknown.to_owned())} }
                }
                if is_splash {
                    Copyable {
                        title: texts.for_hermes,
                        text: splash_hermes(port),
                        copy: texts.copy_command,
                        copied: texts.command_copied,
                    }
                }
            }
            if is_splash && is_too_small {
                p { class: "warning", {texts.too_small_for_hermes} }
            }
            p { class: "hint",
                if is_splash { {texts.splash_hermes_hint} } else { {texts.others_keep_settings} }
            }
        }
    }
}

/// Splash starts hermes itself, with a profile that only it uses. The app only shows the command.
fn splash_hermes(port: u16) -> String {
    if port == splash::PORT {
        "splash hermes".to_owned()
    } else {
        format!("splash hermes --port {port}")
    }
}

/// A line that shows a text and copies exactly this text.
#[component]
fn Copyable(
    title: &'static str,
    text: String,
    copy: &'static str,
    copied: &'static str,
) -> Element {
    rsx! {
        div {
            dt { {title} }
            dd {
                CopyText { text, copy, copied }
            }
        }
    }
}

/// The text itself with its button
#[component]
pub fn CopyText(text: String, copy: &'static str, copied: &'static str) -> Element {
    let texts = use_context::<AppState>().texts();
    let mut worked = use_signal(|| None::<bool>);
    let to_copy = text.clone();

    rsx! {
        // Not a `div`, which is a whole line inside a list of facts.
        p { class: "copyable",
            code { {text} }
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                aria_label: copy,
                onclick: move |_| {
                    let text = to_copy.clone();
                    async move {
                        // Also makes a second click visible.
                        worked.set(None);
                        let result = spawn_blocking(move || actions::copy_text(&text)).await;
                        worked.set(Some(succeeded("copy text", result)));
                    }
                },
                {texts.copy}
            }
            span { role: "status",
                match worked() {
                    Some(true) => copied,
                    Some(false) => texts.text_not_copied,
                    None => "",
                }
            }
        }
    }
}
