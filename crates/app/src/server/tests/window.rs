//! Closing the window and quitting the app, as far as the app decides about it.

use dioxus::prelude::Key;
use llm_core::download::{Phase as Download, Problem};
use llm_core::draft::Input;
use llm_core::hugging_face::HuggingFaceError;
use llm_core::settings::Settings;

use super::fake_lm_studio::{Cancelled, Load};
use super::lm_studio::{Both, KEY, instance, loaded, question};
use super::memory::CRITICAL;
use super::*;
use crate::app_menu;
use crate::downloads::tests::{download, show, write};
use crate::menu::Row;
use crate::menu::tests::lines;
use crate::models::{ModelsState, Step};
use crate::window::{Question, WindowState};

/// What the window says above everything else: the text and the buttons
pub fn message(html: &str) -> Option<String> {
    let (_, rest) = html.split_once(r#"aria-labelledby="window-question""#)?;
    // The next box is the one for messages about the settings.
    let (part, _) = rest.split_once(r#"<div role="status""#)?;
    Some(text_of(part))
}

fn settings(app: &TestApp) -> Settings {
    let loaded = Settings::load(&app.paths, || panic!("nothing saved"));
    loaded.unwrap().settings
}

fn run_small(app: &mut TestApp) {
    app.change_server(|mut server| server.seen.set(seen(ready("qwen3.5-9b"), "qwen3.5")));
}

fn asks(texts: &Texts) -> String {
    let text = (texts.quit_while_running)("qwen3.5");
    let buttons = [texts.dont_quit, texts.stop_and_quit, texts.quit];
    format!("{text} {}", buttons.join(" "))
}

#[test]
fn the_first_time_the_window_says_where_the_app_stays() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        assert!(!settings(&app).knows_menu_bar);
        // Also on a screen without the list of models
        app.change(|mut state| state.screen.set(Screen::Settings));
        let html = app.choose(Click::Close);
        let expected = format!(
            "{} {} {} {}",
            texts.stays_in_menu_bar, texts.cancel, texts.quit, texts.close_window
        );
        assert_eq!(message(&html), Some(expected));
        assert_eq!(app.orders(), []);
        assert!(!settings(&app).knows_menu_bar);

        let html = app.click(texts.close_window);
        assert_eq!(message(&html), None);
        assert_eq!(app.orders(), [Order::Hide]);
        assert!(settings(&app).knows_menu_bar);

        app.choose(Click::Open);
        app.choose(Click::Close);
        assert_eq!(app.orders(), [Order::Show, Order::Hide]);
    }
}

#[test]
fn the_notice_about_the_menu_bar_appears_only_once() {
    let home = home_with_entries();
    let known = |app: &TestApp| settings(app).knows_menu_bar;
    let mut app = start(&home, Language::English);
    // Closing twice is an answer too.
    app.choose(Click::Close);
    app.choose(Click::Close);
    assert_eq!(app.orders(), [Order::Hide]);
    assert!(known(&app));

    // The window stays open after "Cancel" and Escape.
    for cancel in [true, false] {
        let mut app = start(&home, Language::English);
        app.choose(Click::Close);
        let html = if cancel {
            app.click(EN.cancel)
        } else {
            app.press("window-message", Key::Escape)
        };
        assert_eq!(message(&html), None);
        assert_eq!(app.orders(), []);
        assert!(known(&app));
        app.choose(Click::Close);
        assert_eq!(app.orders(), [Order::Hide]);
    }

    let mut app = start(&home, Language::English);
    app.choose(Click::Close);
    app.click(EN.quit);
    assert_eq!(app.orders(), [Order::Quit]);
    assert!(known(&app));
}

/// Without the icon, a hidden window would be too easy to lose.
#[test]
fn without_an_icon_closing_quits() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    app.change_window(|mut window| window.has_icon.set(false));
    app.change_window(|window| assert!(!window.close()));
    assert_eq!(app.orders(), [Order::Quit]);

    // Nothing is lost there either.
    app.change_models(|models| models.edit(SMALL, Some("qwen3.5"), Input::Key));
    app.type_into("edit-notes", "new");
    app.change_window(|window| assert!(!window.close()));
    let html = app.html();
    assert!(message(&html).unwrap().starts_with(EN.unsaved_question));
    assert_eq!(app.orders(), [Order::Show]);
}

