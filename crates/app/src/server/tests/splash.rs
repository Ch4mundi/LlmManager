//! Splash in the window and in the menu bar, without the real one.

use std::fs;

use dioxus::prelude::{ReadableExt, WritableExt};
use llm_core::draft::Input;
use llm_core::results::Results;
use llm_core::splash::{self, Holder, Problem as Missing};
use llm_core::trial::Program;

use super::fake_splash::{FakeSplash, Step};
use super::lm_studio::{connection, question};
use super::*;
use crate::menu_bar::Form;

use crate::server::SplashSeen;
use crate::server::tests::fake_chat::Dialect;
use crate::testing::gguf_header;
use crate::tests_state::tests::{FakeModel, is_testing};

/// In this home, [`HUGE`] is a model that Splash can run.
pub const QWEN4: &str = HUGE;
const DRAFT: &str = "incoai/Qwen4-35B-A3B-DFlash2";
const NAME: &str = "unsloth/Qwen4-35B-A3B-GGUF:Q4_K_M";

pub fn home() -> TestHome {
    let home = home_with_entries();
    let mut header = gguf_header("qwen4exp", &[], None);
    header.resize(header.len() + 41 * 32 + 32, 0);
    let file = QWEN4.strip_prefix("lmstudio:").unwrap();
    home.write(&format!(".lmstudio/models/{file}"), header, 17_214_963_808);
    home
}

fn add_program(home: &TestHome) {
    home.write("homebrew/bin/splash", "#!/bin/sh\n", 0);
}

fn add_draft(home: &TestHome) {
    let folder = format!(
        ".cache/huggingface/hub/models--{}",
        DRAFT.replace('/', "--")
    );
    home.write(&format!("{folder}/refs/main"), "c57d1b", 0);
    for file in ["config.json", "model.safetensors"] {
        home.write(&format!("{folder}/snapshots/c57d1b/{file}"), "{}", 0);
    }
}

pub fn complete_home() -> TestHome {
    let home = home();
    add_program(&home);
    add_draft(&home);
    home
}

/// The entry that the first start makes
pub fn add_entry(home: &TestHome, context: u64) {
    let mut registry = Registry::load(&home.paths).unwrap().unwrap();
    let file = registry.get("qwen4").unwrap().runner.file().unwrap();
    let taken = ["qwen4"];
    let entry = Entry::for_splash(file, "qwen4", context, &taken);
    assert_eq!(entry.key, "qwen4-splash");
    registry.entries.push(entry);
    registry.save(&home.paths).unwrap();
}

/// Splash of the app with the entry `qwen4-splash`
fn of_app(state: splash::State) -> SplashSeen {
    let pid = match state {
        splash::State::Stopped | splash::State::Failed(_) => None,
        _ => Some(4_000_002),
    };
    SplashSeen {
        status: Ok(splash::Status {
            state,
            pid,
            model: pid.map(|_| NAME.to_owned()),
            others: Vec::new(),
            others_loading: Vec::new(),
        }),
        started: pid.map(|_| ("qwen4-splash".to_owned(), true)),
        is_released: false,
        lacks: None,
        since: pid.map(|_| std::time::Instant::now() - Duration::from_secs(75)),
    }
}

fn of_terminal(model: &str, port: u16) -> SplashSeen {
    let mut seen = of_app(splash::State::Stopped);
    seen.status.as_mut().unwrap().others = vec![Holder {
        port,
        pid: Some(4_000_003),
        model: Some(model.to_owned()),
    }];
    seen
}

fn is_ready(context: u64) -> splash::State {
    splash::State::Ready {
        context: Some(context),
    }
}

fn show(app: &mut TestApp, splash: SplashSeen) -> String {
    app.change_server(|mut server| {
        server.seen.set(seen(State::Stopped, "qwen3.5"));
        server.splash.set(Some(splash));
    })
}

