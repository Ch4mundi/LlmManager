use std::sync::Mutex;

use super::*;
use crate::control::{InOllama, Others, Reason};
use crate::lm_studio::{Instance, State};
use crate::system::{Sample, Usage};

const MB: u64 = 1_000_000;

const FAST: Timing = Timing {
    poll: Duration::from_millis(5),
    patience: Duration::from_millis(100),
    settle: Duration::ZERO,
};

const SAFARI: &str =
    "/System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app/Contents/MacOS/Safari";
const PAGE: &str = "/System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.WebContent.xpc/Contents/MacOS/com.apple.WebKit.WebContent";
const TERMINAL: &str = "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal";
const EDITOR: &str = "/Applications/Editor.app/Contents/MacOS/editor";
const LM_STUDIO_APP: &str = "/Applications/LM Studio.app/Contents/MacOS/LM Studio";

impl Snapshot {
    /// This app runs in process 10, and launchd has started it.
    fn with_own() -> Self {
        let own = "/Applications/LlmManager.app/Contents/MacOS/llm-manager";
        let mut snapshot = Self {
            own: 10,
            ..Self::default()
        };
        snapshot.run(10, 1, own, 50).open(10, "LlmManager", true);
        snapshot
    }

    fn run(&mut self, pid: u32, parent: u32, path: &str, size: u64) -> &mut Self {
        self.parents.insert(pid, parent);
        self.processes.push(Process {
            pid,
            started: u64::from(pid) * 1000,
            responsible: Some(pid),
            path: path.into(),
            footprint: size * MB,
        });
        self
    }

    /// The last process works for another one.
    fn works_for(&mut self, pid: u32) -> &mut Self {
        self.processes.last_mut().unwrap().responsible = Some(pid);
        self
    }

    /// macOS knows the process as an app.
    fn open(&mut self, pid: u32, name: &str, is_in_dock: bool) -> &mut Self {
        let path = &self.process(pid).unwrap().path;
        let is_bundle = |path: &&Path| {
            let ending = path.extension().and_then(|ending| ending.to_str());
            matches!(ending, Some("app" | "appex"))
        };
        let bundle = path.ancestors().find(is_bundle).map(Path::to_owned);
        let id = match name {
            "Terminal" => "com.apple.Terminal".to_owned(),
            "LM Studio" => LM_STUDIO.to_owned(),
            _ => format!("test.{name}"),
        };
        self.apps.push(OpenApp {
            pid,
            id: bundle.is_some().then_some(id),
            bundle,
            name: Some(name.to_owned()),
            is_in_dock,
        });
        self
    }

    fn end(&mut self, pid: u32) {
        self.processes.retain(|process| process.pid != pid);
        self.parents.remove(&pid);
        self.apps.retain(|app| app.pid != pid);
    }

    /// Name, size in MB, and `*` for the ones that are proposed
    fn listed(&self, keep: &Keep) -> Vec<String> {
        let snapshot = self.clone();
        let programs = OpenPrograms::new(move || snapshot.clone(), |_| panic!(), FAST);
        let line = |program: Program| {
            let mark = if program.is_proposed { "*" } else { "" };
            format!("{} {}{mark}", program.name, program.footprint / MB)
        };
        programs.list(keep).into_iter().map(line).collect()
    }
}

#[test]
fn an_app_counts_with_everything_that_works_for_it() {
    let mut mac = Snapshot::with_own();
    mac.run(20, 1, SAFARI, 200)
        .open(20, "Safari", true)
        // Started by launchd, like all pages
        .run(21, 1, PAGE, 900)
        .works_for(20)
        .run(22, 1, PAGE, 30)
        .works_for(10)
        .run(30, 1, EDITOR, 1000)
        .open(30, "Editor", true)
        .run(
            31,
            30,
            "/Applications/Editor.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper",
            300,
        )
        .open(31, "Helper", false)
        // A language server and a shell of the editor
        .run(32, 30, "/opt/homebrew/bin/node", 500)
        .run(33, 32, "/bin/zsh", 5);
    assert_eq!(
        mac.listed(&Keep::default()),
        ["Editor 1805*", "Safari 1100*"]
    );
}