#[test]
fn quitting_is_quick_if_nothing_would_be_lost() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    let foreign = loaded(vec![instance(KEY, None)]);
    for (state, others) in [
        (seen(State::Stopped, ""), loaded(Vec::new())),
        // Nobody has looked yet, or it is not known.
        (None, None),
        (seen(State::Other, ""), None),
        // The app would not stop this one without a question anyway.
        (seen(State::Stopped, ""), foreign),
    ] {
        app.change_server(|mut server| {
            server.seen.set(state);
            server.others.set(others);
        });
        for click in [Click::Quit, Click::StopAndQuit] {
            let html = app.choose(click);
            assert_eq!(app.orders(), [Order::Quit]);
            assert_eq!(question(&html), None);
        }
    }
    // A form without changes is no reason to ask.
    app.change_models(|models| models.edit(SMALL, Some("qwen3.5"), Input::Key));
    app.choose(Click::Quit);
    assert_eq!(app.orders(), [Order::Quit]);
}

#[test]
fn what_happens_to_a_running_model_is_said_once() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        for answer in [texts.dont_quit, texts.quit] {
            let mut app = start(&home, language);
            app.change(|state| state.learn_menu_bar());
            run_small(&mut app);
            app.choose(Click::Close);
            app.orders();
            // The question brings the window back.
            let html = app.choose(Click::Quit);
            assert_eq!(message(&html), Some(asks(texts)));
            assert_eq!(app.orders(), [Order::Show]);
            assert!(!settings(&app).knows_model_stays);

            let html = app.click(answer);
            assert_eq!(message(&html), None);
            let quits = answer == texts.quit;
            let expected: &[Order] = if quits { &[Order::Quit] } else { &[] };
            assert_eq!(app.orders(), expected);
            assert!(settings(&app).knows_model_stays);

            if !quits {
                app.choose(Click::Quit);
                assert_eq!(app.orders(), [Order::Quit]);
            }
        }
    }
}

#[test]
fn whoever_closes_the_window_with_the_question_does_not_quit() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    app.change(|state| state.learn_menu_bar());
    run_small(&mut app);
    app.choose(Click::Quit);
    app.choose(Click::Close);
    assert_eq!(app.orders(), [Order::Show, Order::Hide]);
    let html = app.choose(Click::Open);
    assert_eq!(message(&html), None);

    // Nor whoever presses Escape
    let mut app = start(&home, Language::English);
    run_small(&mut app);
    app.choose(Click::Quit);
    let html = app.press("window-message", Key::Escape);
    assert_eq!(message(&html), None);
    assert_eq!(app.orders(), [Order::Show]);
}

#[test]
fn a_question_that_is_out_of_date_disappears() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    run_small(&mut app);
    app.choose(Click::Quit);
    // Somebody stops the model in the terminal.
    show_stopped(&mut app);
    app.wait_until(|app| message(&app.html()).is_none());
    // Nothing quits without a click.
    assert_eq!(app.orders(), [Order::Show]);

    app.change_server(|mut server| {
        server
            .action
            .set(starting(&home, "qwen3.5", Phase::Loading));
    });
    let html = app.choose(Click::Quit);
    let asked = (EN.quit_while_loading)("qwen3.5");
    assert!(message(&html).unwrap().starts_with(&asked));
    app.change_server(|mut server| {
        server.action.set(None);
        server.seen.set(seen(ready("qwen3.5-9b"), "qwen3.5"));
    });
    // Now the other question fits, even if it was answered before.
    app.wait_until(|app| message(&app.html()) == Some(asks(&EN)));
    assert_eq!(app.orders(), [Order::Show]);
}

