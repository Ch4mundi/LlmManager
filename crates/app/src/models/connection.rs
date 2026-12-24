//! How other programs reach the model that runs: address and name, ready to be copied.

use dioxus::prelude::*;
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
    let is_running = |view: &&View| view.activity == Activity::Running;
    let mut running = views.of(model).into_iter().filter(is_running);
    let running = running.find_map(|view| {
        let (port, context) = match &view.host {
            Host::LlamaServer => (server.llama_port(), view.entry.as_ref().map(|e| e.context)),
            // What LM Studio says, not what the app wanted
            Host::LmStudio(Some(instance)) => (server.lm_studio_port(), instance.context),
            Host::LmStudio(None) | Host::Ollama(_) => return None,
        };
        Some((port, view.model_name.clone(), context))
    });
    let Some((port, name, context)) = running else {
        return rsx! {};
    };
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
            }
            p { class: "hint", {texts.others_use_orion} }
        }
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
    let texts = use_context::<AppState>().texts();
    let mut worked = use_signal(|| None::<bool>);
    let to_copy = text.clone();

    rsx! {
        div {
            dt { {title} }
            dd { class: "copyable",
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
}
