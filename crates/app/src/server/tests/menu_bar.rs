//! The icon in the menu bar and its menu, without a menu bar.

use dioxus::prelude::WritableExt;
use llm_core::control::{Occupant, Others, Program};

use super::fake_lm_studio::Load;
use super::lm_studio::{Both, KEY, instance, loaded, mistral, question};
use super::memory::{CRITICAL, HIGH};
use super::*;
use crate::menu::Row;
use crate::menu::tests::lines;
use crate::menu_bar::{Description, Form};
use crate::models::ListState;
use crate::testing::ROOMY;

fn click(key: &str) -> Click {
    Click::Start(key.to_owned())
}

fn is_enabled(description: &Description, action: &Click) -> bool {
    description
        .rows
        .iter()
        .any(|row| matches!(row, Row::Item(item) if item.action == *action && item.is_enabled))
}

/// The label of the item with this action
fn label(description: &Description, action: &Click) -> Option<String> {
    description.rows.iter().find_map(|row| match row {
        Row::Item(item) if item.action == *action => Some(item.label.clone()),
        _ => None,
    })
}

/// The keys with a check mark
fn checked(description: &Description) -> Vec<&str> {
    let marked = description.rows.iter().filter_map(|row| match row {
        Row::Item(item) if item.is_checked == Some(true) => Some(item.label.as_str()),
        _ => None,
    });
    marked.collect()
}

#[test]
fn the_whole_menu() {
    let home = home_with_entries();
    let mut app = start(&home, Language::German);
    show_stopped(&mut app);
    let menu = app.menu_bar();
    assert_eq!(
        lines(&menu.rows),
        [
            "(Gestoppt)",
            "-",
            "qwen3.5",
            "qwen3.8",
            "qwen3.8-mtp",
            "qwen4",
            "-",
            "(Stoppen)",
            "-",
            "LlmManager öffnen",
            "LlmManager beenden",
        ]
    );
    assert_eq!(menu.form, Form::Stopped);
    assert_eq!(menu.title, "");
    assert_eq!(menu.tooltip, "LlmManager\nGestoppt");

    app.change_server(|mut server| server.seen.set(seen(ready("qwen3.8-27b"), "qwen3.8-mtp")));
    let menu = app.menu_bar();
    assert_eq!(
        lines(&menu.rows),
        [
            "(Läuft: qwen3.8-mtp)",
            "-",
            "qwen3.5",
            "qwen3.8",
            "✓ qwen3.8-mtp",
            "qwen4",
            "-",
            "qwen3.8-mtp stoppen",
            "-",
            "LlmManager öffnen",
            "Modell stoppen und beenden",
            "LlmManager beenden",
        ]
    );
    assert_eq!(menu.form, Form::Running);
    assert_eq!(menu.tooltip, "LlmManager\nLäuft: qwen3.8-mtp");

    // The language switch changes everything at once.
    app.change(|state| state.set_language(Language::English));
    assert_eq!(
        lines(&app.menu_bar().rows),
        [
            "(Running: qwen3.8-mtp)",
            "-",
            "qwen3.5",
            "qwen3.8",
            "✓ qwen3.8-mtp",
            "qwen4",
            "-",
            "Stop qwen3.8-mtp",
            "-",
            "Open LlmManager",
            "Stop the model and quit",
            "Quit LlmManager",
        ]
    );
}

/// So the log says which part of the menu macOS did not have yet.
#[test]
fn the_log_names_every_difference() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    show_stopped(&mut app);
    let old = app.menu_bar();
    assert_eq!(old.differences(&old), Vec::<String>::new());
    app.change_server(|mut server| server.seen.set(seen(ready("qwen3.5-9b"), "qwen3.5")));
    let new = app.menu_bar();
    assert_eq!(
        old.differences(&new),
        [
            "picture: Stopped instead of Running",
            r#"tooltip: "LlmManager\nStopped" instead of "LlmManager\nRunning: qwen3.5""#,
            r#"row 0: line "Stopped" instead of line "Running: qwen3.5""#,
            r#"row 2: item "qwen3.5", without mark instead of item "qwen3.5", with mark"#,
            r#"row 7: item "Stop", gray instead of item "Stop qwen3.5""#,
            r#"row 10: item "Quit LlmManager" instead of item "Stop the model and quit""#,
            r#"row 11: nothing instead of item "Quit LlmManager""#,
        ]
    );
}