#[test]
fn stop_and_quit() {
    for from_menu in [true, false] {
        let mut mac = Mac::new(Language::German);
        mac.start("qwen3.5");
        mac.wait_for_sidebar("Läuft qwen3.5");
        if from_menu {
            mac.app.choose(Click::StopAndQuit);
        } else {
            mac.app.choose(Click::Quit);
            assert_eq!(mac.app.orders(), [Order::Show]);
            mac.app.click(DE.stop_and_quit);
        }
        let expected = format!("{} {}", DE.quits_soon, DE.dont_quit);
        assert_eq!(message(&mac.app.html()), Some(expected));
        mac.app.wait_until(|app| app.orders() == [Order::Quit]);
        assert_eq!(mac.fake.world().pid, None);
        // The menu bar does not count as having read the question.
        assert_eq!(settings(&mac.app).knows_model_stays, !from_menu);
    }
}

#[test]
fn a_model_that_does_not_stop_keeps_the_app_open() {
    let mut both = Both::new(Language::English);
    both.studio
        .world()
        .load(KEY, "llm-manager/gemma-4-26b", Some(65_536));
    both.wait_for_sidebar("Running");
    both.studio.world().ignores_unload = true;
    both.app.choose(Click::StopAndQuit);
    both.app.wait_until(|app| app.orders() == [Order::Show]);
    let html = both.app.html();
    assert_eq!(message(&html), None);
    assert!(text_of(&html).contains(EN.unload_failed));
}

#[test]
fn quitting_while_a_model_loads() {
    // Cancel the start
    let mut mac = Mac::new(Language::English);
    mac.wait_for_sidebar("Stopped");
    mac.fake.world().run = Run::Never;
    mac.start("qwen3.5");
    mac.app.wait_for(|_| mac.fake.world().pid.is_some());
    let html = mac.app.choose(Click::Quit);
    let expected = format!(
        "{} {} {} {}",
        (EN.quit_while_loading)("qwen3.5"),
        EN.dont_quit,
        EN.cancel_and_quit,
        EN.quit_when_ready
    );
    assert_eq!(message(&html), Some(expected));
    let html = mac.app.click(EN.dont_quit);
    assert_eq!(message(&html), None);
    assert!(mac.fake.world().pid.is_some());
    mac.app.choose(Click::Quit);
    mac.app.click(EN.cancel_and_quit);
    mac.app
        .wait_until(|app| app.orders().ends_with(&[Order::Quit]));
    assert_eq!(mac.fake.world().pid, None);

    // Wait for it
    let mut mac = Mac::new(Language::English);
    mac.wait_for_sidebar("Stopped");
    mac.fake.world().run = Run::Never;
    mac.start("qwen3.5");
    mac.app.choose(Click::Quit);
    let html = mac.app.click(EN.quit_when_ready);
    let expected = format!("{} {}", (EN.quits_after_start)("qwen3.5"), EN.dont_quit);
    assert_eq!(message(&html), Some(expected));
    assert_eq!(mac.app.orders(), [Order::Show]);
    mac.app.wait_for(|_| mac.fake.world().pid.is_some());
    mac.fake.world().run = Run::Loads(0);
    mac.app.wait_until(|app| app.orders() == [Order::Quit]);
    assert!(mac.fake.world().is_ready());
    // Nobody has to be told what was just chosen.
    assert!(settings(&mac.app).knows_model_stays);
}

fn asks_to_pause(texts: &Texts, name: &str) -> String {
    let text = (texts.quit_while_downloading)(name);
    format!("{text} {} {}", texts.dont_quit, texts.pause_and_quit)
}

/// Only what goes on by itself is interrupted.
#[test]
fn quitting_while_something_downloads() {
    let failed = Problem::WrongChecksum("Model.gguf".to_owned());
    let phases = [
        (Download::Waiting, true),
        (Download::Loading, true),
        (Download::NoConnection(HuggingFaceError::Offline), true),
        (Download::Checking { checked_bytes: 1 }, true),
        (Download::Paused(None), false),
        (Download::Paused(Some(Problem::UnsuitableDisk)), false),
        (Download::Failed(failed), false),
        (Download::Done, false),
    ];
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        for (phase, is_active) in phases.clone() {
            let mut app = start(&home, language);
            show(&mut app, vec![download(1, "Model", phase)]);
            let html = app.choose(Click::Quit);
            if is_active {
                assert_eq!(message(&html), Some(asks_to_pause(texts, "Model")));
                assert_eq!(app.orders(), [Order::Show]);
                let html = app.click(texts.dont_quit);
                assert_eq!((message(&html), app.orders()), (None, Vec::new()));
                app.choose(Click::StopAndQuit);
                let html = app.press("window-message", Key::Escape);
                assert_eq!((message(&html), app.orders()), (None, vec![Order::Show]));
                app.choose(Click::Quit);
                app.click(texts.pause_and_quit);
                assert_eq!(app.orders(), [Order::Show, Order::Quit]);
            } else {
                // The end waits for the entry of a finished download.
                app.wait_until(|app| app.orders() == [Order::Quit]);
            }
        }
    }
}

