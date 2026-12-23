//! Window of LlmManager. All logic that does not need a window lives in `llm-core`.

mod models;
mod shell;
mod state;
#[cfg(test)]
mod testing;

use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
use dioxus::prelude::*;
use llm_core::paths::Paths;

use crate::models::ModelsState;
use crate::shell::Shell;
use crate::state::AppState;

const APP_NAME: &str = "LlmManager";
/// Part of the program instead of an asset file, so `cargo run` and a bundled app look the same.
const CSS: &str = include_str!("../assets/main.css");

fn main() {
    let paths = match Paths::real() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("{APP_NAME}: {error}");
            std::process::exit(1);
        }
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
        .launch(App);
}

#[component]
fn App() -> Element {
    let paths = use_context::<Paths>();
    use_context_provider(|| AppState::load(paths.clone()));
    use_context_provider(ModelsState::new).use_scanner(paths);
    rsx! { Shell {} }
}