#[test]
fn what_is_missing_has_a_reason_and_a_command() {
    for (language, texts) in LANGUAGES {
        let start_with = texts.start_with;
        let buttons = format!("{} {}", start_with("llama.cpp"), start_with("Splash"));
        let home = home();
        let missing = [
            (
                Some(Missing::ProgramMissing(home.paths.splash.clone())),
                "brew install incoai/tap/splash",
            ),
            (
                Some(Missing::DraftMissing(DRAFT.to_owned())),
                "brew install hf &#38;&#38; hf download incoai/Qwen4-35B-A3B-DFlash2",
            ),
            (None, ""),
        ];
        for (problem, command) in missing {
            // The app finds out by itself.
            let mut app = start(&home, language);
            let html = app.change_models(|models| models.select(QWEN4));
            let html = match &problem {
                Some(_) => html,
                None => show(&mut app, of_app(splash::State::Stopped)),
            };
            let controls = parts(&html).controls;
            assert!(controls.starts_with(&buttons), "{controls}");
            let button = format!(">{}</button>", start_with("Splash"));
            let (before, _) = html.split_once(&button).unwrap();
            let (_, tag) = before.rsplit_once("<button").unwrap();
            assert_eq!(tag.contains("disabled"), problem.is_some(), "{tag}");
            let hint = (texts.first_start_in_splash)("64K");
            assert_eq!(controls.contains(&hint), problem.is_none());
            match &problem {
                Some(problem) => {
                    assert!(controls.contains(&(texts.why_splash)(problem)));
                    assert!(html.contains(&format!("<code>{command}</code>")), "{html}");
                }
                None => assert!(!html.contains("brew install")),
            }
            match problem {
                Some(Missing::ProgramMissing(_)) => add_program(&home),
                Some(_) => add_draft(&home),
                None => {}
            }
        }
    }
}

#[test]
fn only_models_for_splash_have_the_button() {
    let home = complete_home();
    for (language, _) in LANGUAGES {
        let mut app = start(&home, language);
        show(&mut app, of_app(splash::State::Stopped));
        for model in [SMALL, TIGHT, NO_ENTRY, MLX] {
            let html = app.change_models(|models| models.select(model));
            assert!(!text_of(&html).contains("Splash"), "{model}");
        }
    }
}

/// A model that has never been in the list: Splash can start it, llama.cpp needs an entry.
#[test]
fn a_model_without_an_entry() {
    let home = complete_home();
    let mut registry = Registry::load(&home.paths).unwrap().unwrap();
    registry.entries.retain(|entry| entry.key != "qwen4");
    registry.save(&home.paths).unwrap();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        show(&mut app, of_app(splash::State::Stopped));
        let html = app.change_models(|models| models.select(QWEN4));
        let hint = (texts.first_start_in_splash)("64K");
        let button = (texts.start_with)("Splash");
        let expected = format!("{} {button} {hint}", texts.no_entry_for_llama_cpp);
        assert_eq!(parts(&html).controls, expected);
    }
}