/// The same words as in the sidebar of the window, in every state
#[test]
fn window_and_menu_bar_say_the_same() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let mut show = |state: State, action: Option<Action>| {
            let html = app.change_server(|mut server| {
                server.seen.set(seen(state, "qwen3.5"));
                server.action.set(action);
            });
            let menu = app.menu_bar();
            let Row::Line(status) = &menu.rows[0] else {
                panic!("{:?}", menu.rows);
            };
            let said = format!("{} {}", texts.server, status.replace(": ", " "));
            let announced = parts(&html).announced;
            assert_eq!(announced, said);
            menu
        };
        let loading = || State::Loading { running_for: None };
        let stop = Some((texts.stop_key)("qwen3.5"));
        let nothing = Some(texts.stop.to_owned());
        for (state, form, mark, end) in [
            (State::Stopped, Form::Stopped, false, &nothing),
            (loading(), Form::Working, true, &stop),
            (ready("qwen3.5-9b"), Form::Running, true, &stop),
            (State::Silent, Form::Running, true, &stop),
            (State::Crashed, Form::Working, true, &stop),
            (State::Other, Form::Stopped, false, &nothing),
        ] {
            let menu = show(state.clone(), None);
            assert_eq!(menu.form, form, "{state:?}");
            let marked: &[&str] = if mark { &["qwen3.5"] } else { &[] };
            assert_eq!(checked(&menu), marked, "{state:?}");
            assert_eq!(&label(&menu, &Click::End), end, "{state:?}");
            assert_eq!(is_enabled(&menu, &Click::End), mark, "{state:?}");
            let stays = label(&menu, &Click::StopAndQuit);
            assert_eq!(stays.is_some(), mark, "{state:?}");
            // Another program has the port.
            let can_start = state != State::Other;
            assert_eq!(is_enabled(&menu, &click("qwen4")), can_start, "{state:?}");
            assert!(is_enabled(&menu, &Click::Open) && is_enabled(&menu, &Click::Quit));
        }

        // The app itself is busy: nothing else can start, and there is no mark for a promise.
        let until = std::time::Instant::now() + Duration::from_secs(5);
        for phase in [
            Phase::Loading,
            Phase::StoppingOther,
            Phase::StartingLmStudio,
            Phase::Waiting { until },
            Phase::LateLoad { until },
        ] {
            let menu = show(State::Stopped, starting(&home, "qwen3.8", phase));
            assert_eq!(menu.form, Form::Working, "{phase:?}");
            assert_eq!(checked(&menu), [""; 0]);
            let cancel = label(&menu, &Click::End);
            assert_eq!(cancel.as_deref(), Some(texts.cancel_start), "{phase:?}");
            assert!(is_enabled(&menu, &Click::End));
            assert!(!is_enabled(&menu, &click("qwen3.5")));
            assert_eq!(label(&menu, &Click::StopAndQuit), None);
        }
        let stopping = Some(Action::Stop(Target::LlamaServer));
        let menu = show(ready("qwen3.5-9b"), stopping);
        assert_eq!(menu.form, Form::Working);
        assert!(!is_enabled(&menu, &Click::End));
        let cancelled = starting(&home, "qwen3.8", Phase::Loading);
        if let Some(Action::Start { cancel, .. }) = &cancelled {
            cancel.cancel();
        }
        let menu = show(State::Stopped, cancelled);
        assert_eq!(menu.form, Form::Working);
        assert!(!is_enabled(&menu, &Click::End));
    }
}

#[test]
fn nothing_can_start_as_long_as_the_state_is_unknown() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_server(|mut server| server.seen.set(None));
        let menu = app.menu_bar();
        assert_eq!(lines(&menu.rows)[0], format!("({})", texts.server_checking));
        assert_eq!(menu.form, Form::Stopped);
        assert!(!is_enabled(&menu, &click("qwen3.5")));

        app.change_server(|mut server| {
            server.seen.set(Some(Seen {
                status: Err(Reason::NoAgent.into()),
                loading_since: None,
                running_since: None,
            }));
        });
        let menu = app.menu_bar();
        assert_eq!(lines(&menu.rows)[0], format!("({})", texts.server_unknown));
        assert!(!is_enabled(&menu, &click("qwen3.5")));

        // Whether a model is too big is not known before the first scan.
        show_stopped(&mut app);
        app.change_models(|mut models| models.overview.set(None));
        assert!(!is_enabled(&app.menu_bar(), &click("qwen3.5")));
        app.choose(click("qwen3.5"));
        assert!(app.in_server(|server| server.action.peek().is_none()));
    }
}

#[test]
fn a_list_without_models_says_so() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let mut show = |change: fn(&mut ListState)| {
            app.change_models(|mut models| change(&mut models.list.write()));
            lines(&app.menu_bar().rows)
        };
        let gone = |list: &mut ListState| {
            if let ListState::Open(list) = list {
                list.entries[1].is_file_missing = true;
            }
        };
        let missing = format!("(qwen3.8 ({}))", texts.file_missing);
        assert!(show(gone).contains(&missing));
        let empty = |list: &mut ListState| {
            if let ListState::Open(list) = list {
                list.entries.clear();
            }
        };
        let nothing = format!("({})", texts.empty_list);
        assert!(show(empty).contains(&nothing));
        let reading = format!("({})", texts.reading_list);
        assert!(show(|list| *list = ListState::Reading).contains(&reading));
    }
}