#[test]
fn macos_and_this_app_are_never_in_the_list() {
    let mut mac = Snapshot::with_own();
    let finder = "/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder";
    let siri = "/System/Applications/Siri AI.app/Contents/MacOS/Siri AI";
    mac.run(20, 1, finder, 500)
        .open(20, "Finder", true)
        .run(21, 1, siri, 500)
        .open(21, "Siri AI", false)
        .run(22, 1, "/usr/libexec/duetexpertd", 500)
        .run(23, 1, "/usr/bin/osascript", 500)
        .run(
            24,
            1,
            "/Library/Developer/CommandLineTools/usr/bin/git",
            500,
        )
        // Parts of this app
        .run(25, 1, PAGE, 500)
        .works_for(10)
        .run(26, 10, "/opt/homebrew/bin/tool", 500);
    assert_eq!(mac.listed(&Keep::default()), [""; 0]);
}

#[test]
fn a_terminal_has_the_commands_that_end_with_it() {
    let mut mac = Snapshot::with_own();
    mac.run(20, 1, TERMINAL, 50).open(20, "Terminal", true);
    // `login` belongs to root, so only its parent is known.
    mac.parents.insert(21, 20);
    mac.run(22, 21, "/bin/zsh", 5)
        .run(23, 22, "/opt/homebrew/bin/agent", 300)
        // Was started there too, but goes on without the terminal.
        .run(24, 1, "/opt/homebrew/bin/service", 200)
        .works_for(20)
        // An app of its own
        .run(25, 22, EDITOR, 100)
        .open(25, "Editor", true);
    assert_eq!(
        mac.listed(&Keep::default()),
        ["Terminal 355", "Editor 100*", "service 200"]
    );

    // With `cargo run`, this app would end together with its terminal.
    mac.run(26, 22, "/Users/me/target/debug/llm-manager", 60)
        .open(26, "llm-manager", true)
        .own = 26;
    let listed = mac.listed(&Keep::default());
    assert_eq!(listed, ["Editor 100*", "LlmManager 50*", "service 200"]);
}

#[test]
fn programs_in_the_background_are_listed_but_not_proposed() {
    let mut mac = Snapshot::with_own();
    let sync = "/Applications/Cloud.app/Contents/Cloud Sync.app/Contents/MacOS/Cloud Sync";
    let widget = "/Applications/Chat.app/Contents/PlugIns/Widget.appex/Contents/MacOS/Widget";
    mac.run(20, 1, sync, 90)
        .open(20, "Cloud Sync", false)
        .run(21, 1, widget, 70)
        .open(21, "Widget", false)
        // The same program twice, and a wrapper that is a part of macOS
        .run(30, 1, "/usr/bin/osascript", 10)
        .run(31, 30, "/Users/me/tools/python3", 20)
        .run(32, 31, "/Users/me/tools/python3", 400)
        .run(33, 1, "/Users/me/tools/python3", 100)
        .run(34, 1, "/opt/homebrew/bin/small", 49)
        .run(35, 1, "/usr/local/bin/own", 51);
    assert_eq!(
        mac.listed(&Keep::default()),
        ["python3 520", "Cloud 90", "Chat 70", "own 51"]
    );
    let programs = mac.programs(&Keep::default());
    let python = programs.iter().find(|program| program.name == "python3");
    let path = python.unwrap().path.as_deref();
    assert_eq!(path, Some(Path::new("/Users/me/tools/python3")));
    let targets = |name: &str| -> Vec<(u32, bool)> {
        let program = programs.iter().find(|program| program.name == name);
        let targets = program.unwrap().targets.iter();
        targets.map(|target| (target.pid, target.by_menu)).collect()
    };
    assert_eq!(targets("python3"), [(31, false), (32, false), (33, false)]);
    assert_eq!(targets("Cloud"), [(20, true)]);
    // Nobody could click on "Quit" in an extension.
    assert_eq!(targets("Chat"), [(21, false)]);
}

fn instance() -> Instance {
    Instance {
        identifier: None,
        context: None,
        key: None,
        display_name: None,
        publisher: None,
        size_bytes: None,
        format: None,
        is_embedding: false,
    }
}

fn status(lm_studio: State, ollama: Option<Vec<InOllama>>) -> Status {
    Status {
        llama: Err(Reason::NoAgent.into()),
        splash: Err(Reason::NoAgent.into()),
        others: Others { lm_studio, ollama },
    }
}