/// Every question once, and the one that takes no time before the wait
#[test]
fn quitting_with_a_form_a_loading_model_and_a_download() {
    let mut mac = Mac::new(Language::English);
    mac.wait_for_sidebar("Stopped");
    mac.fake.world().run = Run::Never;
    mac.start("qwen3.5");
    mac.app.wait_for(|_| mac.fake.world().pid.is_some());
    mac.app
        .change_models(|models| models.edit(TIGHT, Some("qwen3.8"), Input::Key));
    mac.app.type_into("edit-notes", "new");
    show(&mut mac.app, vec![download(1, "A", Download::Loading)]);

    let html = mac.app.choose(Click::Quit);
    assert!(message(&html).unwrap().starts_with(EN.unsaved_question));
    let html = mac.app.click(EN.discard_and_quit);
    let loading = (EN.quit_while_loading)("qwen3.5");
    assert!(message(&html).unwrap().starts_with(&loading));
    let html = mac.app.click(EN.quit_when_ready);
    assert_eq!(message(&html), Some(asks_to_pause(&EN, "A")));
    let html = mac.app.click(EN.pause_and_quit);
    let waits = format!("{} {}", (EN.quits_after_start)("qwen3.5"), EN.dont_quit);
    assert_eq!(message(&html), Some(waits.clone()));
    // The next one of the queue is no reason to ask again.
    let html = show(&mut mac.app, vec![download(2, "B", Download::Loading)]);
    assert_eq!(message(&html), Some(waits));
    assert_eq!(mac.app.orders(), [Order::Show; 3]);
    mac.fake.world().run = Run::Loads(0);
    mac.app.wait_until(|app| app.orders() == [Order::Quit]);
}

#[test]
fn a_question_about_a_download_stays_up_to_date() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    let two =
        |first: Download, second: Download| vec![download(1, "A", first), download(2, "B", second)];
    show(&mut app, two(Download::Loading, Download::Waiting));
    let html = app.choose(Click::Quit);
    assert_eq!(message(&html), Some(asks_to_pause(&EN, "A")));
    show(&mut app, two(Download::Paused(None), Download::Loading));
    let expected = Some(asks_to_pause(&EN, "B"));
    app.wait_for(|html| message(html) == expected);
    show(
        &mut app,
        two(Download::Paused(None), Download::Paused(None)),
    );
    app.wait_for(|html| message(html).is_none());
    assert_eq!(app.orders(), [Order::Show]);

    // Together with a running model: one question after the other.
    run_small(&mut app);
    show(&mut app, two(Download::Loading, Download::Waiting));
    app.choose(Click::Quit);
    let html = app.click(EN.pause_and_quit);
    assert_eq!(message(&html), Some(asks(&EN)));
    app.click(EN.quit);
    assert_eq!(app.orders().last(), Some(&Order::Quit));
}

/// Else a finished download would have no entry until the next start.
#[test]
fn quitting_waits_for_the_entry_of_a_download() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    write(&mut app, true);
    app.choose(Click::Quit);
    assert_eq!(app.orders(), []);
    write(&mut app, false);
    assert_eq!(app.orders(), [Order::Quit]);
}

#[test]
fn a_start_that_fails_keeps_the_app_open() {
    let mut mac = Mac::new(Language::English);
    mac.wait_for_sidebar("Stopped");
    mac.fake.world().run = Run::Crashes(3, "x: out of memory\n");
    mac.start("qwen3.5");
    mac.app.choose(Click::Quit);
    mac.app.click(EN.quit_when_ready);
    mac.wait_for_sidebar("Start failed");
    let html = mac.app.wait_until(|app| message(&app.html()).is_none());
    assert!(text_of(&html).contains("qwen3.5 was not started."));
    assert_eq!(mac.app.orders(), [Order::Show, Order::Show]);
}

