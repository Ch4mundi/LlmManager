//! The app without a window, with a temporary folder in place of the home folder.

use std::any::Any;
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use dioxus::core::{
    AttributeValue, DynamicNode, ElementId, Mutation, Mutations, ScopeId, TemplateAttribute,
    TemplateNode, VNode,
};
use dioxus::html::{
    PlatformEventData, SerializedFormData, SerializedHtmlEventConverter, SerializedKeyboardData,
    SerializedMouseData, set_event_converter,
};
use dioxus::prelude::*;
use llm_core::control::Control;
use llm_core::download::Options;
use llm_core::hugging_face::{self, HuggingFace};
use llm_core::i18n::{Language, Texts};
use llm_core::llama_server::{self, LlamaServer};
use llm_core::lm_studio::{self, LmStudio};
use llm_core::login::Login;
use llm_core::open_programs::{self, OpenPrograms, Snapshot};
use llm_core::paths::Paths;
use llm_core::registry::{Entry, Registry, Runner};
use llm_core::removal::{self, Running, Trash};
use llm_core::settings::Settings;
use llm_core::splash::{self, Splash};
use llm_core::system::{Memory, Pressure, Sample, Swap, Usage};
use llm_core::trial::{self, Around, Heat, Power, Surroundings};
use llm_core::zsh_sync;
use tokio::runtime::Runtime;

use crate::downloads::{DownloadAccess, DownloadsState};
use crate::find::FindState;
use crate::menu::Action;
use crate::menu_bar::{self, Description};
use crate::models::{ModelsState, RemovalAccess, RemovalState};
use crate::server::{Pace, ServerAccess, ServerState};
use crate::state::AppState;
use crate::status::MemoryState;
use crate::tests_state::{TestAccess, TestsState};
use crate::window::{Opening, Order, Window, WindowState};
use crate::{App, AppProps};

/// The programs that stand in for the real ones
pub struct Programs {
    pub launchctl: PathBuf,
    pub llama_port: u16,
    pub lms: PathBuf,
    pub lm_studio_port: u16,
    pub ollama_port: u16,
    /// Another one than for llama-server, because both stand in for a single service
    pub splash_launchctl: PathBuf,
    pub splash_port: u16,
    pub hugging_face: String,
    pub downloads: DownloadAccess,
    pub tests: TestAccess,
    /// Never the one of this Mac, which would depend on the apps that are open
    pub memory: Memory,
    /// Programs that run, by their paths
    pub running: Running,
    /// Programs that could be closed. Never the ones of this Mac
    pub open: OpenPrograms,
    /// `None` for a folder `.Trash` in the home folder of the test
    pub trash: Option<Trash>,
    /// How long LM Studio may go on with a load that was cancelled
    pub late: Duration,
    pub opening: Opening,
    /// The program that runs, for "Open at login". `None` stands for one in the terminal.
    pub program: Option<PathBuf>,
    /// The user has switched off the LaunchAgent in System Settings.
    pub is_switched_off: bool,
}