#[test]
fn a_loaded_model_keeps_its_program() {
    let mut mac = Snapshot::with_own();
    mac.run(20, 1, LM_STUDIO_APP, 400)
        .open(20, "LM Studio", false)
        .run(21, 20, "/Users/me/.lmstudio/.internal/utils/node", 9000)
        .run(30, 1, "/Applications/Ollama.app/Contents/MacOS/Ollama", 60)
        .open(30, "Ollama", false)
        .run(
            31,
            30,
            "/Applications/Ollama.app/Contents/Resources/ollama",
            5000,
        )
        .run(40, 1, "/opt/homebrew/bin/llama-server", 800)
        .run(41, 1, "/opt/homebrew/Cellar/splash/1/bin/splash", 800)
        .run(42, 1, "/opt/other-server", 800);
    let running = |loaded| State::Running {
        loaded,
        keys: Vec::new(),
    };
    let listed = |status: &Status, is_busy| mac.listed(&Keep::new(status, is_busy));

    let nothing = status(running(Vec::new()), Some(Vec::new()));
    let free = ["LM Studio 9400*", "Ollama 5060", "other-server 800"];
    assert_eq!(listed(&nothing, false), free);
    assert_eq!(
        listed(&status(State::Closed, Some(Vec::new())), false),
        free
    );
    // The app may be opening LM Studio at this moment.
    assert_eq!(listed(&nothing, true), free[1..]);

    let in_ollama = InOllama {
        name: "a".to_owned(),
        size_bytes: None,
        is_embedding: false,
    };
    for (lm_studio, ollama) in [
        (running(vec![instance()]), Some(vec![in_ollama])),
        // Nobody knows.
        (State::Silent, None),
        (State::Unclear, None),
    ] {
        assert_eq!(listed(&status(lm_studio, ollama), false), free[2..]);
    }

    let keep = Keep {
        pids: vec![42],
        ..Keep::default()
    };
    assert_eq!(mac.listed(&keep), free[..2]);

    // A server that somebody has started in a terminal
    let mut mac = Snapshot::with_own();
    mac.run(20, 1, TERMINAL, 50).open(20, "Terminal", true).run(
        21,
        20,
        "/opt/homebrew/bin/llama-server",
        800,
    );
    assert_eq!(mac.listed(&Keep::default()), [""; 0]);
}

/// A Mac whose programs really end, except for those in `stubborn`
struct Trial {
    mac: Arc<Mutex<Snapshot>>,
    asked: Arc<Mutex<Vec<Request>>>,
    programs: OpenPrograms,
}

impl Trial {
    fn new(mac: &Snapshot, stubborn: &'static [u32], comes_back: &'static [u32]) -> Self {
        let mac = Arc::new(Mutex::new(mac.clone()));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let look = {
            let mac = Arc::clone(&mac);
            move || mac.lock().unwrap().clone()
        };
        let ask = {
            let (mac, asked) = (Arc::clone(&mac), Arc::clone(&asked));
            move |request| {
                asked.lock().unwrap().push(request);
                let (Request::Quit(pid) | Request::Terminate(pid)) = request;
                let mut mac = mac.lock().unwrap();
                if comes_back.contains(&pid) {
                    let path = mac.process(pid).unwrap().path.clone();
                    mac.run(pid + 500, 1, path.to_str().unwrap(), 1);
                }
                if !stubborn.contains(&pid) {
                    mac.end(pid);
                }
                true
            }
        };
        Self {
            programs: OpenPrograms::new(look, ask, FAST),
            mac,
            asked,
        }
    }

    /// Closes everything that was in the list, and returns what was said about it on the way.
    fn close(&self, chosen: &[Program], keep: &Keep) -> (Closed, Vec<Vec<String>>) {
        let mac = Arc::clone(&self.mac);
        // Every process uses a part of it.
        let memory = Memory::new(move || Sample {
            usage: Some(Usage {
                free: 0,
                cached: 0,
                apps: mac.lock().unwrap().processes.len() as u64,
                wired: 0,
                compressed: 0,
            }),
            ..Sample::default()
        });
        let said = Mutex::new(Vec::new());
        let progress = |names| said.lock().unwrap().push(names);
        let closed = self.programs.close(chosen, keep, &memory, &progress);
        (closed, said.into_inner().unwrap())
    }

