//! The app without a window, with a temporary folder in place of the home folder.

use std::any::Any;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use dioxus::core::{ElementId, Mutation, Mutations, ScopeId};
use dioxus::html::{
    PlatformEventData, SerializedHtmlEventConverter, SerializedMouseData, set_event_converter,
};
use dioxus::prelude::*;
use llm_core::control::Control;
use llm_core::export_zsh;
use llm_core::i18n::Language;
use llm_core::llama_server::{self, LlamaServer};
use llm_core::lm_studio::{self, LmStudio};
use llm_core::paths::Paths;
use llm_core::registry::{Entry, Registry, Runner};
use llm_core::settings::Settings;
use tokio::runtime::Runtime;

use crate::App;
use crate::models::ModelsState;
use crate::server::{ServerAccess, ServerState};
use crate::state::AppState;

/// The programs that stand in for the real ones
pub struct Programs {
    pub launchctl: PathBuf,
    pub llama_port: u16,
    pub lms: PathBuf,
    pub lm_studio_port: u16,
    pub ollama_port: u16,
}

impl Default for Programs {
    fn default() -> Self {
        Self {
            launchctl: "/nonexistent/launchctl".into(),
            llama_port: 1,
            lms: "/nonexistent/lms".into(),
            lm_studio_port: 1,
            ollama_port: 1,
        }
    }
}

pub struct TestApp {
    // Fields are dropped in this order: tasks of the app need the runtime.
    dom: VirtualDom,
    runtime: Runtime,
    pub paths: Paths,
    /// Elements that react to an event, in the order in which they appeared
    listeners: Vec<(String, ElementId)>,
}

impl TestApp {
    /// Draws the first picture. The scan has not started yet.
    ///
    /// No runner is there: the programs do not exist, nothing listens on port 1, and the state is
    /// only asked for once.
    pub fn start(paths: &Paths, language: Language) -> Self {
        let hour = Duration::from_secs(3600);
        Self::with_programs(paths, language, Programs::default(), hour)
    }

    pub fn with_programs(
        paths: &Paths,
        language: Language,
        programs: Programs,
        interval: Duration,
    ) -> Self {
        // Whatever a test does, it can neither reach the real programs nor change what the
        // terminal commands start.
        let real = Paths::real().unwrap();
        let ports = [
            programs.llama_port,
            programs.lm_studio_port,
            programs.ollama_port,
        ];
        assert!(!ports.iter().any(|port| [8080, 1234, 11434].contains(port)));
        assert!(!programs.launchctl.starts_with("/bin"));
        assert!(!programs.lms.starts_with(&real.home));
        assert_ne!(paths.launch_agents, real.launch_agents);
        assert_ne!(paths.llm_serve, real.llm_serve);
        assert_ne!(paths.app_support, real.app_support);

        Settings { language }.save(paths).unwrap();
        let poll = Duration::from_millis(5);
        let llama = LlamaServer::new(
            paths.clone(),
            programs.launchctl,
            programs.llama_port,
            llama_server::Timing {
                poll,
                stop_poll: poll,
                restart_margin: Duration::from_millis(300),
                ..llama_server::Timing::default()
            },
        );
        let lm_studio = LmStudio::new(
            programs.lms,
            programs.lm_studio_port,
            lm_studio::Timing {
                poll,
                late: Duration::from_secs(1),
                ..lm_studio::Timing::default()
            },
        );
        let access = ServerAccess {
            control: Control::new(paths.clone(), llama, lm_studio, programs.ollama_port),
            interval,
            others_interval: interval,
        };
        let mut dom = VirtualDom::new(App)
            .with_root_context(paths.clone())
            .with_root_context(access);
        // The same as in the real window
        set_event_converter(Box::new(SerializedHtmlEventConverter));
        let first = dom.rebuild_to_vec();
        Self {
            listeners: listeners(first),
            dom,
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            paths: paths.clone(),
        }
    }

    /// Waits for the running scan and the first look at the server.
    pub fn settle(&mut self) -> String {
        while self.in_app(|_, models| *models.refreshing.peek())
            || self.in_server(|server| server.seen.peek().is_none())
        {
            self.runtime.block_on(self.dom.wait_for_work());
            self.draw();
        }
        self.html()
    }