#[test]
fn every_state_of_splash() {
    let home = complete_home();
    add_entry(&home, 65_536);
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(QWEN4));
        let (server, stop, cancel) = (texts.server, texts.stop, texts.cancel);
        let in_splash = (texts.in_program)("Splash");
        let loading = |steps| splash::State::Loading {
            steps,
            running_for: None,
        };
        let recovering = splash::State::Recovering;
        let mut released = of_app(is_ready(65_536));
        released.is_released = true;
        let steps = (texts.steps)(3, 8);
        for (splash, word, details, form) in [
            (
                of_app(loading(None)),
                texts.server_loading,
                Some("1:15".to_owned()),
                Form::Working,
            ),
            (
                of_app(loading(Some((3, 8)))),
                texts.server_warming_up,
                Some(format!("1:15 {steps}")),
                Form::Working,
            ),
            (
                of_app(is_ready(65_536)),
                texts.server_running,
                None,
                Form::Running,
            ),
            (released, texts.server_released, None, Form::Running),
            (
                of_app(recovering),
                texts.server_crashed,
                None,
                Form::Working,
            ),
            (
                of_app(splash::State::Silent),
                texts.server_silent,
                None,
                Form::Running,
            ),
        ] {
            let is_warming = details.as_ref().is_some_and(|text| text.contains(&steps));
            let is_answering = [texts.server_running, texts.server_released].contains(&word);
            let html = show(&mut app, splash);
            let parts = parts(&html);
            let details = details.map(|text| format!(" {text}")).unwrap_or_default();
            let expected = format!("{server} {word} qwen4-splash {in_splash}{details} {stop}");
            assert_eq!(parts.sidebar, expected);
            assert!(parts.controls.starts_with(word), "{}", parts.controls);
            assert!(
                parts
                    .controls
                    .contains((texts.start_with)("llama.cpp").as_str())
            );
            assert!(
                !parts
                    .controls
                    .contains((texts.start_with)("Splash").as_str())
            );
            assert!(parts.list.contains(&format!("Qwen4-35B-A3B {word}")));
            let has = |text: &str| parts.controls.contains(text);
            assert_eq!(has(texts.released_hint), word == texts.server_released);
            assert_eq!(has(texts.long_first_start), word == texts.server_loading);
            assert_eq!(has(&steps), is_warming);

            let menu = app.menu_bar();
            assert_eq!(menu.form, form, "{word}");
            let more = if is_warming {
                format!(" ({steps})")
            } else {
                String::new()
            };
            let line = format!("{word}{more}: qwen4-splash {in_splash}");
            assert!(menu.tooltip.ends_with(&line), "{} {line}", menu.tooltip);

            // Only then hermes gets an answer.
            let connection = connection(&html);
            assert_eq!(connection.contains("splash hermes"), is_answering, "{word}");
            if is_answering {
                assert!(connection.contains("http://127.0.0.1:1/v1"));
                assert!(connection.contains(" qwen4-splash "));
                assert!(connection.contains(&language.number(65_536)));
                assert!(connection.ends_with(texts.splash_hermes_hint));
                assert!(!connection.contains(texts.others_keep_settings));
            }
        }

        // A reason that somebody can read, and the model can be started again.
        let failure = Failure {
            reason: Missing::GaveUp.into(),
            log: vec!["last words".to_owned()],
        };
        let html = app.change_server(|mut server| {
            server
                .splash
                .set(Some(of_app(splash::State::Failed(failure.clone()))));
            server.problem.set(Some(Problem {
                task: Task::Start(Some("qwen4-splash".to_owned())),
                failure,
            }));
        });
        let text = text_of(&html);
        let title = (texts.start_failed)("qwen4-splash");
        let why = (texts.why_splash)(&Missing::GaveUp);
        assert!(text.contains(&format!("{title} {why}")) && text.contains("last words"));
        let controls = parts(&html).controls;
        assert!(controls.contains((texts.start_with)("Splash").as_str()));
        app.change_server(|mut server| server.problem.set(None));

        // The app itself starts it.
        let action = |phase, is_cancelled: bool| {
            let cancel = Cancel::default();
            if is_cancelled {
                cancel.cancel();
            }
            Some(Action::Start {
                entry: entry(&home, "qwen4-splash"),
                phase: Some(phase),
                loading_since: Some(std::time::Instant::now()),
                cancel,
            })
        };
        let warming = Phase::WarmingUp { done: 3, steps: 8 };
        show(&mut app, of_app(splash::State::Stopped));
        let html = app.change_server(|mut server| server.action.set(action(warming, false)));
        let word = texts.server_warming_up;
        let expected = format!("{server} {word} qwen4-splash {in_splash} 0:00 {steps} {cancel}");
        assert_eq!(parts(&html).sidebar, expected);
        let html = app.change_server(|mut server| server.action.set(action(warming, true)));
        let word = texts.server_cancelling;
        let expected = format!("{server} {word} qwen4-splash {in_splash}");
        assert_eq!(parts(&html).sidebar, expected);
        let html = app.change_server(|mut server| {
            server.splash.set(Some(of_app(is_ready(65_536))));
            server.action.set(Some(Action::Stop(Target::Splash)));
        });
        let word = texts.server_stopping;
        let expected = format!("{server} {word} qwen4-splash {in_splash}");
        assert_eq!(parts(&html).sidebar, expected);
    }
}

#[test]
fn hermes_needs_more_context() {
    let home = complete_home();
    add_entry(&home, 32_768);
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(QWEN4));
        let html = show(&mut app, of_app(is_ready(32_768)));
        assert!(connection(&html).contains(texts.too_small_for_hermes));
        let html = show(&mut app, of_app(is_ready(65_536)));
        assert!(!connection(&html).contains(texts.too_small_for_hermes));
    }
}