    fn asked(&self) -> Vec<Request> {
        self.asked.lock().unwrap().clone()
    }
}

/// An app in the Dock and a program in the background
fn two() -> Snapshot {
    let mut mac = Snapshot::with_own();
    mac.run(20, 1, EDITOR, 900)
        .open(20, "Editor", true)
        .run(30, 1, "/opt/homebrew/bin/agent", 300);
    mac
}

#[test]
fn programs_are_asked_to_end_and_never_forced() {
    let trial = Trial::new(&two(), &[], &[]);
    let list = trial.programs.list(&Keep::default());
    let (closed, said) = trial.close(&list, &Keep::default());
    assert_eq!(
        closed,
        Closed {
            closed: 2,
            still_open: Vec::new(),
            used: Some((3, 1)),
        }
    );
    assert_eq!(trial.asked(), [Request::Quit(20), Request::Terminate(30)]);
    assert_eq!(said, [vec!["Editor", "agent"], vec![]]);

    // It asks whether to save something. It is asked once, and then left alone.
    let trial = Trial::new(&two(), &[20], &[]);
    let (closed, said) = trial.close(&list, &Keep::default());
    assert_eq!((closed.closed, closed.used), (1, Some((3, 2))));
    assert_eq!(closed.still_open, ["Editor"]);
    assert_eq!(trial.asked().len(), 2);
    assert_eq!(said, [["Editor", "agent"].as_slice(), &["Editor"]]);

    let trial = Trial::new(&two(), &[20, 30], &[]);
    let (closed, _) = trial.close(&list, &Keep::default());
    assert_eq!((closed.closed, closed.used), (0, None));
    assert_eq!(closed.still_open, ["Editor", "agent"]);
}

#[test]
fn only_what_was_chosen_is_closed() {
    let trial = Trial::new(&two(), &[], &[]);
    let list = trial.programs.list(&Keep::default());
    let (closed, _) = trial.close(&list[1..], &Keep::default());
    assert_eq!(closed.closed, 1);
    assert_eq!(trial.asked(), [Request::Terminate(30)]);
    assert!(trial.mac.lock().unwrap().process(20).is_some());
}

#[test]
fn a_program_that_launchd_starts_again_is_not_closed() {
    let trial = Trial::new(&two(), &[], &[30]);
    let list = trial.programs.list(&Keep::default());
    let (closed, _) = trial.close(&list, &Keep::default());
    assert_eq!(closed.closed, 1);
    assert_eq!(closed.still_open, ["agent"]);
}

#[test]
fn what_has_changed_since_the_list_counts() {
    let mut mac = Snapshot::with_own();
    mac.run(20, 1, LM_STUDIO_APP, 400)
        .open(20, "LM Studio", true)
        .run(30, 1, "/opt/homebrew/bin/agent", 300);
    let trial = Trial::new(&mac, &[], &[]);
    let list = trial.programs.list(&Keep::default());
    {
        // The agent has ended, and another program has got its number.
        let mut mac = trial.mac.lock().unwrap();
        mac.end(30);
        mac.run(30, 1, "/opt/homebrew/bin/other", 300);
        mac.processes.last_mut().unwrap().started += 1;
    }
    // And a model has been loaded.
    let keep = Keep {
        lm_studio: true,
        ..Keep::default()
    };
    let (closed, _) = trial.close(&list, &keep);
    assert_eq!(trial.asked(), []);
    assert_eq!(closed.closed, 1);
    assert_eq!(closed.still_open, ["LM Studio"]);
}

/// Only looks.
#[test]
fn the_programs_of_this_mac_can_be_listed() {
    let mac = Snapshot::of_this_mac();
    let own = mac.process(std::process::id()).unwrap();
    assert!(own.footprint > 0 && mac.parents.contains_key(&own.pid));
    let programs = OpenPrograms::of_this_mac().list(&Keep::default());
    let line = mac.line(own.pid);
    for program in programs {
        assert!(!program.targets.is_empty(), "{program:?}");
        let is_own = program.targets.iter().any(|t| line.contains(&t.pid));
        assert!(!is_own, "{program:?}");
    }
}