/// Otherwise LM Studio would finish the load, and nobody would unload the model.
#[test]
fn quitting_waits_for_a_load_that_was_cancelled() {
    let programs = Programs {
        // On a busy Mac, a second may not be enough.
        late: Duration::from_secs(60),
        ..Programs::default()
    };
    let mut both = Both::with_programs(Language::English, programs);
    both.wait_for_sidebar("Stopped");
    both.studio.world().load = Load::Never;
    both.studio.world().cancelled = Cancelled::GoesOn(10);
    both.app.change_models(|models| models.select(MLX));
    both.app.click(EN.start);
    let is_loading = |calls: &[String]| calls.iter().any(|call| call.starts_with("load"));
    both.app
        .wait_for(|_| is_loading(&both.studio.world().calls));
    both.app.choose(Click::Quit);
    both.app.click(EN.cancel_and_quit);
    both.wait_for_sidebar("Stopped");
    // On a busy Mac, LM Studio may be done with the load by now, and the app has quit already.
    let has_quit = |app: &TestApp| app.orders().ends_with(&[Order::Quit]);
    if !has_quit(&both.app) {
        assert!(both.app.html().contains(EN.quits_soon));
        both.app.wait_until(has_quit);
    }
    let world = both.studio.world();
    let journal = world.journal.lock().unwrap().clone();
    let name = "llm-manager/gemma-4-26b";
    assert_eq!(journal, [format!("+ {name}"), format!("- {name}")]);
}

#[test]
fn unsaved_changes_are_never_lost_silently() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change(|state| state.learn_menu_bar());
        app.change_models(|models| models.edit(SMALL, Some("qwen3.5"), Input::Key));
        app.type_into("edit-notes", "new");

        // Closing the window keeps them.
        app.choose(Click::Close);
        app.choose(Click::Open);
        assert_eq!(app.orders(), [Order::Hide, Order::Show]);
        assert!(app.html().contains(r#"<form class="edit""#));

        let expected = format!(
            "{} {} {} {}",
            texts.unsaved_question,
            texts.lost_by_quitting,
            texts.keep_editing,
            texts.discard_and_quit
        );
        // The question of the form itself makes room, also on another screen.
        app.change_models(ModelsState::leave_form);
        app.change(|mut state| state.screen.set(Screen::Settings));
        let html = app.choose(Click::Quit);
        assert_eq!(message(&html), Some(expected));
        assert_eq!(text_of(&html).matches(texts.unsaved_question).count(), 1);
        assert_eq!(app.orders(), [Order::Show]);

        let html = app.click(texts.keep_editing);
        assert_eq!(message(&html), None);
        assert!(html.contains(r#"<form class="edit""#));
        assert_eq!(app.orders(), []);

        // One question after the other. The changes are only gone when the app is.
        run_small(&mut app);
        app.choose(Click::Quit);
        let html = app.click(texts.discard_and_quit);
        assert_eq!(message(&html), Some(asks(texts)));
        app.click(texts.dont_quit);
        app.change_window(|_| {});
        let is_changed = app.in_models(|models| models.editing.is_unsaved());
        assert!(is_changed);
        app.choose(Click::Quit);
        app.click(texts.discard_and_quit);
        assert_eq!(app.orders().last(), Some(&Order::Quit));
    }
}

#[test]
fn quitting_waits_until_the_form_is_saved() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    app.change_models(|models| models.edit(SMALL, Some("qwen3.5"), Input::Key));
    app.type_into("edit-notes", "new");
    app.click(EN.save);
    let is_saving = |step: &Step| *step == Step::Saving;
    let step = app.in_models(|models| models.editing.form.peek().as_ref().map(|f| f.step.clone()));
    assert!(step.as_ref().is_some_and(is_saving), "{step:?}");
    app.choose(Click::Quit);
    app.wait_until(|app| app.orders() == [Order::Quit]);
    assert_eq!(entry(&home, "qwen3.5").notes, "new");
}

#[test]
fn everything_else_waits_for_the_question() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    run_small(&mut app);
    app.change_memory(CRITICAL);
    app.change_server(|mut server| {
        server
            .consent
            .set(Some(Consent::Unload(instance(KEY, None))));
    });
    let html = app.choose(Click::Quit);
    let boxes = |html: &str| html.matches(r#"class="notice"#).count();
    assert_eq!(boxes(&html), 1);
    assert_eq!(message(&html), Some(asks(&EN)));
    let html = app.click(EN.dont_quit);
    assert_eq!(boxes(&html), 1);
    assert!(question(&html).unwrap().starts_with("Gemma 4 26B"));
}

#[test]
fn the_menus_open_the_right_screen() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    app.change_models(|models| models.select(SMALL));
    let html = app.choose(Click::Settings);
    assert!(shows(&html, EN.language_hint));
    // Opening changes neither the screen nor the selection.
    let html = app.choose(Click::Open);
    assert!(shows(&html, EN.language_hint));
    app.choose(Click::Show);
    assert_eq!(app.orders(), [Order::Show; 3]);
    let selected = app.in_models(ModelsState::selected_id);
    assert_eq!(selected.as_deref(), Some(SMALL));
    assert!(app.in_window(|window| *window.is_open.peek()));
}