#[test]
fn a_splash_from_the_terminal() {
    let home = complete_home();
    add_entry(&home, 65_536);
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(QWEN4));
        let html = show(&mut app, of_terminal(NAME, 8001));
        let parts = parts(&html);
        let (word, in_splash) = (texts.server_running, (texts.in_program)("Splash"));
        let expected = format!("{} {word} {NAME} {in_splash} {}", texts.server, texts.stop);
        assert_eq!(parts.sidebar, expected);
        let hint = (texts.splash_from_terminal)(8001);
        assert!(parts.controls.contains(&hint), "{}", parts.controls);
        // The port is another one, and the app does not know the context.
        let connection = connection(&html);
        assert!(connection.contains("http://127.0.0.1:8001/v1"));
        assert!(connection.contains("splash hermes --port 8001"));
        assert!(connection.contains(texts.unknown));

        // It is only ended after a question.
        let html = app.choose(Click::End);
        let asked = (texts.end_foreign_splash_question)(Some(NAME), 8001);
        let expected = format!("{asked} {} {}", texts.cancel, texts.end_splash);
        assert_eq!(question(&html).unwrap(), expected);
        assert!(app.in_server(|server| server.action.peek().is_none()));
        let html = app.click(texts.cancel);
        assert_eq!(question(&html), None);

        // Quitting does not offer to end it.
        let menu = app.menu_bar();
        let rows = format!("{:?}", menu.rows);
        assert!(!rows.contains(texts.stop_and_quit), "{rows}");

        // One that loads, and one with another model
        let mut loads = of_terminal(NAME, 8001);
        loads.status.as_mut().unwrap().others_loading = vec![8001];
        let html = show(&mut app, loads);
        let word = texts.server_loading;
        assert!(
            super::parts(&html)
                .sidebar
                .contains(&format!("{word} {NAME}"))
        );
        assert!(!html.contains("splash hermes"));
        let html = show(&mut app, of_terminal("maker/x:Q4_0", 8001));
        assert!(!super::parts(&html).controls.contains(&hint));
        assert!(!html.contains("splash hermes"));
    }
}