#[test]
fn models_of_other_programs() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let mut show = |state: State, others: Option<Others>| {
            app.change_server(|mut server| {
                server.seen.set(seen(state, "qwen3.5"));
                server.others.set(others);
            });
            app.menu_bar()
        };
        let own = || instance("llm-manager/gemma-4-26b", Some(65_536));
        let running = texts.server_running;

        let menu = show(State::Stopped, loaded(vec![own()]));
        let status = format!("({running}: Gemma 4 26B in LM Studio)");
        assert_eq!(lines(&menu.rows)[0], status);
        assert_eq!(menu.form, Form::Running);
        assert!(label(&menu, &Click::StopAndQuit).is_some());

        // A model of somebody else can be unloaded after a question, but not on the way out.
        let menu = show(State::Stopped, loaded(vec![instance(KEY, None)]));
        assert_eq!(lines(&menu.rows)[0], status);
        assert!(is_enabled(&menu, &Click::End));
        assert_eq!(label(&menu, &Click::StopAndQuit), None);

        // Ollama is only mentioned: the icon is about what the app can stop.
        let ollama = || Others {
            ollama: Some(vec![mistral()]),
            ..loaded(Vec::new()).unwrap()
        };
        let menu = show(State::Stopped, Some(ollama()));
        assert_eq!(menu.form, Form::Stopped);
        let also = (texts.also_loaded)("mistral:latest", "Ollama");
        assert_eq!(lines(&menu.rows)[1], format!("({also})"));
        assert!(!is_enabled(&menu, &Click::End));

        let both = Others {
            lm_studio: loaded(vec![own()]).unwrap().lm_studio,
            ollama: None,
        };
        let menu = show(ready("qwen3.5-9b"), Some(both));
        assert_eq!(
            lines(&menu.rows)[..3],
            [
                format!("({running}: qwen3.5)"),
                format!("({})", (texts.also_loaded)("Gemma 4 26B", "LM Studio")),
                format!("({})", (texts.maybe_loaded)("Ollama")),
            ]
        );
    }
}

#[test]
fn whatever_needs_the_user_is_marked_next_to_the_icon() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let run = |app: &mut TestApp| {
            app.change_server(|mut server| {
                server.seen.set(seen(ready("qwen3.5-9b"), "qwen3.5"));
            });
        };
        run(&mut app);
        app.change_memory(HIGH);
        assert_eq!(app.menu_bar().title, "");

        app.change_memory(CRITICAL);
        let menu = app.menu_bar();
        assert_eq!(menu.title, "!");
        let shown = label(&menu, &Click::Show);
        assert_eq!(shown.as_deref(), Some(texts.show_full_memory));
        let pressure = (texts.pressure_is)(texts.pressure_critical);
        assert!(menu.tooltip.ends_with(&pressure), "{}", menu.tooltip);
        // It leads to the notice, also from another screen.
        app.change(|mut state| state.screen.set(Screen::Settings));
        let html = app.choose(Click::Show);
        assert!(text_of(&html).contains(&(texts.ram_critical)("qwen3.5")));
        assert_eq!(app.orders().last(), Some(&Order::Show));
        assert!(html.contains(r#"class="toolbar""#));
        app.change_memory(ROOMY);
        assert_eq!(app.menu_bar().title, "");

        app.change_server(|mut server| {
            server.problem.set(Some(Problem {
                task: Task::Stop,
                failure: Reason::NotStopped.into(),
            }));
        });
        let menu = app.menu_bar();
        let shown = label(&menu, &Click::Show);
        assert_eq!(
            (menu.title, shown.as_deref()),
            ("!", Some(texts.show_message))
        );

        let wish = too_big(&home);
        let unclear = vec![Occupant::Unclear(Program::Ollama)];
        app.change_server(|mut server| server.consent.set(Some(Consent::Start(wish, unclear))));
        let menu = app.menu_bar();
        let shown = label(&menu, &Click::Show);
        assert_eq!(
            (menu.title, shown.as_deref()),
            ("!", Some(texts.show_question))
        );
    }
}

