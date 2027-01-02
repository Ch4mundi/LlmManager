//! Window of LlmManager. All logic that does not need a window lives in `llm-core`.

mod already_open;
mod app_menu;
mod desktop;
mod downloads;
mod find;
mod freeing;
mod login;
mod menu;
mod menu_bar;
mod models;
mod parts;
mod server;
mod shell;
mod state;
mod status;
#[cfg(test)]
mod testing;
mod tests;
mod tests_state;
mod window;

use std::path::PathBuf;
use std::time::Duration;

use dioxus::desktop::{Config, LogicalSize, WindowBuilder};
use dioxus::prelude::*;
use llm_core::control::Control;
use llm_core::hugging_face::{self, HuggingFace};
use llm_core::instance::{self, First, Start, Wish};
use llm_core::llama_server::{self, LlamaServer};
use llm_core::lm_studio::{self, LmStudio};
use llm_core::login::{Login, WITHOUT_WINDOW};
use llm_core::open_programs::OpenPrograms;
use llm_core::paths::Paths;
use llm_core::removal::{self, Running, Trash};
use llm_core::splash::{self, Splash};
use llm_core::system::Memory;

use crate::desktop::Desktop;
use crate::downloads::{DownloadAccess, DownloadsState};
use crate::find::FindState;
use crate::freeing::FreeingState;
use crate::login::LoginState;
use crate::models::{ModelsState, RemovalAccess, RemovalState};
use crate::server::{Pace, ServerAccess, ServerState};
use crate::shell::Shell;
use crate::state::AppState;
use crate::status::MemoryState;
use crate::tests_state::{TestAccess, TestsState};
use crate::window::{Opening, Window, WindowState};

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
    dioxus::logger::initialize_default();
    let is_at_login = std::env::args_os().any(|argument| argument == WITHOUT_WINDOW);
    let opening = if is_at_login {
        Opening::MenuBar
    } else {
        Opening::Window
    };
    // Before anything else of the app reads or writes a file, or asks a server.
    let _only_copy = only_copy(&paths, opening);

    // The only place that names the real programs and the real address of Hugging Face. Tests start
    // `App` with other ones.
    let hugging_face = HuggingFace::new(hugging_face::ADDRESS, hugging_face::Timing::default());
    let llama = LlamaServer::new(
        paths.clone(),
        PathBuf::from(LAUNCHCTL),
        LLAMA_PORT,
        llama_server::Timing::default(),
    );
    let lm_studio = LmStudio::new(paths.lms(), LM_STUDIO_PORT, lm_studio::Timing::default());
    let splash = Splash::new(
        paths.clone(),
        PathBuf::from(LAUNCHCTL),
        splash::PORT,
        splash::Timing::default(),
    );
    let access = ServerAccess {
        control: Control::new(
            paths.clone(),
            llama,
            lm_studio,
            splash,
            OLLAMA_PORT,
            Memory::of_this_mac(),
        ),
        pace: Pace {
            visible: Duration::from_secs(2),
            others: Duration::from_secs(10),
            hidden: Duration::from_secs(10),
            hidden_others: Duration::from_secs(60),
        },
    };

    let program = std::env::current_exe().ok();
    let login = Login::new(&paths, program.as_deref(), Login::is_switched_off_in_macos);

    let window = WindowBuilder::new()
        .with_title(APP_NAME)
        .with_visible(opening == Opening::Window)
        .with_inner_size(LogicalSize::new(1100.0, 720.0))
        .with_min_inner_size(LogicalSize::new(860.0, 560.0));
    // No `with_menu`: until the page is there, the default menu lets the user quit. After that,
    // `Desktop` replaces it. For the same reason, closing the window quits until then.
    let config = Config::new()
        .with_window(window)
        // The icon opens its menu.
        .with_tray_icon_show_window_on_click(false)
        // Whatever happens on the page, the window never shows another one. Links open the browser.
        .with_navigation_handler(|_| false)
        .with_custom_head(format!("<style>{CSS}</style>"));
    let config = desktop::from_the_first_moment(config, opening);

    LaunchBuilder::desktop()
        .with_cfg(config)
        .with_context(paths)
        .with_context(opening)
        .with_context(login)
        .with_context(access)
        .with_context(hugging_face)
        .with_context(OpenPrograms::of_this_mac())
        .with_context(DownloadAccess::default())
        .with_context(TestAccess::default())
        .with_context(RemovalAccess {
            trash: Trash::of_macos(),
            running: Running::on_this_mac(),
            timing: removal::Timing::default(),
        })
        .launch(Desktop);
}

/// Ends this copy of the app if there is already one for this home folder. The result has to stay until
/// the end of the app.
fn only_copy(paths: &Paths, opening: Opening) -> Option<First> {
    let wish = match opening {
        Opening::Window => Wish::Window,
        Opening::MenuBar => Wish::Presence,
    };
    match instance::start(paths, wish, instance::Timing::default()) {
        Ok(Start::First(first)) => {
            if let Err(error) = first.listen(desktop::open_for) {
                error!("a second copy of the app cannot open this window: {error}");
            }
            Some(first)
        }
        Ok(Start::AlreadyThere) => {
            info!("the app is already open");
            std::process::exit(0);
        }
        Ok(Start::Opened) => {
            info!("the app is already open, so its window was opened");
            std::process::exit(0);
        }
        Ok(Start::Silent) => {
            already_open::say_that_it_hangs(paths);
            std::process::exit(1);
        }
        // The folder of the app cannot be used. The window can say so, this function cannot.
        Err(error) => {
            error!("nothing prevents a second copy of the app: {error}");
            None
        }
    }
}

/// The states and the window. `children` are only for the real app: the menus of macOS.
#[component]
fn App(children: Element) -> Element {
    let paths = use_context::<Paths>();
    let app = use_context_provider(|| AppState::load(paths.clone()));
    let models = use_context_provider(ModelsState::new);
    let ServerAccess { control, pace } = use_context();
    models.use_scanner(control.clone());
    let hugging_face = use_context::<HuggingFace>();
    use_context_provider(|| FindState::new(hugging_face.clone(), paths));
    let source = control.memory().clone();
    let server = use_context_provider(|| ServerState::new(control, models));
    let memory = use_context_provider(|| MemoryState::new(source, server));
    models.use_names(server);
    let programs = use_context::<OpenPrograms>();
    use_context_provider(|| FreeingState::new(app, server, programs));
    let access = use_context::<DownloadAccess>();
    let downloads =
        use_context_provider(|| DownloadsState::new(app, server, models, hugging_face, access));
    let access = use_context::<TestAccess>();
    let tests = use_context_provider(|| TestsState::new(app, server, models, downloads, access));
    let access = use_context::<RemovalAccess>();
    let removal = use_context_provider(|| RemovalState::new(app, server, models, tests, access));
    let window = use_context::<Window>();
    let window = use_context_provider(|| {
        WindowState::new(window, app, server, models, downloads, tests, removal)
    });
    let login = use_context::<Login>();
    use_context_provider(|| LoginState::new(login));
    window.use_followers();
    let visible = window.use_visible();
    server.use_watcher(visible, pace);
    memory.use_watcher(visible, pace);
    downloads.use_followers(visible);
    tests.use_followers(visible);
    rsx! {
        Shell {}
        {children}
    }
}
