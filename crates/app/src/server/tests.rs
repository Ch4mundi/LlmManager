//! The server in the window, without a window and without a real server.

use std::rc::Rc;
use std::time::Duration;

use dioxus::prelude::{ReadableExt, WritableExt};
use llm_core::control::{Cancel, Failure, Phase, Reason, Target};
use llm_core::i18n::{DE, EN, Language, Texts};
use llm_core::llama_server::{State, Status};
use llm_core::memory::{Estimate, MemoryLimit};
use llm_core::overview::Overview;
use llm_core::registry::{Entry, Registry, Runner};
use llm_core::scan::scan;

use self::fake_launchd::{FakeLaunchd, Run, World};
use self::lm_studio::question;
use super::question::Consent;
use super::{Action, Problem, Seen, ServerState, Task, Wish, clock};
use crate::menu::Action as Click;
use crate::state::Screen;
use crate::testing::{GB, Programs, TestApp, TestHome, home_with_entries, shows, text_of};
use crate::window::Order;

// The tests of llm-core use all of it.
mod edit;
#[allow(dead_code)]
#[path = "../../../core/tests/support/fake_chat.rs"]
pub mod fake_chat;
#[allow(dead_code)]
#[path = "../../../core/tests/support/fake_launchd.rs"]
pub mod fake_launchd;
#[allow(dead_code)]
#[path = "../../../core/tests/support/fake_lm_studio.rs"]
pub mod fake_lm_studio;
#[allow(dead_code)]
#[path = "../../../core/tests/support/fake_ollama.rs"]
pub mod fake_ollama;
#[allow(dead_code)]
#[path = "../../../core/tests/support/fake_splash.rs"]
pub mod fake_splash;
pub mod lm_studio;
mod memory;
mod menu_bar;
pub mod splash;
pub mod window;

pub const SMALL: &str = "lmstudio:unsloth/Qwen3.5-9B-GGUF/Qwen3.5-9B-Q4_K_M.gguf";
pub const TIGHT: &str = "lmstudio:unsloth/Qwen3.8-27B-GGUF/Qwen3.8-27B-Q4_K_XL.gguf";
const HUGE: &str = "lmstudio:unsloth/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B-Q4_K_M.gguf";
const NO_ENTRY: &str = "lmstudio:a/Mistral-7B-GGUF/Mistral-7B-Q8_0.gguf";
pub const MLX: &str = "lmstudio:community/gemma-4-26B-A4B-it-QAT-MLX-4bit";

pub const LANGUAGES: [(Language, &Texts); 2] = [(Language::German, &DE), (Language::English, &EN)];

fn with_fixed_limit(app: &mut TestApp) {
    let overview = Overview {
        scan: scan(&app.paths),
        limit: Ok(MemoryLimit::new(20_480, 24 << 30)),
        free_bytes: Ok(312 * GB),
    };
    app.change_models(|mut models| models.overview.set(Some(overview)));
}

/// The app without any server. The tests set what it has seen.
pub fn start(home: &TestHome, language: Language) -> TestApp {
    let mut app = TestApp::start(&home.paths, language);
    app.settle();
    // From now on, only the test changes the state. A look on opening the window would find that
    // no program is there.
    app.change_server(|mut server| server.wake.set(Rc::default()));
    with_fixed_limit(&mut app);
    app
}

pub fn seen(state: State, key: &str) -> Option<Seen> {
    let pid = match state {
        State::Stopped | State::Crashed | State::Failed(_) | State::Other => None,
        _ => Some(4_000_001),
    };
    let status = Status {
        state,
        pid,
        key: Some(key.to_owned()),
        file: None,
    };
    Some(Seen::new(Ok(status), None))
}

pub fn ready(alias: &str) -> State {
    State::Ready {
        alias: alias.to_owned(),
    }
}

pub fn entry(home: &TestHome, key: &str) -> Entry {
    let registry = Registry::load(&home.paths).unwrap().unwrap();
    registry.get(key).unwrap().clone()
}

