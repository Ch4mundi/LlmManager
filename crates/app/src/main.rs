//! Window of LlmManager. All logic that does not need a window lives in `llm-core`.

mod models;
mod server;
mod shell;
mod state;
mod status;
#[cfg(test)]
mod testing;

use std::path::PathBuf;
use std::time::Duration;

use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
use dioxus::prelude::*;
use llm_core::control::Control;
use llm_core::llama_server::{self, LlamaServer};
use llm_core::lm_studio::{self, LmStudio};
use llm_core::paths::Paths;
use llm_core::system::Memory;

use crate::models::ModelsState;
use crate::server::{ServerAccess, ServerState};
use crate::shell::Shell;
use crate::state::AppState;
use crate::status::MemoryState;

const APP_NAME: &str = "LlmManager";
/// Part of the program instead of an asset file, so `cargo run` and a bundled app look the same.
const CSS: &str = include_str!("../assets/main.css");
/// The port in `llama-serve`
const LLAMA_PORT: u16 = 8080;
/// The port that LM Studio uses if nobody has changed it
const LM_STUDIO_PORT: u16 = 1234;
/// The same for Ollama
const OLLAMA_PORT: u16 = 11434;
const LAUNCHCTL: &str = "/bin/launchctl";

fn main() {
    let paths = match Paths::real() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("{APP_NAME}: {error}");
            std::process::exit(1);
        }
    };
    // The only place that names the real programs. Tests start `App` with other ones.
    let llama = LlamaServer::new(
        paths.clone(),
        PathBuf::from(LAUNCHCTL),
        LLAMA_PORT,
        llama_server::Timing::default(),
    );
    let lm_studio = LmStudio::new(paths.lms(), LM_STUDIO_PORT, lm_studio::Timing::default());
    let access = ServerAccess {
        control: Control::new(
            paths.clone(),
            llama,
            lm_studio,
            OLLAMA_PORT,
            Memory::of_this_mac(),
        ),
        interval: Duration::from_secs(2),
        others_interval: Duration::from_secs(10),
        hidden_interval: Duration::from_secs(10),
    };

    let window = WindowBuilder::new()
        .with_title(APP_NAME)
        .with_inner_size(LogicalSize::new(1100.0, 720.0))
        .with_min_inner_size(LogicalSize::new(860.0, 560.0));
    // No `with_menu`: the default menu provides the macOS shortcuts for copy, paste and quit.
    let config = Config::new()
        .with_window(window)
        .with_custom_head(format!("<style>{CSS}</style>"));

    LaunchBuilder::desktop()
        .with_cfg(config)
        .with_context(paths)
        .with_context(access)
        .launch(App);
}

#[component]
fn App() -> Element {
    let paths = use_context::<Paths>();
    use_context_provider(|| AppState::load(paths.clone()));
    let models = use_context_provider(ModelsState::new);
    models.use_scanner(paths);
    let ServerAccess {
        control,
        interval,
        others_interval,
        hidden_interval,
    } = use_context();
    let source = control.memory().clone();
    let server = use_context_provider(|| ServerState::new(control, models));
    let memory = use_context_provider(|| MemoryState::new(source, server));
    let visible = server.use_watcher(interval, others_interval);
    memory.use_watcher(visible, interval, hidden_interval);
    rsx! { Shell {} }
}