pub fn preview(language: Language, write: impl Fn(&str, &str)) {
    let home = home_with_entries();
    let mut app = start(&home, language);
    show_stopped(&mut app);
    app.change_models(|models| models.select(SMALL));
    write("110-first-close", &app.choose(Click::Close));
    app.change_window(WindowState::stay);

    run_small(&mut app);
    write("111-quit-while-running", &app.choose(Click::Quit));
    app.change(|mut state| state.screen.set(Screen::Settings));
    write("112-quit-on-another-screen", &app.html());
    app.change(|mut state| state.screen.set(Screen::Models));
    app.change_window(WindowState::stay);

    app.change_server(|mut server| {
        server.seen.set(seen(State::Stopped, ""));
        server
            .action
            .set(starting(&home, "qwen3.5", Phase::Loading));
    });
    write("113-quit-while-loading", &app.choose(Click::Quit));
    app.click(language.texts().quit_when_ready);
    write("114-quits-when-ready", &app.html());
    app.change_window(WindowState::stay);

    show_stopped(&mut app);
    app.change_server(|mut server| server.action.set(None));
    app.change_models(|models| models.edit(SMALL, Some("qwen3.5"), Input::Key));
    app.type_into("edit-notes", "?");
    write("115-quit-with-unsaved-changes", &app.choose(Click::Quit));
    let question = app.in_window(|window| window.question.peek().clone());
    assert_eq!(question, Some(Question::Unsaved));

    write("116-menus", &menus(&home, language));
}

/// All menus as text, because only macOS can draw the real ones
fn menus(home: &TestHome, language: Language) -> String {
    let texts = language.texts();
    let mut app = start(home, language);
    let mut page = String::from("<main style=\"padding: 1.5rem\"><h1>Menus</h1>");
    let mut add = |title: &str, rows: &[Row]| {
        let lines = lines(rows).join("\n");
        page += &format!("<h2>{title}</h2><pre class=\"technical\">{lines}</pre>");
    };
    show_stopped(&mut app);
    add("Icon: empty", &app.menu_bar().rows);
    app.change_server(|mut server| {
        server.action.set(starting(home, "qwen3.5", Phase::Loading));
    });
    add("Icon: half full", &app.menu_bar().rows);
    app.change_server(|mut server| server.action.set(None));
    run_small(&mut app);
    add("Icon: full with a play sign", &app.menu_bar().rows);
    let own = download(1, "Qwen4-35B-A3B-UD-Q4_K_XL", Download::Loading);
    show(&mut app, vec![own]);
    add("Icon: the same during a download", &app.menu_bar().rows);
    app.change_memory(CRITICAL);
    add("Icon: full with a play sign, and !", &app.menu_bar().rows);
    for menu in app_menu::describe(texts, true) {
        if let Row::Menu(title, rows) = menu {
            add(title, &rows);
        }
    }
    page + "</main>"
}