#[test]
fn the_form_knows_the_flags_of_splash() {
    let home = complete_home();
    add_entry(&home, 65_536);
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let edit = |app: &mut TestApp| {
            app.change_models(|models| models.edit(QWEN4, Some("qwen4-splash"), Input::Key))
        };
        let html = edit(&mut app);
        let text = text_of(&html);
        assert!(text.contains(texts.flags_hint_splash) && !text.contains(texts.flags_hint));
        // `llm-start` does not know this entry.
        assert!(text.contains(texts.key_hint_lm_studio) && !text.contains(texts.key_hint));
        for (flags, expected) in [
            ("--host 0.0.0.0", (texts.flag_opens_network)("--host")),
            ("--port=1", (texts.flag_is_address)("--port")),
        ] {
            let html = app.type_into("edit-flags", flags);
            assert!(text_of(&html).contains(&expected), "{flags}");
            let html = app.click(texts.save);
            assert!(html.contains(r#"class="edit""#));
        }
        let html = app.type_into("edit-flags", "--max-memory 16G --idle-release 30m");
        assert!(!html.contains(r#"aria-invalid="true""#));
    }
}

#[test]
fn what_splash_needs_is_said_in_words() {
    let home = complete_home();
    add_entry(&home, 65_536);
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(QWEN4));
        let choose = |app: &mut TestApp, key: &str| {
            app.change_models(|models| {
                models.change_selection(|selection| selection.key = Some(key.to_owned()));
            })
        };
        let answer = |html: &str| {
            let (_, rest) = html.split_once(r#"class="answer"#).unwrap();
            text_of(&rest[..rest.len().min(1500)])
        };
        let in_splash = answer(&choose(&mut app, "qwen4-splash"));
        assert!(in_splash.contains(texts.partly_on_ssd), "{in_splash}");
        assert!(!in_splash.contains(texts.too_big));
        let in_llama_cpp = answer(&choose(&mut app, "qwen4"));
        assert!(!in_llama_cpp.contains(texts.partly_on_ssd));
        // Both entries have the name of their program.
        let html = app.html();
        for (key, program) in [("qwen4", "llama.cpp"), ("qwen4-splash", "Splash")] {
            assert!(shows(&html, &(texts.key_in_program)(key, program)), "{key}");
        }
    }
}

#[test]
fn every_problem_of_splash_has_a_text_in_both_languages() {
    let home = home();
    let holder = Holder {
        port: 8001,
        pid: Some(1),
        model: None,
    };
    for problem in [
        Missing::ProgramMissing(home.paths.splash.clone()),
        Missing::DraftMissing(DRAFT.to_owned()),
        Missing::PortInUse(8000),
        Missing::StartedElsewhere(holder),
        Missing::FlagNotAllowed("--host".to_owned()),
        Missing::TooLittleMemory {
            required: 21_500_000_000,
            budget: 18_200_000_000,
            context: Some(65_536),
        },
        Missing::SmallerContext {
            wanted: 65_536,
            found: 32_768,
        },
        Missing::BadSetting,
        Missing::BadModel,
        Missing::BadDevice,
        Missing::Updating,
        Missing::BadInstallation,
        Missing::GaveUp,
        Missing::NotLoaded,
        Missing::Crashed,
        Missing::Ended,
        Missing::OtherRunner,
    ] {
        let reason = Reason::from(problem);
        let [german, english] = [Language::German, Language::English]
            .map(|language| crate::server::reason_text(&reason, language, &home.paths, 8080));
        assert_ne!(german, english);
        for text in [german, english] {
            assert!(text.ends_with('.') && text.len() > 20, "{text}");
        }
    }
}

/// The app with Splash and llama-server
struct Both {
    mac: Mac,
    splash: FakeSplash,
}

impl Both {
    fn new(language: Language) -> Self {
        Self::in_home(complete_home(), language)
    }

    fn in_home(home: TestHome, language: Language) -> Self {
        let paths = &home.paths;
        let splash = FakeSplash::install(&paths.home, &paths.splash_runtime(), &paths.splash_log());
        let programs = Programs {
            splash_launchctl: splash.launchctl.clone(),
            splash_port: splash.port,
            ..Programs::default()
        };
        let mac = Mac::in_home(home, language, programs);
        Self { mac, splash }
    }

    fn registry(&self) -> Registry {
        Registry::load(&self.mac.home.paths).unwrap().unwrap()
    }
}

#[test]
fn start_switch_and_stop_with_clicks() {
    let mut both = Both::new(Language::German);
    let zsh_list = fs::read(both.mac.home.paths.zsh_list()).unwrap();
    let before = both.registry();
    both.mac.wait_for_sidebar("Gestoppt");
    both.mac.app.change_models(|models| models.select(QWEN4));
    both.mac.app.click("Mit Splash starten");
    both.mac
        .wait_for_sidebar("Wärmt auf qwen4-splash in Splash");
    let html = both
        .mac
        .wait_for_sidebar("Läuft qwen4-splash in Splash Stoppen");
    let port = both.splash.port;
    let connection = connection(&html);
    assert!(connection.contains(&format!("splash hermes --port {port}")));

    // One more entry at the end. The default and the list of the terminal commands stay.
    let after = both.registry();
    assert_eq!(after.default_key, before.default_key);
    let (new, former) = after.entries.split_last().unwrap();
    assert_eq!(former, before.entries);
    assert_eq!((new.key.as_str(), new.context), ("qwen4-splash", 65_536));
    assert!(matches!(new.runner, Runner::Splash { .. }));
    assert_eq!(fs::read(both.mac.home.paths.zsh_list()).unwrap(), zsh_list);
    assert!(text_of(&html).contains(&(DE.key_in_program)("qwen4-splash", "Splash")));

    // The memory is free, and is used again.
    let release = |both: &Both, is_released| {
        let world = both.splash.world();
        world.running.as_ref().unwrap().set_released(is_released);
    };
    release(&both, true);
    both.mac
        .wait_for_sidebar("Läuft, Speicher frei qwen4-splash");
    release(&both, false);
    both.mac.wait_for_sidebar("Läuft qwen4-splash");

    // The same model in llama.cpp, without a question
    both.mac.app.click("Mit llama.cpp starten");
    both.mac.wait_for_sidebar("Läuft qwen4 Stoppen");
    assert!(both.splash.world().running.is_none());

    // And back from the menu bar
    both.mac.app.choose(Click::Start("qwen4-splash".to_owned()));
    both.mac.wait_for_sidebar("Läuft qwen4-splash in Splash");
    assert!(both.mac.fake.world().pid.is_none());
    both.mac.app.choose(Click::End);
    both.mac.wait_for_sidebar("Gestoppt");
    assert!(both.splash.world().running.is_none());
    assert_eq!(both.registry(), after);
}

#[test]
fn cancel_while_it_loads() {
    let mut both = Both::new(Language::English);
    both.splash.world().steps = vec![Step::phase("loading"), Step::warming(3, 8)];
    both.mac.wait_for_sidebar("Stopped");
    both.mac.app.change_models(|models| models.select(QWEN4));
    both.mac.app.click("Start with Splash");
    both.mac
        .wait_for_sidebar("Warming up qwen4-splash in Splash");
    both.mac.app.choose(Click::End);
    both.mac.wait_for_sidebar("Stopped");
    assert!(both.splash.world().running.is_none());
    // Nothing was ready, so there is no entry either.
    assert!(both.registry().get("qwen4-splash").is_none());
}

#[test]
fn a_failed_start_explains_itself() {
    let mut both = Both::new(Language::English);
    both.splash.world().steps = vec![
        Step::phase("loading"),
        Step::failed(r#"{"kind":"model","message":"no such tensor"}"#),
        Step::Ends(1 << 8),
    ];
    both.mac.wait_for_sidebar("Stopped");
    both.mac.app.change_models(|models| models.select(QWEN4));
    both.mac.app.click("Start with Splash");
    let html = both.mac.wait_for_sidebar(EN.server_failed);
    let text = text_of(&html);
    assert!(
        text.contains(&(EN.why_splash)(&Missing::BadModel)),
        "{text}"
    );
    assert!(text.contains("no such tensor"));
    assert!(both.registry().get("qwen4-splash").is_none());
}

/// Another program, or the app before it was closed, has changed something.
#[test]
fn changes_from_outside_appear() {
    let home = complete_home();
    add_entry(&home, 65_536);
    let mut both = Both::in_home(home, Language::English);
    both.mac.wait_for_sidebar("Stopped");
    both.mac.app.change_models(|models| models.select(QWEN4));
    both.mac.app.click("Start with Splash");
    both.mac.wait_for_sidebar("Running qwen4-splash in Splash");

    // An entry with other settings than those that run
    let mut changed = both.mac.app.entry("qwen4-splash");
    changed.context = 32_768;
    let mut registry = both.registry();
    *registry.entries.last_mut().unwrap() = changed;
    registry.save(&both.mac.home.paths).unwrap();
    both.mac.app.change_models(|models| models.refresh());
    let html = both
        .mac
        .app
        .wait_for(|html| html.contains(EN.changes_after_restart));
    assert!(parts(&html).controls.contains(EN.restart));
    both.mac.app.click(EN.restart);
    both.mac
        .app
        .wait_for(|html| !html.contains(EN.changes_after_restart));
    both.mac.wait_for_sidebar("Running qwen4-splash in Splash");

    // It ends without the app.
    both.splash.world().end(0);
    both.mac.wait_for_sidebar("Stopped");

    let foreign = both
        .splash
        .in_terminal(super::fake_launchd::free_port(), Duration::from_millis(50));
    let name = super::fake_splash::MODEL;
    both.mac
        .wait_for_sidebar(&format!("Running {name} in Splash"));
    both.mac.app.choose(Click::End);
    both.mac.wait_for_question();
    assert!(foreign.is_there());
    both.mac.app.click(EN.end_splash);
    both.mac.wait_for_sidebar("Stopped");
    both.mac.app.wait_until(|_| !foreign.is_there());
}

#[test]
fn a_test_leaves_a_result_and_nothing_else() {
    let home = complete_home();
    add_entry(&home, 65_536);
    let mut both = Both::in_home(home, Language::German);
    let chat = FakeModel::default().chat(Dialect::LlamaServer);
    both.splash.world().set_talk(chat.talk());
    let before = both.registry();
    both.mac.wait_for_sidebar("Gestoppt");
    both.mac.app.change_models(|models| models.select(QWEN4));
    both.mac.app.click(&(DE.test_key)("qwen4-splash"));
    both.mac.app.wait_until(is_testing);
    both.mac.app.wait_until(|app| !is_testing(app));
    let results = Results::load(&both.mac.home.paths).unwrap();
    let [report] = &results.reports[..] else {
        panic!("{results:?}");
    };
    let subject = &report.subject;
    assert_eq!(subject.program, Program::Splash);
    assert_eq!(
        (subject.key.as_str(), subject.context),
        ("qwen4-splash", 65_536)
    );
    assert_eq!((report.passed(), report.jobs_done()), (10, 3));
    both.mac.wait_for_sidebar("Gestoppt");
    assert!(!both.splash.world().is_known);
    assert!(both.registry() == before);
}

/// The first start saves the entry. Before that, a result would belong to nothing.
#[test]
fn without_an_entry_only_llama_cpp_is_tested() {
    let home = complete_home();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(QWEN4));
        let html = show(&mut app, of_app(splash::State::Stopped));
        let controls = parts(&html).controls;
        assert!(
            controls.contains(&(texts.start_with)("Splash")),
            "{controls}"
        );
        assert_eq!(html.matches("test-button").count(), 1, "{controls}");
        assert!(!controls.contains("qwen4-splash"), "{controls}");
    }
}

/// A message stays until it is read, and a closed one does not come back.
#[test]
fn messages_while_splash_runs_and_after_a_crash() {
    let mut both = Both::new(Language::English);
    both.mac.wait_for_sidebar("Stopped");
    both.mac.app.change_models(|models| models.select(QWEN4));
    both.mac.app.click("Start with Splash");
    both.mac.wait_for_sidebar("Running qwen4-splash in Splash");

    // Something else has failed before Splash frees its memory.
    both.mac.app.change_server(|mut server| {
        server.problem.set(Some(Problem {
            task: Task::Start(Some("qwen3.5".to_owned())),
            failure: Reason::OutOfMemory.into(),
        }));
    });
    let set_released = |both: &Both| {
        let world = both.splash.world();
        world.running.as_ref().unwrap().set_released(true);
    };
    set_released(&both);
    let html = both.mac.wait_for_sidebar(EN.server_released);
    assert!(text_of(&html).contains(&(EN.start_failed)("qwen3.5")));
    both.mac
        .app
        .change_server(|mut server| server.problem.set(None));

    // It was running, so nobody says that the start has failed.
    both.splash.world().end(9);
    let title = (EN.run_failed)("qwen4-splash");
    let html = both.mac.wait_for_sidebar(EN.server_ended);
    assert!(text_of(&html).contains(&title), "{html}");
    assert!(!text_of(&html).contains(&(EN.start_failed)("qwen4-splash")));
    both.mac.app.click(EN.close);
    for _ in 0..10 {
        let html = both.mac.app.pause(Duration::from_millis(50));
        assert!(!text_of(&html).contains(&title));
    }
    both.mac.wait_for_sidebar("Stopped");
}

/// Pages for people to look at, written by the preview test of the models.
pub fn preview(language: Language, write: impl Fn(&str, &str)) {
    let home = home();
    let page = |home: &TestHome, name: &str, splash: Option<SplashSeen>| {
        let mut app = start(home, language);
        app.change_models(|models| models.select(QWEN4));
        let html = match splash {
            Some(splash) => show(&mut app, splash),
            None => app.change_server(|mut s| s.seen.set(seen(State::Stopped, ""))),
        };
        write(name, &html);
        app
    };
    page(&home, "90-splash-missing", None);
    add_program(&home);
    page(&home, "91-splash-draft-missing", None);
    add_draft(&home);
    let stopped = || Some(of_app(splash::State::Stopped));
    page(&home, "92-splash-can-start", stopped());
    add_entry(&home, 65_536);
    let mut app = page(&home, "93-splash-with-entry", stopped());
    let html = app.change_models(|models| {
        models.change_selection(|selection| selection.key = Some("qwen4-splash".to_owned()));
    });
    write("94-splash-memory", &html);
    let html = app.change_models(|models| {
        models.edit(QWEN4, Some("qwen4-splash"), Input::Key);
    });
    write("95-splash-form", &html);
    let loading = |steps| splash::State::Loading {
        steps,
        running_for: None,
    };
    page(&home, "96-splash-loading", Some(of_app(loading(None))));
    let warming = of_app(loading(Some((3, 8))));
    page(&home, "97-splash-warming-up", Some(warming));
    let mut ready = of_app(is_ready(65_536));
    page(&home, "98-splash-ready", Some(ready.clone()));
    ready.is_released = true;
    page(&home, "98b-splash-released", Some(ready));
    let mut app = page(&home, "99-splash-foreign", Some(of_terminal(NAME, 8001)));
    write("99b-splash-foreign-question", &app.choose(Click::End));
}