fn starting(home: &TestHome, key: &str, phase: Phase) -> Option<Action> {
    let loading_since = (phase == Phase::Loading).then(std::time::Instant::now);
    Some(Action::Start {
        entry: entry(home, key),
        phase: Some(phase),
        loading_since,
        cancel: Cancel::default(),
    })
}

/// launchd refuses to start the server for another 24 seconds.
fn waiting(home: &TestHome, key: &str) -> Option<Action> {
    let until = std::time::Instant::now() + Duration::from_secs(24);
    let mut action = starting(home, key, Phase::Waiting { until });
    if let Some(Action::Start { loading_since, .. }) = &mut action {
        *loading_since = Some(until);
    }
    action
}

/// Visible text of the parts of the window
struct Parts {
    /// The words and buttons of the server
    sidebar: String,
    /// Context and time of a running model
    runs: String,
    memory: String,
    /// What VoiceOver reads when the state changes
    announced: String,
    controls: String,
    list: String,
}

/// Without the button for a test and its hint, which have tests of their own
fn without_test(html: &str) -> String {
    let mut html = html.to_owned();
    for (class, tag) in [("button test-button", "button"), ("hint about-test", "p")] {
        let (start, end) = (format!("<{tag}"), format!("</{tag}>"));
        while let Some(at) = html.find(&format!(r#"class="{class}""#)) {
            let from = html[..at].rfind(&start).unwrap();
            let to = at + html[at..].find(&end).unwrap() + end.len();
            html.replace_range(from..to, "");
        }
    }
    html
}

fn parts(html: &str) -> Parts {
    let html = &without_test(html)[..];
    let (html, runs) = match html.split_once(r#"<div class="runs">"#) {
        Some((before, rest)) => {
            let (runs, after) = rest.split_once("</div>").unwrap();
            (&format!("{before}{after}")[..], text_of(runs))
        }
        None => (html, String::new()),
    };
    let between = |start: &str, end: &str| {
        let (_, rest) = html.split_once(start).unwrap_or_default();
        // The tag that contains `end` may be cut off, but not the one with `start`.
        let content = rest.split_once('>').unwrap_or_default().1;
        let content = content
            .split_once(end)
            .map_or(content, |(content, _)| content);
        text_of(&format!(">{content}"))
    };
    Parts {
        sidebar: between(r#"<section class="server""#, "</section>"),
        runs,
        memory: between(r#"<section class="memory""#, "</section>"),
        announced: between(r#"<section class="server""#, "</div>"),
        controls: between(r#"<div class="control""#, r#"class="details-body""#),
        list: between(r#"class="rows""#, "<section"),
    }
}

#[test]
fn every_state_has_its_words_and_buttons() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(SMALL));
        let mut show = |state: Option<Seen>, action: Option<Action>| {
            let html = app.change_server(|mut server| {
                server.seen.set(state);
                server.action.set(action);
            });
            (parts(&html), html)
        };
        let loading = State::Loading {
            running_for: Some(Duration::from_secs(75)),
        };

        let (parts, _) = show(seen(State::Stopped, "qwen3.5"), None);
        let server = texts.server;
        assert_eq!(parts.sidebar, format!("{server} {}", texts.server_stopped));
        assert_eq!(parts.controls, texts.start);

        // Started in the terminal: it can be stopped, but not cancelled.
        let (parts, html) = show(seen(loading.clone(), "qwen3.5"), None);
        let word = texts.server_loading;
        let expected = format!("{server} {word} qwen3.5 1:15 {}", texts.stop);
        assert_eq!(parts.sidebar, expected);
        assert_eq!(parts.controls, format!("{word} 1:15 {}", texts.stop));
        assert_eq!(parts.announced, format!("{server} {word} qwen3.5"));
        assert!(parts.list.contains(&format!("Qwen3.5-9B {word} LM Studio")));
        assert!(!html.contains('%') || !parts.controls.contains('%'));

        let running = texts.server_running;
        let (parts, html) = show(seen(ready("qwen3.5-9b"), "qwen3.5"), None);
        let expected = format!("{server} {running} qwen3.5 {}", texts.stop);
        assert_eq!(parts.sidebar, expected);
        assert_eq!(parts.controls, format!("{running} {}", texts.stop));
        assert!(parts.list.contains(&format!("Qwen3.5-9B {running}")));
        // What VoiceOver reads for the row and for the button
        let row = format!(r#"aria-label="Qwen3.5-9B, {running}, LM Studio"#);
        assert!(html.contains(&row));
        let stop = (texts.stop_key)("qwen3.5");
        assert!(html.contains(&format!(r#"aria-label="{stop}""#)));

        // Another model
        let (parts, _) = show(seen(ready("qwen4-35b-a3b"), "qwen4"), None);
        assert_eq!(parts.controls, texts.switch);
        assert!(parts.list.contains(&format!("Qwen4-35B-A3B {running}")));
        assert!(!parts.list.contains(&format!("Qwen3.5-9B {running}")));
        // No entry has this alias.
        let (parts, _) = show(seen(ready("something"), "qwen4"), None);
        assert!(parts.sidebar.contains(&format!("{running} something")));
        assert!(!parts.list.contains(running));

        for (state, word) in [
            (State::Silent, texts.server_silent),
            (State::Crashed, texts.server_crashed),
        ] {
            let (parts, _) = show(seen(state, "qwen3.5"), None);
            let expected = format!("{server} {word} qwen3.5 {}", texts.stop);
            assert_eq!(parts.sidebar, expected);
        }

        // Never a button that stops the program of somebody else
        let (parts, html) = show(seen(State::Other, "qwen3.5"), None);
        assert_eq!(
            parts.sidebar,
            format!("{server} {}", (texts.server_other)(1))
        );
        let hint = (texts.why_port_in_use)(1);
        assert_eq!(parts.controls, format!("{} {hint}", texts.start));
        assert!(html.contains("disabled"));

        // The app itself is busy.
        let old = || seen(ready("qwen4-35b-a3b"), "qwen4");
        let (parts, _) = show(old(), starting(&home, "qwen3.5", Phase::StoppingOther));
        let word = texts.server_switching;
        let expected = format!("{server} {word} qwen3.5 {}", texts.cancel);
        assert_eq!(parts.sidebar, expected);
        assert_eq!(parts.controls, format!("{word} {}", texts.cancel));
        let (parts, _) = show(old(), waiting(&home, "qwen3.5"));
        let expected = format!("{word} 0:24 {} {}", texts.cancel, texts.waiting_hint);
        assert_eq!(parts.controls, expected);
        let (parts, _) = show(old(), starting(&home, "qwen3.5", Phase::Loading));
        let word = texts.server_loading;
        assert_eq!(parts.controls, format!("{word} 0:00 {}", texts.cancel));
        let (parts, _) = show(old(), starting(&home, "qwen3.5", Phase::CleaningUp));
        assert_eq!(parts.controls, texts.server_stopping);
        let (parts, _) = show(old(), Some(Action::Stop(Target::LlamaServer)));
        let word = texts.server_stopping;
        assert_eq!(parts.sidebar, format!("{server} {word} qwen4"));
        let (parts, html) = show(old(), starting(&home, "qwen4", Phase::Loading));
        let hint = (texts.other_is_busy)("qwen4");
        assert_eq!(parts.controls, format!("{} {hint}", texts.switch));
        assert!(html.contains("disabled"));
        let (parts, _) = show(old(), {
            let action = starting(&home, "qwen3.5", Phase::Loading);
            if let Some(Action::Start { cancel, .. }) = &action {
                cancel.cancel();
            }
            action
        });
        assert_eq!(parts.controls, texts.server_cancelling);

        // Neither the state nor the service is known.
        let (parts, _) = show(None, None);
        let word = texts.server_checking;
        assert_eq!(parts.sidebar, format!("{server} {word}"));
        let failure = Failure::from(Reason::NoAgent);
        let unknown = Seen::new(Err(failure), None);
        let (parts, html) = show(Some(unknown), None);
        let word = texts.server_unknown;
        let expected = format!("{server} {word} {}", texts.why_no_agent);
        assert_eq!(parts.sidebar, expected);
        assert!(html.contains("disabled"));
    }
}

#[test]
fn a_failure_explains_itself_until_it_is_closed() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let failure = Failure {
            reason: Reason::OutOfMemory,
            log: vec!["first line".to_owned(), "<last> line".to_owned()],
        };
        let html = app.change_server(|mut server| {
            server.seen.set(seen(State::Stopped, "qwen4"));
            server.problem.set(Some(Problem {
                task: Task::Start(Some("qwen4".to_owned())),
                failure,
            }));
        });
        let text = text_of(&html);
        let title = (texts.start_failed)("qwen4");
        assert!(text.contains(&format!("{title} {}", texts.why_out_of_memory)));
        // Folded, and never taken for HTML
        assert!(html.contains("<details>") && text.contains(texts.last_log_lines));
        assert!(html.contains("first line\n&#60;last&#62; line"), "{html}");
        assert!(!html.contains("<last>"));
        let failed = format!("{} qwen4", texts.server_failed);
        // On this screen, the message is already visible.
        assert!(parts(&html).sidebar.ends_with(&failed));
        let html = app.change(|mut state| state.screen.set(Screen::Tests));
        let sidebar = parts(&html).sidebar;
        assert!(sidebar.ends_with(&format!("{failed} {}", texts.show)));

        app.change(|mut state| state.screen.set(Screen::Models));
        let html = app.change_server(|mut server| server.problem.set(None));
        assert!(!text_of(&html).contains(&title));
        assert!(parts(&html).sidebar.ends_with(texts.server_stopped));
    }
}

#[test]
fn every_reason_has_a_text_in_both_languages() {
    let home = home_with_entries();
    let file = || home.paths.lmstudio_models.join("a.gguf");
    let reasons = [
        Reason::NoAgent,
        Reason::AgentNotLoaded,
        Reason::System("x".into()),
        Reason::Busy,
        Reason::NotLlamaCpp,
        Reason::FileMissing(file()),
        Reason::FileDamaged,
        Reason::ListUnreadable("x".into()),
        Reason::NotInZshList,
        Reason::ListDiffers(vec!["LLM_CTX", "LLM_EXTRA"]),
        Reason::OtherStateFile(file()),
        Reason::NotSelected("x".into()),
        Reason::PortInUse,
        Reason::OutOfMemory,
        Reason::UnknownFlag("--x".into()),
        Reason::BadFlag {
            flag: "--x".into(),
            message: "y".into(),
        },
        Reason::UnknownArchitecture("x".into()),
        Reason::NotLoaded,
        Reason::Crashed,
        Reason::Ended,
        Reason::TimedOut,
        Reason::WrongModel("x".into()),
        Reason::NotStopped,
        Reason::LmsMissing(file()),
        Reason::LmStudioNotStarted,
        Reason::LmStudioUnclear,
        Reason::UnknownToLmStudio("x".into()),
        Reason::LmStudioFailed,
        Reason::SmallerContext {
            wanted: 65_536,
            found: 8192,
        },
        Reason::NotUnloaded,
    ];
    let text = |reason: &Reason, language| super::reason_text(reason, language, &home.paths, 8080);
    for reason in &reasons {
        let languages = [Language::German, Language::English];
        let [german, english] = languages.map(|language| text(reason, language));
        assert_ne!(german, english);
        for text in [german, english] {
            // What happened and what helps
            assert!(text.ends_with('.') && text.len() > 30, "{text}");
        }
    }
    let differs = text(&reasons[9], Language::English);
    assert!(differs.contains("(LLM_CTX, LLM_EXTRA)"), "{differs}");
    let missing = text(&reasons[5], Language::German);
    assert!(missing.contains("~/.lmstudio/models/a.gguf"), "{missing}");
}

#[test]
fn models_without_a_button_say_why() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let mut controls = |id: &str| {
            let html = app.change_models(|models| models.select(id));
            parts(&html).controls
        };
        assert_eq!(controls(NO_ENTRY), texts.gguf_without_entry);
        // LM Studio does not run.
        assert_eq!(controls(MLX), texts.name_comes_later);
    }
}

#[test]
fn one_button_for_each_entry() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    app.change_models(|models| models.select(TIGHT));
    let mut show = |state: State, key: &str| {
        let html = app.change_server(|mut server| server.seen.set(seen(state, key)));
        parts(&html).controls
    };
    let controls = show(State::Stopped, "qwen3.8");
    assert_eq!(controls, "Start qwen3.8 Start qwen3.8-mtp");
    // Both have the same alias, so the selected key decides.
    let controls = show(ready("qwen3.8-27b"), "qwen3.8-mtp");
    assert_eq!(controls, "Running qwen3.8-mtp Stop Switch to qwen3.8");
    let controls = show(ready("qwen3.8-27b"), "qwen3.8");
    assert_eq!(controls, "Running qwen3.8 Stop Switch to qwen3.8-mtp");
    let controls = show(ready("qwen3.5-9b"), "qwen3.5");
    assert_eq!(controls, "Switch to qwen3.8 Switch to qwen3.8-mtp");
    // The verdict "Tight" does not ask, it only informs while the model loads.
    let html = app.change_server(|mut server| {
        server
            .action
            .set(starting(&home, "qwen3.8", Phase::Loading));
    });
    let controls = parts(&html).controls;
    assert!(controls.contains(EN.tight_hint), "{controls}");
}

#[test]
fn the_context_of_the_calculation_is_not_the_one_that_starts() {
    let home = home_with_entries();
    let mut app = start(&home, Language::German);
    app.change_models(|models| models.select(SMALL));
    app.change_server(|mut server| server.seen.set(seen(State::Stopped, "qwen3.5")));
    let html = app.change_models(|models| {
        models.change_selection(|selection| selection.context = 131_072);
    });
    let controls = parts(&html).controls;
    assert_eq!(
        controls,
        format!("Starten {}", (DE.starts_with_context)("64K"))
    );
}

/// The app with a server that does what a test wants
pub struct Mac {
    pub app: TestApp,
    pub fake: FakeLaunchd,
    pub home: TestHome,
}

impl Mac {
    pub fn new(language: Language) -> Self {
        Self::with_programs(language, Programs::default())
    }

    pub fn with_hugging_face(language: Language, hugging_face: String) -> Self {
        let programs = Programs {
            hugging_face,
            ..Programs::default()
        };
        Self::with_programs(language, programs)
    }

    /// Only llama-server is replaced in `programs`.
    pub fn with_programs(language: Language, programs: Programs) -> Self {
        Self::in_home(home_with_entries(), language, programs)
    }

    pub fn in_home(home: TestHome, language: Language, programs: Programs) -> Self {
        let paths = &home.paths;
        let fake = FakeLaunchd::install(
            &paths.home,
            &paths.llama_serve(),
            &paths.launch_agents,
            &paths.selected_file(),
        );
        fake.world().aliases = [
            ("qwen3.5", "qwen3.5-9b"),
            ("qwen3.8", "qwen3.8-27b"),
            ("qwen3.8-mtp", "qwen3.8-27b"),
            ("qwen4", "qwen4-35b-a3b"),
        ]
        .map(|(key, alias)| (key.to_owned(), alias.to_owned()))
        .into();
        let entries = Registry::load(paths).unwrap().unwrap().entries.into_iter();
        let files = entries.filter_map(|entry| match entry.runner {
            Runner::LlamaCpp { file } | Runner::Splash { file } => Some((entry.key, file)),
            Runner::LmStudio { .. } => None,
        });
        fake.world().files = files.collect();
        let interval = Duration::from_millis(20);
        let programs = Programs {
            launchctl: fake.launchctl.clone(),
            llama_port: fake.port,
            ..programs
        };
        let mut app = TestApp::with_programs(paths, language, programs, interval);
        app.settle();
        with_fixed_limit(&mut app);
        Self { app, fake, home }
    }

    pub fn start(&mut self, key: &str) -> String {
        let entry = self.app.entry(key);
        self.app.change_server(|server| server.start(entry))
    }

    pub fn wait_for_sidebar(&mut self, expected: &str) -> String {
        self.app
            .wait_for(|html| parts(html).sidebar.contains(expected))
    }

    pub fn wait_for_question(&mut self) -> String {
        let html = self.app.wait_for(|html| question(html).is_some());
        question(&html).unwrap()
    }
}

/// `qwen4` needs more than the GPU may use.
fn too_big(home: &TestHome) -> Wish {
    Wish {
        entry: entry(home, "qwen4"),
        need: Estimate::about(24_800_000_000),
        too_big: Some(MemoryLimit::new(20_480, 24 << 30)),
    }
}

#[test]
fn start_switch_and_stop_with_clicks() {
    let mut mac = Mac::new(Language::German);
    mac.wait_for_sidebar("Gestoppt");
    let html = mac.app.change_models(|models| models.select(SMALL));
    assert_eq!(parts(&html).controls, "Starten");
    let html = mac.app.click("Starten");
    assert!(parts(&html).controls.starts_with("Wird geladen"), "{html}");
    mac.wait_for_sidebar("Läuft qwen3.5 Stoppen");

    // The close button does not end anything.
    mac.app.change_models(|models| models.close_details());
    let html = mac.start("qwen3.8-mtp");
    assert!(parts(&html).sidebar.contains("qwen3.8-mtp"));
    // Closed details do not end the start, and the list shows it.
    let html = mac.wait_for_sidebar("Läuft qwen3.8-mtp Stoppen");
    assert!(parts(&html).list.contains("Qwen3.8-27B Läuft"));

    let html = mac
        .app
        .change_server(|server| server.stop(Target::LlamaServer));
    assert!(parts(&html).sidebar.contains("Wird gestoppt"));
    mac.wait_for_sidebar("Gestoppt");
    let calls = mac.fake.world().calls.clone();
    let (start, stop) = ("kickstart", "kill SIGTERM");
    assert_eq!(calls, [start, stop, start, stop]);
}

#[test]
fn a_double_click_starts_only_once() {
    let mut mac = Mac::new(Language::English);
    mac.fake.world().run = Run::Never;
    let entry = mac.app.entry("qwen3.5");
    let other = mac.app.entry("qwen3.8");
    mac.app.change_server(|server| {
        server.start(entry.clone());
        server.start(entry);
        server.start(other);
        server.stop(Target::LlamaServer);
    });
    mac.app.wait_for(|_| mac.fake.world().pid.is_some());
    mac.app.change_server(ServerState::cancel);
    let html = mac.wait_for_sidebar("Stopped");
    // A cancelled start is no error.
    assert!(!html.contains(r#"class="notice""#));
    assert_eq!(mac.fake.world().starts, 1);
    assert_eq!(mac.fake.world().calls, ["kickstart", "kill SIGTERM"]);
}

#[test]
fn quitting_does_not_stop_the_model() {
    let mut mac = Mac::new(Language::English);
    mac.start("qwen3.5");
    mac.wait_for_sidebar("Running qwen3.5");
    let Mac { fake, app, home } = mac;
    drop(app);
    assert!(fake.world().is_ready());
    assert_eq!(fake.world().calls, ["kickstart"]);
    drop(home);
}

#[test]
fn a_failed_start_shows_the_reason_and_the_log() {
    let mut mac = Mac::new(Language::English);
    mac.fake.world().run = Run::Exits(1, "error: invalid argument: --nope\n");
    mac.start("qwen3.5");
    let html = mac.wait_for_sidebar("Start failed qwen3.5");
    let text = text_of(&html);
    let reason = (EN.why_unknown_flag)("--nope");
    assert!(text.contains(&format!("qwen3.5 was not started. {reason}")));
    assert!(text.contains("Modell: qwen3.5 (qwen3.5-9b), ctx=65536 error: invalid argument"));

    // Closing it is enough: the next looks do not bring it back.
    mac.app.change_server(|mut server| server.problem.set(None));
    let html = mac.wait_for_sidebar("Stopped");
    assert!(!text_of(&html).contains("was not started"));
    let looks = mac.app.html();
    std::thread::sleep(Duration::from_millis(60));
    mac.app.wait_for(|_| true);
    assert_eq!(mac.app.html(), looks);

    // The next start that works needs no message.
    mac.fake.world().run = Run::Loads(1);
    mac.start("qwen3.5");
    mac.wait_for_sidebar("Running qwen3.5");
}

#[test]
fn a_difference_to_the_zsh_list_is_explained() {
    let mut mac = Mac::new(Language::German);
    let list = std::fs::read_to_string(mac.home.paths.zsh_list()).unwrap();
    let changed = format!("{list}LLM_CTX[qwen3.5]=8192\n");
    std::fs::write(mac.home.paths.zsh_list(), changed).unwrap();
    mac.start("qwen3.5");
    let html = mac.wait_for_sidebar("Start fehlgeschlagen");
    assert!(text_of(&html).contains(&(DE.why_list_differs)("LLM_CTX")));
    assert!(mac.fake.world().calls.is_empty());
}

#[test]
fn changes_from_the_terminal_appear() {
    let mut mac = Mac::new(Language::English);
    mac.wait_for_sidebar("Stopped");
    mac.fake
        .outside(|world: &mut World| world.llm_start("qwen4"));
    mac.wait_for_sidebar("Running qwen4 Stop");
    mac.fake.outside(World::llm_stop);
    mac.wait_for_sidebar("Stopped");

    // Also an error, with the reason from the log
    mac.fake.outside(|world| {
        world.run = Run::Exits(1, "x: couldn't bind HTTP server socket, hostname: a\n");
        world.llm_start("qwen3.8");
    });
    let html = mac.wait_for_sidebar("Start failed qwen3.8");
    assert!(shows(&html, "qwen3.8 was not started."));
    assert!(text_of(&html).contains("Another program uses port"));
    mac.fake.outside(|world| {
        world.run = Run::Loads(0);
        world.llm_start("qwen3.8");
    });
    let html = mac.wait_for_sidebar("Running qwen3.8");
    assert!(!text_of(&html).contains("was not started"));
    let _other = {
        mac.fake.outside(World::llm_stop);
        mac.fake.other_program()
    };
    mac.wait_for_sidebar("is in use");
    // The app only looked.
    let calls = mac.fake.world().calls.clone();
    assert!(calls.is_empty(), "{calls:?}");
}

#[test]
fn a_model_that_is_too_big_asks_first() {
    let mut mac = Mac::new(Language::English);
    mac.wait_for_sidebar("Stopped");
    mac.app.change_models(|models| models.select(HUGE));
    mac.app.click("Start");
    let asked = mac.wait_for_question();
    assert!(asked.starts_with("The model needs about 24."), "{asked}");
    assert!(asked.contains("but the GPU may only use 21.5 GB"));
    assert!(asked.ends_with("Start qwen4 anyway? Cancel Start anyway"));
    assert!(mac.fake.world().calls.is_empty());

    // Cancel, and ask again
    let html = mac.app.click("Cancel");
    assert_eq!(parts(&html).controls, "Start");
    assert_eq!(question(&html), None);
    mac.app.click("Start");
    mac.wait_for_question();
    mac.app.click("Start anyway");
    let html = mac.wait_for_sidebar("Running qwen4");
    assert_eq!(question(&html), None);
}

/// Opens a question about a model.
pub fn ask_something(mut server: ServerState) {
    let consent = Consent::Unload(lm_studio::instance(lm_studio::KEY, None));
    server.consent.set(Some(consent));
}

pub fn show_stopped(app: &mut TestApp) {
    app.change_server(|mut server| server.seen.set(seen(State::Stopped, "")));
}

/// Pages for people to look at, written by the preview test of the models.
pub fn preview(language: Language, write: impl Fn(&str, &str)) {
    let home = home_with_entries();
    let mut app = start(&home, language);
    let mut page = |name: &str, model: Option<&str>, state, action, problem| {
        app.change_models(|mut models| match model {
            Some(id) => models.select(id),
            None => models.selection.set(None),
        });
        let html = app.change_server(|mut server| {
            server.seen.set(state);
            server.action.set(action);
            server.problem.set(problem);
        });
        write(name, &html);
    };
    let stopped = || seen(State::Stopped, "qwen3.5");
    let running = || seen(ready("qwen3.5-9b"), "qwen3.5");
    let running_for = Some(Duration::from_secs(12));
    let loading = seen(State::Loading { running_for }, "qwen3.8");
    let failure = || Problem {
        task: Task::Start(Some("qwen3.8".to_owned())),
        failure: Failure {
            reason: Reason::UnknownFlag("--no-such-flag".to_owned()),
            log: vec![
                "Modell: qwen3.8 (qwen3.8-27b), ctx=65536".to_owned(),
                "error: invalid argument: --no-such-flag".to_owned(),
            ],
        },
    };

    page("20-stopped", Some(SMALL), stopped(), None, None);
    page("21-stopped-no-details", None, stopped(), None, None);
    page("22-two-entries", Some(TIGHT), stopped(), None, None);
    let own = starting(&home, "qwen3.8", Phase::Loading);
    page("23-loading", Some(TIGHT), stopped(), own, None);
    page("24-loading-from-terminal", Some(TIGHT), loading, None, None);
    page("25-ready", Some(SMALL), running(), None, None);
    page("26-ready-other-model", Some(TIGHT), running(), None, None);
    let own = starting(&home, "qwen3.8", Phase::StoppingOther);
    page("27-switching", Some(TIGHT), running(), own, None);
    let own = waiting(&home, "qwen3.8");
    page("27b-waiting", Some(TIGHT), stopped(), own, None);
    let own = Some(Action::Stop(Target::LlamaServer));
    page("28-stopping", Some(SMALL), running(), own, None);
    page("29-failed", Some(TIGHT), stopped(), None, Some(failure()));
    let other = seen(State::Other, "qwen3.5");
    page("31-other-program", Some(SMALL), other, None, None);
    page("33-no-entry", Some(NO_ENTRY), stopped(), None, None);
    page("34-mlx", Some(MLX), stopped(), None, None);

    // The log is folded at first.
    app.change_models(|models| models.select(TIGHT));
    let html = app.change_server(|mut server| server.problem.set(Some(failure())));
    let open = html.replacen("<details>", "<details open>", 1);
    write("30-failed-with-log", &open);
    app.change_server(|mut server| server.problem.set(None));
    app.change_models(|models| models.select(HUGE));
    let consent = Consent::Start(too_big(&home), Vec::new());
    let html = app.change_server(|mut server| server.consent.set(Some(consent)));
    write("32-too-big-question", &html);
    app.change_server(|mut server| server.consent.set(None));

    // The least space that can be left for the details
    let mut long = failure();
    long.failure.log = vec!["a line of the log that is a little longer".to_owned(); 30];
    let html = app.change_server(|mut server| server.problem.set(Some(long)));
    let open = html.replacen("<details>", "<details open>", 1);
    write("35-least-space", &open);

    lm_studio::preview(language, &write);
    edit::preview(language, &write);
    memory::preview(language, &write);
    window::preview(language, &write);
}

#[test]
fn elapsed_time() {
    assert_eq!(clock(0), "0:00");
    assert_eq!(clock(75), "1:15");
    assert_eq!(clock(3_661), "61:01");
}