    /// Lets the app run until the window shows what is expected.
    pub fn wait_for(&mut self, expected: impl Fn(&str) -> bool) -> String {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let html = self.html();
            if expected(&html) {
                return html;
            }
            assert!(std::time::Instant::now() < deadline, "{}", text_of(&html));
            self.runtime.block_on(async {
                let pause = Duration::from_millis(50);
                // Without work, the next round looks at the time.
                let _ = tokio::time::timeout(pause, self.dom.wait_for_work()).await;
            });
            self.draw();
        }
    }

    pub fn in_server<T>(&self, action: impl FnOnce(ServerState) -> T) -> T {
        let _tokio = self.runtime.enter();
        self.dom
            .in_scope(ScopeId::APP, || action(consume_context()))
    }

    /// An entry of the model list
    pub fn entry(&self, key: &str) -> Entry {
        self.in_app(|_, models| {
            let list = models.list.peek();
            let entries = list.entries();
            let entry = entries.into_iter().find(|entry| entry.key == key);
            entry.unwrap().clone()
        })
    }

    pub fn change_server(&mut self, action: impl FnOnce(ServerState)) -> String {
        self.in_server(action);
        self.draw()
    }

    fn in_app<T>(&self, action: impl FnOnce(AppState, ModelsState) -> T) -> T {
        let _tokio = self.runtime.enter();
        self.dom.in_scope(ScopeId::APP, || {
            action(consume_context(), consume_context())
        })
    }

    pub fn change(&mut self, action: impl FnOnce(AppState)) -> String {
        self.in_app(|state, _| action(state));
        self.draw()
    }

    pub fn change_models(&mut self, action: impl FnOnce(ModelsState)) -> String {
        self.in_app(|_, models| action(models));
        self.draw()
    }

    fn draw(&mut self) -> String {
        // Tasks of the app run in here, and they need timers and threads like in the real window.
        let _tokio = self.runtime.enter();
        let changes = self.dom.render_immediate_to_vec();
        self.listeners.extend(listeners(changes));
        self.html()
    }

    /// Sends an event like the window does. `index` counts the elements that listen to it.
    pub fn send(&mut self, name: &str, index: usize, data: impl Any) -> String {
        let mut elements = self.listeners.iter().filter(|(other, _)| other == name);
        let (_, element) = elements.nth(index).expect("nobody listens");
        self.send_to(name, *element, data)
    }

    fn send_to(&mut self, name: &str, element: ElementId, data: impl Any) -> String {
        let data: Rc<dyn Any> = Rc::new(PlatformEventData::new(Box::new(data)));
        let runtime = self.dom.runtime();
        {
            let _tokio = self.runtime.enter();
            runtime.handle_event(name, Event::new(data, true), element);
        }
        self.draw()
    }

    /// Clicks one of the elements that appeared last, 0 is the newest. The buttons that start a
    /// model are the newest ones after its details have been opened, because Dioxus creates the
    /// parts of a component from the end to the start.
    pub fn click_newest(&mut self, index: usize) -> String {
        let mut clicks = self
            .listeners
            .iter()
            .rev()
            .filter(|(name, _)| name == "click");
        let (_, element) = clicks.nth(index).expect("nothing to click");
        self.send_to("click", *element, SerializedMouseData::default())
    }

    pub fn html(&self) -> String {
        dioxus_ssr::render(&self.dom)
    }

    pub fn saved_language(&self) -> Language {
        Settings::load(&self.paths, || panic!("no language saved"))
            .unwrap()
            .settings
            .language
    }
}

fn listeners(changes: Mutations) -> Vec<(String, ElementId)> {
    let edits = changes.edits.into_iter();
    edits
        .filter_map(|edit| match edit {
            Mutation::NewEventListener { name, id } => Some((name, id)),
            _ => None,
        })
        .collect()
}

/// Compares whole text nodes, because "Find" is also part of "Finden".
pub fn shows(html: &str, text: &str) -> bool {
    html.contains(&format!(">{text}<"))
}

/// The visible text with one space between the elements.
pub fn text_of(html: &str) -> String {
    let texts = html.split('<').filter_map(|part| part.split_once('>'));
    let texts: Vec<&str> = texts
        .flat_map(|(_, text)| text.split_whitespace())
        .collect();
    texts.join(" ")
}

/// A home folder with models that take no space: the files only claim to be big.
pub struct TestHome {
    root: tempfile::TempDir,
    pub paths: Paths,
}

impl TestHome {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        Self { root, paths }
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.root.path().join(path)
    }

    /// Writes a file below the home folder and fills it up to `size`.
    pub fn write(&self, path: &str, content: impl AsRef<[u8]>, size: u64) -> &Self {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = File::create(path).unwrap();
        file.write_all(content.as_ref()).unwrap();
        file.set_len(size.max(content.as_ref().len() as u64))
            .unwrap();
        self
    }

    /// `path` is below the model folder of LM Studio.
    pub fn gguf(&self, path: &str, size: u64, numbers: &[(&str, u32)]) -> &Self {
        self.write(&format!(".lmstudio/models/{path}"), header(numbers), size)
    }

    pub fn mlx(&self, folder: &str, size: u64) -> &Self {
        let folder = format!(".lmstudio/models/{folder}");
        self.write(&format!("{folder}/config.json"), CONFIG, 0)
            .write(&format!("{folder}/tokenizer.json"), "{}", 0)
            .write(&format!("{folder}/model.safetensors"), "", size)
    }

    /// What LM Studio writes next to a model from its own catalog. `key` is then its name.
    pub fn lms_key(&self, key: &str, folder: &str) -> &Self {
        let (owner, name) = key.split_once('/').unwrap();
        let (user, repo) = folder.split_once('/').unwrap();
        let manifest = format!(
            r#"{{"owner": "{owner}", "name": "{name}", "dependencies": [{{"type": "model",
            "purpose": "baseModel", "sources": [
                {{"type": "huggingface", "user": "{user}", "repo": "{repo}"}}]}}]}}"#
        );
        self.write(
            &format!(".lmstudio/hub/models/{key}/manifest.json"),
            manifest,
            0,
        )
    }

    pub fn model_list(&self, content: &str) -> &Self {
        fs::create_dir_all(&self.paths.app_support).unwrap();
        fs::write(self.paths.models_file(), content).unwrap();
        self
    }
}