/// Moves everything into a folder of the test, like macOS does with the real one.
pub fn trash_in(paths: &Paths) -> Trash {
    let home = paths.home.canonicalize().unwrap();
    assert!(home.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    Trash::new(move |path| {
        assert!(path.canonicalize()?.starts_with(&home));
        let folder = home.join(".Trash");
        fs::create_dir_all(&folder)?;
        let place = folder.join(path.file_name().unwrap());
        assert!(!place.exists());
        fs::rename(path, &place)?;
        Ok(place)
    })
}

/// Enough for every model that is not too big
pub const ROOMY: Sample = Sample {
    ram: Some(24 << 30),
    free_percent: Some(82),
    pressure: Some(Pressure::Normal),
    swap: Some(Swap {
        used: 8 * GB / 10,
        total: 2 * GB,
    }),
    usage: Some(Usage {
        free: 10 * GB,
        cached: 8 * GB,
        apps: 3 * GB,
        wired: 3 * GB,
        compressed: GB / 2,
    }),
};

/// Nothing that makes a result hard to compare
pub const QUIET: Around = Around {
    power: Some(Power {
        is_battery: false,
        charge: None,
    }),
    is_low_power_mode: Some(false),
    heat: Some(Heat::Normal),
    is_downloading: Some(false),
};

impl Default for Programs {
    fn default() -> Self {
        Self {
            launchctl: "/nonexistent/launchctl".into(),
            llama_port: 1,
            lms: "/nonexistent/lms".into(),
            lm_studio_port: 1,
            ollama_port: 1,
            splash_launchctl: "/nonexistent/launchctl".into(),
            splash_port: 1,
            hugging_face: "http://127.0.0.1:1".to_owned(),
            downloads: DownloadAccess {
                options: Options {
                    first_wait: Duration::from_millis(20),
                    longest_wait: Duration::from_millis(100),
                    block_bytes: 10_000,
                    // Whatever is free on the Mac that runs the test
                    reserve_bytes: 0,
                    tell_every: Duration::from_millis(20),
                    ..Options::default()
                },
                calm: Duration::from_millis(300),
                retry: Duration::from_millis(100),
            },
            tests: TestAccess {
                timing: trial::Timing {
                    poll: Duration::from_millis(5),
                    sure: Duration::from_millis(30),
                    conditions: Duration::from_millis(20),
                    cool: Duration::ZERO,
                    cooling: Duration::ZERO,
                    ..trial::Timing::default()
                },
                calm: Duration::from_millis(300),
                surroundings: Some(Surroundings::new(|| QUIET)),
            },
            memory: Memory::new(|| ROOMY),
            running: Running::new(Vec::new),
            open: OpenPrograms::new(
                Snapshot::default,
                |request| panic!("{request:?}"),
                open_programs::Timing::default(),
            ),
            trash: None,
            late: Duration::from_secs(1),
            opening: Opening::Window,
            program: None,
            is_switched_off: false,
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
    /// What the app has asked the real window to do
    orders: Rc<RefCell<Vec<Order>>>,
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
        // Whatever a test does, it can neither reach the real programs and the internet nor change
        // what the terminal commands start.
        let real = Paths::real().unwrap();
        let ports = [
            programs.llama_port,
            programs.lm_studio_port,
            programs.ollama_port,
            programs.splash_port,
        ];
        let real_ports = [8080, 1234, 11434, splash::PORT];
        assert!(!ports.iter().any(|port| real_ports.contains(port)));
        assert!(programs.hugging_face.starts_with("http://127.0.0.1:"));
        assert!(!programs.launchctl.starts_with("/bin"));
        assert!(!programs.splash_launchctl.starts_with("/bin"));
        assert!(!programs.lms.starts_with(&real.home));
        assert_ne!(paths.launch_agents, real.launch_agents);
        assert_ne!(paths.llm_serve, real.llm_serve);
        assert_ne!(paths.app_support, real.app_support);
        assert_ne!(paths.scripts, real.scripts);
        assert_ne!(paths.ollama, real.ollama);
        // Only the preview shows the real models, and it has no Hugging Face to load more.
        assert!(
            paths.lmstudio_models != real.lmstudio_models
                || programs.hugging_face == "http://127.0.0.1:1"
        );

        Settings::defaults(language).save(paths).unwrap();
        let poll = Duration::from_millis(5);
        let splash = Splash::new(
            paths.clone(),
            programs.splash_launchctl,
            programs.splash_port,
            splash::Timing {
                poll,
                stop_poll: poll,
                // A test that fails waits for a start that goes on.
                stall: Duration::from_secs(10),
                ..splash::Timing::default()
            },
        );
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
                appear: Duration::from_secs(2),
                late: programs.late,
                ..lm_studio::Timing::default()
            },
        );
        let access = ServerAccess {
            control: Control::new(
                paths.clone(),
                llama,
                lm_studio,
                splash,
                programs.ollama_port,
                programs.memory,
            ),
            pace: Pace {
                visible: interval,
                others: interval,
                hidden: interval,
                hidden_others: interval,
            },
        };
        // The preview shows the real models, but nothing can delete them there.
        let trash =
            programs
                .trash
                .unwrap_or_else(|| match paths.lmstudio_models == real.lmstudio_models {
                    true => Trash::new(|_| Err(std::io::Error::other("no Trash in the preview"))),
                    false => trash_in(paths),
                });
        let removal = RemovalAccess {
            trash,
            running: programs.running,
            timing: removal::Timing {
                poll,
                ..removal::Timing::default()
            },
        };
        let login = Login::new(paths, programs.program.as_deref(), move |_| {
            programs.is_switched_off
        });
        let timing = hugging_face::Timing::default();
        let hugging_face = HuggingFace::new(&programs.hugging_face, timing);
        let orders = Rc::new(RefCell::new(Vec::new()));
        let window = {
            let orders = Rc::clone(&orders);
            Window::new(programs.opening, move |order| {
                orders.borrow_mut().push(order)
            })
        };
        // Without the menus, which only macOS itself can show
        let mut dom = VirtualDom::new_with_props(
            App,
            AppProps {
                children: VNode::empty(),
            },
        )
        .with_root_context(paths.clone())
        .with_root_context(login)
        .with_root_context(access)
        .with_root_context(hugging_face)
        .with_root_context(programs.open)
        .with_root_context(programs.downloads)
        .with_root_context(programs.tests)
        .with_root_context(removal)
        .with_root_context(window);
        // The same as in the real window
        set_event_converter(Box::new(SerializedHtmlEventConverter));
        let first = dom.rebuild_to_vec();
        // As if the menus were there
        dom.in_scope(ScopeId::APP, || {
            consume_context::<WindowState>().has_icon.set(true);
        });
        Self {
            listeners: listeners(first),
            dom,
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            paths: paths.clone(),
            orders,
        }
    }

    /// The orders since the last call
    pub fn orders(&self) -> Vec<Order> {
        self.orders.take()
    }

    pub fn in_window<T>(&self, action: impl FnOnce(WindowState) -> T) -> T {
        let _tokio = self.runtime.enter();
        self.dom
            .in_scope(ScopeId::APP, || action(consume_context()))
    }

    /// The icon in the menu bar with its menu, as macOS would show it now
    pub fn menu_bar(&self) -> Description {
        self.dom.in_scope(ScopeId::APP, || {
            menu_bar::describe(
                consume_context(),
                consume_context(),
                consume_context(),
                consume_context(),
                consume_context(),
                consume_context(),
            )
        })
    }

    /// A click in one of the menus
    pub fn choose(&mut self, action: Action) -> String {
        self.change_window(|window| window.carry_out(action))
    }

    pub fn change_window(&mut self, action: impl FnOnce(WindowState)) -> String {
        self.in_window(action);
        self.draw()
    }

    /// Waits for the running scan and the first look at the server.
    pub fn settle(&mut self) -> String {
        self.wait_until(|app| {
            !app.in_app(|_, models| *models.refreshing.peek())
                && app.in_server(|server| server.seen.peek().is_some())
        })
    }

    /// Lets the app run until the window shows what is expected.
    pub fn wait_for(&mut self, expected: impl Fn(&str) -> bool) -> String {
        self.wait_until(|app| expected(&app.html()))
    }

    /// The same for everything outside the window
    pub fn wait_until(&mut self, expected: impl Fn(&Self) -> bool) -> String {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let html = self.html();
            if expected(self) {
                return html;
            }
            assert!(std::time::Instant::now() < deadline, "{}", text_of(&html));
            // Without work, the next round looks at the time.
            self.pause(Duration::from_millis(50));
        }
    }

    /// Waits for work of the app, but not longer than this.
    pub fn pause(&mut self, time: Duration) -> String {
        self.runtime.block_on(async {
            let _ = tokio::time::timeout(time, self.dom.wait_for_work()).await;
        });
        self.draw()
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

    pub fn change_memory(&mut self, sample: Sample) -> String {
        let _tokio = self.runtime.enter();
        self.dom.in_scope(ScopeId::APP, || {
            consume_context::<MemoryState>().show(sample);
        });
        self.draw()
    }

    fn in_app<T>(&self, action: impl FnOnce(AppState, ModelsState) -> T) -> T {
        let _tokio = self.runtime.enter();
        self.dom.in_scope(ScopeId::APP, || {
            action(consume_context(), consume_context())
        })
    }

    pub fn in_models<T>(&self, action: impl FnOnce(ModelsState) -> T) -> T {
        self.in_app(|_, models| action(models))
    }

    pub fn in_find<T>(&self, action: impl FnOnce(FindState) -> T) -> T {
        self.dom
            .in_scope(ScopeId::APP, || action(consume_context()))
    }

    pub fn in_removal<T>(&self, action: impl FnOnce(RemovalState) -> T) -> T {
        let _tokio = self.runtime.enter();
        self.dom
            .in_scope(ScopeId::APP, || action(consume_context()))
    }

    pub fn change_removal(&mut self, action: impl FnOnce(RemovalState)) -> String {
        self.in_removal(action);
        self.draw()
    }

    pub fn in_downloads<T>(&self, action: impl FnOnce(DownloadsState) -> T) -> T {
        let _tokio = self.runtime.enter();
        self.dom
            .in_scope(ScopeId::APP, || action(consume_context()))
    }

    pub fn in_tests<T>(&self, action: impl FnOnce(TestsState) -> T) -> T {
        let _tokio = self.runtime.enter();
        self.dom
            .in_scope(ScopeId::APP, || action(consume_context()))
    }

    pub fn change_tests(&mut self, action: impl FnOnce(TestsState)) -> String {
        self.in_tests(action);
        self.draw()
    }

    pub fn change_downloads(&mut self, action: impl FnOnce(DownloadsState)) -> String {
        self.in_downloads(action);
        self.draw()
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

    /// Clicks the only button with this text. If a label for screen readers says more, that one
    /// counts.
    pub fn click(&mut self, label: &str) -> String {
        let buttons = self.elements().into_iter().filter(|element| {
            let spoken = element.attribute("aria-label");
            element.tag == "button" && spoken.unwrap_or(&element.text) == label
        });
        let buttons: Vec<Found> = buttons.collect();
        let [button] = &buttons[..] else {
            let text = text_of(&self.html());
            panic!("{} buttons {label:?} in {text}", buttons.len());
        };
        assert_ne!(button.attribute("disabled"), Some("true"), "{label}");
        if button.attribute("type") == Some("submit") {
            // What the window does after a click on it
            return self.submit();
        }
        let id = button.id.expect("nobody listens");
        self.send_to("click", id, SerializedMouseData::default())
    }

    /// Changes the text of a field.
    pub fn type_into(&mut self, id: &str, text: &str) -> String {
        let field = self.element(|element| element.attribute("id") == Some(id));
        let data = SerializedFormData::new(text.to_owned(), Vec::new());
        self.send_to("input", field, data)
    }

    /// Sends the only form, like the Return key in one of its fields.
    pub fn submit(&mut self) -> String {
        let form = self.element(|element| element.tag == "form");
        let data = SerializedFormData::new(String::new(), Vec::new());
        self.send_to("submit", form, data)
    }

    /// Clicks on the element with this id.
    pub fn click_on(&mut self, id: &str) -> String {
        let element = self.element(|element| element.attribute("id") == Some(id));
        self.send_to("click", element, SerializedMouseData::default())
    }

    /// Chooses one of the options of a select.
    pub fn pick(&mut self, id: &str, index: usize) -> String {
        let element = self.element(|element| element.attribute("id") == Some(id));
        let data = SerializedFormData::new(index.to_string(), Vec::new());
        self.send_to("change", element, data)
    }

    /// Presses a key while the element with this id has the keyboard focus.
    pub fn press(&mut self, id: &str, key: Key) -> String {
        let element = self.element(|element| element.attribute("id") == Some(id));
        let data = SerializedKeyboardData::new(
            key,
            Code::Unidentified,
            Location::Standard,
            false,
            Modifiers::empty(),
            false,
        );
        self.send_to("keydown", element, data)
    }

    pub fn texts(&self) -> &'static Texts {
        self.in_app(|state, _| state.language().texts())
    }

    /// Changes the checkbox with this label for screen readers.
    pub fn tick_named(&mut self, label: &str) -> String {
        let field = self.element(|element| {
            element.attribute("type") == Some("checkbox")
                && element.attribute("aria-label") == Some(label)
        });
        let data = SerializedFormData::new("true".to_owned(), Vec::new());
        self.send_to("change", field, data)
    }

    /// Changes the only checkbox.
    pub fn tick(&mut self, checkbox: bool) -> String {
        let field = self.element(|element| element.attribute("type") == Some("checkbox"));
        let data = SerializedFormData::new(checkbox.to_string(), Vec::new());
        self.send_to("change", field, data)
    }

    fn element(&self, is_it: impl Fn(&Found) -> bool) -> ElementId {
        let found = self.elements().into_iter().find(is_it);
        let id = found.and_then(|element| element.id);
        id.unwrap_or_else(|| panic!("no such element in {}", text_of(&self.html())))
    }

    /// Everything that is drawn now, in the order on the screen
    fn elements(&self) -> Vec<Found> {
        let mut found = Vec::new();
        self.collect(self.dom.base_scope().root_node(), &mut found);
        found
    }

    /// Returns the text inside.
    fn collect(&self, node: &VNode, found: &mut Vec<Found>) -> String {
        let roots = node.template.roots.iter();
        let texts = roots.map(|root| self.collect_part(node, root, found));
        join(texts)
    }

    fn collect_part(&self, node: &VNode, part: &TemplateNode, found: &mut Vec<Found>) -> String {
        match part {
            TemplateNode::Text { text } => (*text).to_owned(),
            TemplateNode::Dynamic { id } => match &node.dynamic_nodes[*id] {
                DynamicNode::Text(text) => text.value.clone(),
                DynamicNode::Placeholder(_) => String::new(),
                DynamicNode::Fragment(nodes) => {
                    join(nodes.iter().map(|node| self.collect(node, found)))
                }
                DynamicNode::Component(component) => {
                    let scope = component.mounted_scope(*id, node, &self.dom);
                    scope.map_or_else(String::new, |scope| self.collect(scope.root_node(), found))
                }
            },
            TemplateNode::Element {
                tag,
                attrs,
                children,
                ..
            } => {
                let mut element = Found {
                    tag,
                    text: String::new(),
                    attributes: Vec::new(),
                    id: None,
                };
                for attribute in *attrs {
                    match attribute {
                        TemplateAttribute::Static { name, value, .. } => {
                            element.attributes.push((name, (*value).to_owned()));
                        }
                        TemplateAttribute::Dynamic { id } => {
                            element.id = node.mounted_dynamic_attribute(*id, &self.dom);
                            for attribute in &*node.dynamic_attrs[*id] {
                                let value = match &attribute.value {
                                    AttributeValue::Text(text) => text.clone(),
                                    AttributeValue::Bool(value) => value.to_string(),
                                    _ => continue,
                                };
                                element.attributes.push((attribute.name, value));
                            }
                        }
                    }
                }
                // Parents come first, as on the screen.
                let index = found.len();
                found.push(element);
                let parts = children.iter();
                let text = join(parts.map(|part| self.collect_part(node, part, found)));
                found[index].text.clone_from(&text);
                text
            }
        }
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

/// An element on the screen
struct Found {
    tag: &'static str,
    /// All text inside
    text: String,
    attributes: Vec<(&'static str, String)>,
    /// Only elements that can change have one.
    id: Option<ElementId>,
}

impl Found {
    fn attribute(&self, name: &str) -> Option<&str> {
        let mut attributes = self.attributes.iter();
        let (_, value) = attributes.find(|(other, _)| *other == name)?;
        Some(value)
    }
}

/// With one space between the parts, like [`text_of`]
fn join(parts: impl Iterator<Item = String>) -> String {
    let parts: Vec<String> = parts.collect();
    let words: Vec<&str> = parts
        .iter()
        .flat_map(|part| part.split_whitespace())
        .collect();
    words.join(" ")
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
    html.contains(&format!(">{}<", text.replace('&', "&#38;")))
}

/// Fields get their text from a script in the window. A page without one needs it in the HTML.
fn with_values(html: &str) -> String {
    let html = html.split("<textarea").enumerate().map(|(index, part)| {
        if index == 0 {
            return part.to_owned();
        }
        let (_, value) = part.split_once("initial_value=\"").unwrap();
        let (value, _) = value.split_once('"').unwrap();
        let (tag, rest) = part.split_once("></textarea>").unwrap();
        format!("<textarea{tag}>{value}</textarea>{rest}")
    });
    html.collect::<String>().replace("initial_value=", "value=")
}

/// Writes what the app has drawn as a page with the real styles, once light and once dark.
pub fn write_page(folder: &Path, name: &str, language: Language, html: &str) {
    let html = with_values(html);
    for (mode, media) in [("light", "not all"), ("dark", "all")] {
        let css = crate::CSS
            .replace("(prefers-color-scheme: dark)", media)
            .replace("color-scheme: light dark", &format!("color-scheme: {mode}"));
        let code = language.code();
        let page = format!(
            "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>{name}</title>\
             <style>{css}</style></head><body><div id=\"main\">{html}</div></body></html>"
        );
        fs::write(folder.join(format!("{name}-{code}-{mode}.html")), page).unwrap();
    }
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
    // The user has already agreed that the app writes both lists.
    fs::create_dir_all(&home.paths.scripts).unwrap();
    let look = zsh_sync::look(&home.paths).unwrap();
    zsh_sync::write(&home.paths, &look).unwrap();
    home
}

pub const CONFIG: &str = r#"{"model_type": "gemma4", "max_position_embeddings": 262144,
    "quantization": {"bits": 4}, "num_hidden_layers": 10, "num_attention_heads": 4,
    "num_key_value_heads": 4, "head_dim": 256}"#;

/// The start of a GGUF file, which is also a complete one
pub fn header(numbers: &[(&str, u32)]) -> Vec<u8> {
    let mut bytes = gguf_header("test", numbers, None);
    // Room for the tensors, also in a file without a size.
    bytes.resize(bytes.len() + 41 * 32 + 32, 0);
    bytes
}

/// A model with 41 layers, of which every fourth has a cache. `numbers` replace the usual values. With
/// `table`, the file only has a lookup table with this many bytes.
pub fn gguf_header(architecture: &str, numbers: &[(&str, u32)], table: Option<u64>) -> Vec<u8> {
    let layer = |index| (format!("blk.{index}.weight"), 8);
    let tensors: Vec<(String, u64)> = match table {
        Some(bytes) => vec![("per_layer_token_embd.weight".to_owned(), bytes / 4)],
        None => (0..41).map(layer).collect(),
    };
    let text = |text: &str| [&(text.len() as u64).to_le_bytes(), text.as_bytes()].concat();
    let defaults = [
        ("block_count", 41),
        ("context_length", 262_144),
        ("attention.head_count_kv", 2),
        ("attention.key_length", 256),
        ("attention.value_length", 256),
        ("full_attention_interval", 4),
    ];
    let defaults = defaults.map(|(key, value)| (format!("{architecture}.{key}"), value));
    let own = |key: &str| numbers.iter().any(|(other, _)| *other == key);
    let numbers: Vec<(String, u32)> = defaults
        .into_iter()
        .filter(|(key, _)| !own(key))
        .chain(numbers.iter().map(|&(key, value)| (key.to_owned(), value)))
        .collect();

    let mut bytes = b"GGUF".to_vec();
    bytes.extend(3_u32.to_le_bytes());
    bytes.extend((tensors.len() as u64).to_le_bytes());
    bytes.extend((numbers.len() as u64 + 1).to_le_bytes());
    bytes.extend(text("general.architecture"));
    bytes.extend(8_u32.to_le_bytes());
    bytes.extend(text(architecture));
    for (key, value) in numbers {
        bytes.extend(text(&key));
        bytes.extend(4_u32.to_le_bytes());
        bytes.extend(value.to_le_bytes());
    }
    let mut offset = 0_u64;
    for (name, count) in tensors {
        bytes.extend(text(&name));
        bytes.extend(1_u32.to_le_bytes());
        bytes.extend(count.to_le_bytes());
        bytes.extend(0_u32.to_le_bytes());
        bytes.extend(offset.to_le_bytes());
        offset += count * 4;
    }
    bytes
}

pub fn read(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap()
}
