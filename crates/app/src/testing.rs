//! The app without a window, with a temporary folder in place of the home folder.

use std::any::Any;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use dioxus::core::{ElementId, Mutation, Mutations, ScopeId};
use dioxus::html::{PlatformEventData, SerializedHtmlEventConverter, set_event_converter};
use dioxus::prelude::*;
use llm_core::i18n::Language;
use llm_core::paths::Paths;
use llm_core::settings::Settings;
use tokio::runtime::Runtime;

use crate::App;
use crate::models::ModelsState;
use crate::state::AppState;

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
    pub fn start(paths: &Paths, language: Language) -> Self {
        Settings { language }.save(paths).unwrap();
        let mut dom = VirtualDom::new(App).with_root_context(paths.clone());
        // The same as in the real window
        set_event_converter(Box::new(SerializedHtmlEventConverter));
        let first = dom.rebuild_to_vec();
        Self {
            listeners: listeners(first),
            dom,
            runtime: tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap(),
            paths: paths.clone(),
        }
    }

    /// Waits for the running scan.
    pub fn settle(&mut self) -> String {
        while self.in_app(|_, models| *models.refreshing.peek()) {
            self.runtime.block_on(self.dom.wait_for_work());
            self.draw();
        }
        self.html()
    }

    fn in_app<T>(&self, action: impl FnOnce(AppState, ModelsState) -> T) -> T {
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
        let changes = self.dom.render_immediate_to_vec();
        self.listeners.extend(listeners(changes));
        self.html()
    }

    /// Sends an event like the window does. `index` counts the elements that listen to it.
    pub fn send(&mut self, name: &str, index: usize, data: impl Any) -> String {
        let mut elements = self.listeners.iter().filter(|(other, _)| other == name);
        let (_, element) = elements.nth(index).expect("nobody listens");
        let data: Rc<dyn Any> = Rc::new(PlatformEventData::new(Box::new(data)));
        let runtime = self.dom.runtime();
        runtime.handle_event(name, Event::new(data, true), *element);
        self.draw()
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

    pub fn model_list(&self, content: &str) -> &Self {
        fs::create_dir_all(&self.paths.app_support).unwrap();
        fs::write(self.paths.models_file(), content).unwrap();
        self
    }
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