pub const GB: u64 = 1_000_000_000;

/// Models for the server: `qwen3.5` fits, `qwen3.8` and `qwen3.8-mtp` are two tight entries of one
/// model with the same alias, `qwen4` is too big, and two models have no entry.
pub fn home_with_entries() -> TestHome {
    let home = TestHome::new();
    let small = "unsloth/Qwen3.5-9B-GGUF/Qwen3.5-9B-Q4_K_M.gguf";
    let tight = "unsloth/Qwen3.8-27B-GGUF/Qwen3.8-27B-Q4_K_XL.gguf";
    let huge = "unsloth/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B-Q4_K_M.gguf";
    home.gguf(small, 6 * GB, &[])
        .gguf(tight, 17 * GB, &[])
        .gguf(huge, 22 * GB, &[])
        .gguf("a/Mistral-7B-GGUF/Mistral-7B-Q8_0.gguf", 7 * GB, &[])
        .mlx("community/gemma-4-26B-A4B-it-QAT-MLX-4bit", 6 * GB);
    let entry = |key: &str, file: &str, alias: &str, flags: &[&str]| Entry {
        key: key.to_owned(),
        runner: Runner::LlamaCpp {
            file: home.paths.lmstudio_models.join(file),
        },
        alias: alias.to_owned(),
        context: 65_536,
        extra_flags: flags.iter().map(|&flag| flag.to_owned()).collect(),
        description: String::new(),
        notes: String::new(),
    };
    let registry = Registry {
        default_key: Some("qwen3.5".to_owned()),
        entries: vec![
            entry("qwen3.5", small, "qwen3.5-9b", &[]),
            entry("qwen3.8", tight, "qwen3.8-27b", &["--temp", "1.0"]),
            entry("qwen3.8-mtp", tight, "qwen3.8-27b", &["--top-k", "20"]),
            entry("qwen4", huge, "qwen4-35b-a3b", &[]),
        ],
    };
    registry.save(&home.paths).unwrap();
    let selected = home.paths.selected_file();
    export_zsh::write(&registry, &selected, &home.paths.zsh_list()).unwrap();
    home
}

const CONFIG: &str = r#"{"model_type": "gemma4", "max_position_embeddings": 262144,
    "quantization": {"bits": 4}, "num_hidden_layers": 10, "num_attention_heads": 4,
    "num_key_value_heads": 4, "head_dim": 256}"#;

/// The first bytes of a GGUF file: 41 layers, of which every fourth has a cache.
fn header(numbers: &[(&str, u32)]) -> Vec<u8> {
    let text = |text: &str| [&(text.len() as u64).to_le_bytes(), text.as_bytes()].concat();
    let tensors = 41_u64;
    let defaults = [
        ("test.block_count", 41),
        ("test.context_length", 262_144),
        ("test.attention.head_count_kv", 2),
        ("test.attention.key_length", 256),
        ("test.attention.value_length", 256),
        ("test.full_attention_interval", 4),
    ];
    let own = |key: &str| numbers.iter().any(|(other, _)| *other == key);
    let numbers: Vec<_> = defaults
        .into_iter()
        .filter(|(key, _)| !own(key))
        .chain(numbers.iter().copied())
        .collect();

    let mut bytes = b"GGUF".to_vec();
    bytes.extend(3_u32.to_le_bytes());
    bytes.extend(tensors.to_le_bytes());
    bytes.extend((numbers.len() as u64 + 1).to_le_bytes());
    bytes.extend(text("general.architecture"));
    bytes.extend(8_u32.to_le_bytes());
    bytes.extend(text("test"));
    for (key, value) in numbers {
        bytes.extend(text(key));
        bytes.extend(4_u32.to_le_bytes());
        bytes.extend(value.to_le_bytes());
    }
    for index in 0..tensors {
        bytes.extend(text(&format!("blk.{index}.weight")));
        bytes.extend(1_u32.to_le_bytes());
        bytes.extend(8_u64.to_le_bytes());
        bytes.extend(0_u32.to_le_bytes());
        bytes.extend((index * 32).to_le_bytes());
    }
    // Room for the tensors, also in a file without a size.
    bytes.resize(bytes.len() + 41 * 32 + 32, 0);
    bytes
}

pub fn read(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap()
}