#[test]
fn start_switch_and_stop_from_the_menu_bar() {
    let mut mac = Mac::new(Language::German);
    mac.wait_for_sidebar("Gestoppt");
    mac.app.choose(click("qwen3.5"));
    assert_eq!(mac.app.menu_bar().form, Form::Working);
    // Clicks on something else have no effect now.
    mac.app.choose(click("qwen3.8"));
    mac.wait_for_sidebar("Läuft qwen3.5");
    assert_eq!(mac.app.menu_bar().form, Form::Running);

    // The one that runs is not started again.
    mac.app.choose(click("qwen3.5"));
    assert!(mac.app.in_server(|server| server.action.peek().is_none()));
    mac.app.choose(click("qwen3.8-mtp"));
    mac.wait_for_sidebar("Läuft qwen3.8-mtp");
    assert_eq!(checked(&mac.app.menu_bar()), ["qwen3.8-mtp"]);

    mac.app.choose(Click::End);
    mac.wait_for_sidebar("Gestoppt");
    assert_eq!(mac.app.menu_bar().form, Form::Stopped);
    // Nothing to stop
    mac.app.choose(Click::End);
    let calls = mac.fake.world().calls.clone();
    let (start, stop) = ("kickstart", "kill SIGTERM");
    assert_eq!(calls, [start, stop, start, stop]);
    // All of it without the window
    assert_eq!(mac.app.orders(), []);
}

#[test]
fn a_start_from_the_menu_bar_can_be_cancelled() {
    let mut mac = Mac::new(Language::English);
    mac.wait_for_sidebar("Stopped");
    mac.fake.world().run = Run::Never;
    mac.app.choose(click("qwen3.5"));
    mac.app.wait_for(|_| mac.fake.world().pid.is_some());
    mac.app.choose(Click::End);
    mac.wait_for_sidebar("Stopped");
    assert_eq!(mac.app.menu_bar().title, "");
    assert_eq!(mac.app.orders(), []);
}

#[test]
fn a_start_that_needs_an_answer_opens_the_window() {
    let mut mac = Mac::new(Language::English);
    mac.wait_for_sidebar("Stopped");
    mac.app
        .change(|mut state| state.screen.set(Screen::Settings));
    mac.app.choose(click("qwen4"));
    mac.wait_for_question();
    mac.app.wait_until(|app| app.orders() == [Order::Show]);
    assert!(mac.fake.world().calls.is_empty());
    mac.app.click(EN.start_anyway);
    mac.wait_for_sidebar("Running qwen4");
    // Only a question brings the window to the front.
    assert_eq!(mac.app.orders(), []);
}

#[test]
fn a_question_that_comes_after_closing_the_window_opens_it_again() {
    let mut mac = Mac::new(Language::English);
    mac.wait_for_sidebar("Stopped");
    mac.app.change(|state| state.learn_menu_bar());
    let wish = too_big(&mac.home);
    mac.app.change_server(|server| server.start(wish));
    mac.app.choose(Click::Close);
    assert_eq!(mac.app.orders(), [Order::Hide]);
    mac.wait_for_question();
    mac.app.wait_until(|app| app.orders() == [Order::Show]);
}

#[test]
fn a_model_of_somebody_else_is_not_unloaded_without_the_window() {
    let mut both = Both::new(Language::English);
    both.studio.world().load(KEY, KEY, Some(8192));
    both.wait_for_sidebar("Running Gemma 4 26B in LM Studio Stop");
    let html = both.app.choose(Click::End);
    let asked = (EN.unload_foreign_question)("Gemma 4 26B (6.0 GB)");
    assert!(question(&html).unwrap().starts_with(&asked));
    assert_eq!(both.app.orders(), [Order::Show]);

    // Nor by the start of another one
    both.app.click(EN.cancel);
    both.app.choose(click("qwen3.5"));
    both.app.wait_for(|html| question(html).is_some());
    both.app.wait_until(|app| app.orders() == [Order::Show]);
    assert!(both.studio.world().calls.is_empty());
    both.app.click(EN.unload_and_start);
    both.wait_for_sidebar("Running qwen3.5 Stop");
}

#[test]
fn an_mlx_model_starts_from_the_menu_bar_after_its_first_start() {
    let mut both = Both::new(Language::English);
    both.wait_for_sidebar("Stopped");
    assert_eq!(label(&both.app.menu_bar(), &click("gemma-4-26b")), None);
    both.app.change_models(|models| models.select(MLX));
    both.app.click(EN.start);
    both.wait_for_sidebar("Running gemma-4-26b in LM Studio");
    both.app
        .wait_until(|app| checked(&app.menu_bar()) == ["gemma-4-26b"]);
    both.app.choose(Click::End);
    both.wait_for_sidebar("Stopped");
    both.app.choose(click("gemma-4-26b"));
    both.wait_for_sidebar("Running gemma-4-26b in LM Studio");

    // A failure does not open the window, but the icon says that there is something to read.
    both.app.choose(Click::End);
    both.wait_for_sidebar("Stopped");
    both.studio.world().load = Load::Fails("Error: something new\n");
    both.app.choose(click("gemma-4-26b"));
    both.wait_for_sidebar("Start failed");
    let menu = both.app.menu_bar();
    assert_eq!((menu.title, menu.form), ("!", Form::Stopped));
    assert_eq!(lines(&menu.rows)[0], "(Start failed: gemma-4-26b)");
    assert_eq!(both.app.orders(), []);
}
