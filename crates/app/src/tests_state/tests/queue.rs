//! Several tests in one go, with simulated servers

use llm_core::registry::Runner;
use llm_core::trial::{Around, Former, Heat, Power};

use super::*;
use crate::testing::QUIET;

/// The question before the first test
const QUESTION: &str = r#"id="before-tests""#;

/// Opens the Tests screen and starts the tests of these models with clicks.
fn test(app: &mut TestApp, keys: &[&str]) -> String {
    app.change(|mut state| state.screen.set(Screen::Tests));
    let texts = app.texts();
    for key in keys {
        app.tick_named(&(texts.choose_key)(key));
    }
    app.click(texts.test)
}

/// Waits for the questions, and says yes to all of them. Returns their words.
fn agree(app: &mut TestApp) -> String {
    let html = app.wait_for(|html| html.contains(QUESTION));
    // The button below the table can have the same words.
    app.change_tests(TestsState::agree_to_all);
    assert!(is_testing(app));
    text_of(&html)
}

/// Which test is running, starting at 1
fn number(app: &TestApp) -> Option<usize> {
    app.in_server(|server| Some(server.test.peek().as_ref()?.position()?.0))
}

/// `+` for each model with a result, and else the first word about it
fn endings(app: &TestApp) -> Vec<&'static str> {
    app.in_tests(|tests| {
        let queue = tests.queue.peek();
        let turns = queue.iter().flat_map(|queue| &queue.turns);
        let ending = |turn: &Turn| match turn.ended.as_ref().map(|turn| &turn.tested.ending) {
            None => "waits",
            Some(Ending::Done { .. }) => "+",
            Some(Ending::Cancelled) => "cancelled",
            Some(Ending::Asks(_)) => "asks",
            Some(Ending::Failed(TrialError::Refused { .. })) => "refused",
            Some(_) => "failed",
        };
        turns.map(ending).collect()
    })
}

fn outcome(app: &TestApp) -> Option<Former> {
    app.in_tests(|tests| tests.queue.peek().as_ref()?.outcome.clone())
}

fn stored_keys(home: &TestHome) -> Vec<String> {
    let results = Results::load(&home.paths).unwrap().reports.into_iter();
    results.map(|report| report.subject.key).collect()
}

/// Everything that a queue may not change, apart from the results
fn files(home: &TestHome) -> [Vec<u8>; 3] {
    let paths = &home.paths;
    let files = [paths.selected_file(), paths.models_file(), paths.zsh_list()];
    files.map(|path| fs::read(path).unwrap())
}

/// `qwen3.8-mtp` runs before the tests.
fn with_former(language: Language) -> (Mac, FakeModel) {
    let (mut mac, model) = idle(language);
    mac.start("qwen3.8-mtp");
    let runs = match language {
        Language::German => "Läuft qwen3.8-mtp",
        Language::English => "Running qwen3.8-mtp",
    };
    mac.wait_for_sidebar(runs);
    mac.app
        .wait_until(|app| !app.in_server(|server| server.is_busy()));
    (mac, model)
}

/// The model from before runs again, and nobody has to select it.
fn assert_former_is_back(mac: &Mac) {
    assert!(mac.fake.world().is_ready());
    assert_eq!(selected(&mac.home), "qwen3.8-mtp");
}

#[test]
fn a_queue_needs_nobody_who_looks() {
    let (mut mac, model) = with_former(Language::English);
    model.breaks(Some("qwen3.8-27b"));
    let before = files(&mac.home);
    test(&mut mac.app, &["qwen3.5", "qwen3.8", "qwen4"]);
    mac.app.wait_for(|html| html.contains(QUESTION));
    // Nothing has happened yet, and all questions are in one place.
    assert_eq!((mac.fake.world().starts, is_testing(&mac.app)), (1, false));
    let asked = agree(&mut mac.app);
    assert!(asked.contains(&(EN.former_comes_back)("qwen3.8-mtp")));
    assert!(asked.contains("qwen4: The model needs"), "{asked}");

    mac.app.change(AppState::learn_menu_bar);
    mac.app.choose(Click::Close);
    assert_eq!(mac.app.orders(), [Order::Hide]);
    let mut seen: Vec<String> = Vec::new();
    while is_testing(&mac.app) {
        mac.app.pause(Duration::from_millis(20));
        let line = in_menu(&mac.app).unwrap();
        if seen.last() != Some(&line) {
            seen.push(line);
        }
    }
    // Nobody has clicked or drawn anything.
    for expected in [
        "Test 1 of 3, qwen3.5: ",
        "Test 2 of 3, qwen3.8: ",
        "Test 3 of 3, qwen4: ",
        "qwen3.8-mtp: Starts again",
    ] {
        let has_line = seen.iter().any(|line| line.starts_with(expected));
        assert!(has_line, "{expected:?} is not in {seen:?}");
    }
    let last = "Tests finished, 2 of 3 with a result";
    assert_eq!(seen.last().unwrap(), last);
    assert_eq!(mac.app.orders(), []);
    assert_eq!(endings(&mac.app), ["+", "refused", "+"]);
    assert_eq!(stored_keys(&mac.home), ["qwen3.5", "qwen4"]);
    assert_eq!(outcome(&mac.app), Some(Former::Started));
    assert_former_is_back(&mac);
    assert_eq!(files(&mac.home), before);

    // One click leads to the summary, and then the line has done its work.
    let html = mac.app.choose(Click::Test);
    let text = text_of(&html);
    assert!(html.contains("<h1>Tests</h1>") && text.contains(last));
    assert!(text.contains(&(EN.former_started)("qwen3.8-mtp")), "{text}");
    assert!(text.contains("Compute error."), "{text}");
    mac.app.wait_until(|app| in_menu(app).is_none());
    mac.app.click(EN.close);
    assert_eq!(endings(&mac.app), [""; 0]);
}

#[test]
fn without_a_question_the_tests_begin_at_once() {
    let (mut mac, _) = idle(Language::German);
    let before = files(&mac.home);
    test(&mut mac.app, &["qwen3.5", "qwen3.8"]);
    // A second click does nothing.
    mac.app.change_tests(|tests| {
        let first = tests.models.testable().swap_remove(0);
        tests.prepare(vec![(first.wish, first.model)]);
    });
    mac.app.wait_until(is_testing);
    let html = mac.app.wait_until(|app| !is_testing(app));
    assert_eq!(endings(&mac.app), ["+", "+"]);
    assert!(text_of(&html).contains(&(DE.tests_done)(2, 2)));
    assert_eq!(outcome(&mac.app), Some(Former::AsBefore));
    // Nothing ran before, so nothing runs now.
    assert_eq!(mac.fake.world().pid, None);
    assert_eq!(files(&mac.home), before);
    // Both are still chosen, although they are in the table now.
    let html = mac.app.click(DE.compare);
    assert!(text_of(&html).contains(DE.about_comparison));
}

#[test]
fn one_test_or_all_of_them_end_with_a_click() {
    let (mut mac, model) = with_former(Language::German);
    let before = files(&mac.home);
    *model.silent() = Some("tool");
    test(&mut mac.app, &["qwen3.5", "qwen3.8", "qwen4"]);
    agree(&mut mac.app);
    mac.app.wait_until(|app| is_in(app, "tool"));
    let line = in_menu(&mac.app).unwrap();
    assert!(line.starts_with("Test 1 von 3, qwen3.5: "), "{line}");
    mac.app.click(DE.cancel_this_test);
    let html = mac
        .app
        .wait_until(|app| number(app) == Some(2) && is_in(app, "tool"));
    assert!(text_of(&html).contains(DE.turn_cancelled));

    mac.app.click(DE.cancel_all_tests);
    let html = mac.app.wait_until(|app| !is_testing(app));
    assert_eq!(endings(&mac.app), ["cancelled"; 3]);
    assert!(text_of(&html).contains(DE.tests_cancelled));
    // Whoever cancels them needs no line about it.
    assert_eq!((in_menu(&mac.app), stored(&mac.home)), (None, 0));
    assert_former_is_back(&mac);
    assert_eq!(files(&mac.home), before);
}

#[test]
fn a_question_that_comes_up_later_leaves_models_out() {
    let mut both = Both::new(Language::English);
    let model = FakeModel::default();
    both.studio.outside(|world| {
        world.talk = Some(model.chat(Dialect::LmStudio).talk());
        world.thinking = Some(r#"["off","on"]"#);
    });
    let files = ["qwen3.5", "qwen3.8"].map(|key| match both.app.entry(key).runner {
        Runner::LlamaCpp { file } | Runner::Splash { file } => (key.to_owned(), file),
        Runner::LmStudio { .. } => unreachable!(),
    });
    both.mac.outside(|world| {
        world.run = Run::Loads(1);
        world.talk = Some(model.chat(Dialect::LlamaServer).talk());
        world.files = files.into();
        let alias = ("qwen3.8".to_owned(), "qwen3.8-27b".to_owned());
        world.aliases.extend([alias]);
    });
    *model.silent() = Some("tool");
    test(&mut both.app, &["qwen3.5", "qwen3.8", "gemma-4-26b"]);
    both.app.wait_until(|app| is_in(app, "tool"));
    // Somebody loads a model in LM Studio. Nobody has agreed to unload it.
    both.studio
        .outside(|world| world.load("qwen3.5-9b", "qwen3.5-9b", Some(8192)));
    both.app.change_tests(TestsState::cancel_one);
    *model.silent() = None;
    let html = both.app.wait_until(|app| !is_testing(app));
    assert_eq!(endings(&both.app), ["cancelled", "asks", "asks"]);
    assert_eq!(both.studio.world().loaded(), ["qwen3.5-9b"]);
    // The reason is in the summary, and nothing waits for an answer.
    let text = text_of(&html);
    assert!(text.contains(EN.why_turn_asks), "{text}");
    let is_asked = both.app.in_server(|server| server.consent.peek().is_some());
    assert!(!is_asked);

    // Now it is there from the beginning, so the question comes before the first test.
    both.app.change_tests(TestsState::close_summary);
    both.app.click(EN.test);
    let html = both.app.wait_for(|html| html.contains(QUESTION));
    assert!(text_of(&html).contains(EN.not_loaded_again));
    both.app.click(EN.unload_and_test);
    both.app.wait_until(|app| !is_testing(app));
    assert_eq!(endings(&both.app), ["+", "+", "+"]);
    assert_eq!(both.studio.world().loaded(), [""; 0]);
}

#[test]
fn another_model_can_take_over_the_whole_queue() {
    let (mut mac, model) = with_former(Language::German);
    *model.silent() = Some("long text");
    test(&mut mac.app, &["qwen3.5", "qwen3.8"]);
    agree(&mut mac.app);
    mac.app.wait_until(|app| is_in(app, "long text"));
    mac.app.change(|mut state| state.screen.set(Screen::Models));
    let html = mac.start("qwen4");
    let asked = question(&html).unwrap();
    assert!(asked.contains(DE.queue_is_running), "{asked}");
    assert!(asked.contains(&(DE.end_queue_and_start_question)("qwen4")));
    // No: everything goes on.
    mac.app.click(DE.keep_testing);
    assert!(is_in(&mac.app, "long text"));

    mac.start("qwen4");
    mac.app.click(DE.end_queue_and_start);
    mac.wait_for_sidebar("Läuft qwen4");
    assert_eq!(selected(&mac.home), "qwen4");
    // The model from before would only have been in its way.
    let calls = mac.fake.world().calls.clone();
    let starts = calls.iter().filter(|call| *call == "kickstart").count();
    assert_eq!((starts, stored(&mac.home)), (3, 0), "{calls:?}");
}

#[test]
fn stopping_the_tested_model_ends_the_whole_queue() {
    let (mut mac, model) = with_former(Language::English);
    *model.silent() = Some("job");
    test(&mut mac.app, &["qwen3.5", "qwen3.8"]);
    agree(&mut mac.app);
    mac.app.wait_until(|app| is_in(app, "job"));
    mac.wait_for_sidebar("Running qwen3.5");
    mac.app.choose(Click::End);
    mac.app.change(|mut state| state.screen.set(Screen::Models));
    mac.app.click(EN.end_queue_and_stop);
    mac.app.wait_until(|app| !is_testing(app));
    mac.wait_for_sidebar("Stopped");
    assert_eq!(mac.fake.world().pid, None);
    assert_eq!(selected(&mac.home), "qwen3.8-mtp");
}

#[test]
fn quitting_asks_once_for_all_tests() {
    let (mut mac, model) = idle(Language::German);
    let before = files(&mac.home);
    *model.silent() = Some("tool");
    test(&mut mac.app, &["qwen3.5", "qwen3.8"]);
    mac.app.wait_until(|app| is_in(app, "tool"));
    let html = mac.app.choose(Click::Quit);
    let asks = format!(
        "{} {} {}",
        DE.quit_while_queue, DE.dont_quit, DE.end_queue_and_quit
    );
    assert_eq!(message(&html).unwrap(), asks);
    mac.app.click(DE.dont_quit);
    assert!(is_in(&mac.app, "tool"));

    mac.app.orders();
    mac.app.choose(Click::Quit);
    mac.app.click(DE.end_queue_and_quit);
    let mut orders = mac.app.orders();
    while orders.last() != Some(&Order::Quit) {
        mac.app.pause(Duration::from_millis(20));
        orders.extend(mac.app.orders());
    }
    assert_eq!(orders, [Order::Show, Order::Quit]);
    assert_eq!((mac.fake.world().pid, stored(&mac.home)), (None, 0));
    assert_eq!(files(&mac.home), before);
}

#[test]
fn quitting_brings_the_model_from_before_back() {
    let (mut mac, model) = with_former(Language::English);
    let before = files(&mac.home);
    *model.silent() = Some("long text");
    test(&mut mac.app, &["qwen3.5", "qwen3.8"]);
    agree(&mut mac.app);
    mac.app.wait_until(|app| is_in(app, "long text"));
    mac.app.choose(Click::Quit);
    mac.app.click(EN.end_queue_and_quit);
    // It goes on running after the end of the app, so the app says so.
    let stays = (EN.quit_while_running)("qwen3.8-mtp");
    mac.app
        .wait_for(|html| message(html).is_some_and(|text| text.starts_with(&stays)));
    assert_former_is_back(&mac);
    assert_eq!(files(&mac.home), before);
}

/// macOS ends the app without asking it.
#[test]
fn the_end_of_the_app_ends_the_whole_queue() {
    let (mut mac, model) = idle(Language::English);
    let before = files(&mac.home);
    *model.silent() = Some("job");
    test(&mut mac.app, &["qwen3.5", "qwen3.8"]);
    mac.app.wait_until(|app| is_in(app, "job"));
    // No task of the app runs during this.
    mac.app.in_tests(TestsState::end);
    assert_eq!((mac.fake.world().pid, stored(&mac.home)), (None, 0));
    assert_eq!(files(&mac.home), before);
}

#[test]
fn a_weak_battery_is_a_hint_and_a_warm_mac_makes_the_next_one_wait() {
    let battery = |charge| {
        Some(Power {
            is_battery: true,
            charge: Some(charge),
        })
    };
    let around = Arc::new(Mutex::new(Around {
        power: battery(24),
        ..QUIET
    }));
    let mut programs = Programs::default();
    programs.tests.surroundings = Some(Surroundings::new({
        let around = Arc::clone(&around);
        move || *around.lock().unwrap()
    }));
    let (mut mac, model) = idle_with(Language::German, programs);
    *model.silent() = Some("job");
    test(&mut mac.app, &["qwen3.5", "qwen3.8"]);
    let asked = agree(&mut mac.app);
    assert!(asked.contains(&(DE.low_battery)(24)), "{asked}");

    // The battery gets even weaker, which stops nothing, and the Mac is warm after the first test.
    mac.app.wait_until(|app| is_in(app, "job"));
    *around.lock().unwrap() = Around {
        power: battery(9),
        heat: Some(Heat::Serious),
        ..QUIET
    };
    *model.silent() = Some("tool");
    mac.app.change_tests(TestsState::cancel_one);
    let waits = format!("Test 2 von 2, qwen3.8: {}", DE.waits_for_cool_mac);
    let html = mac
        .app
        .wait_until(|app| in_menu(app).as_ref() == Some(&waits));
    assert!(text_of(&html).contains(DE.heat_rest_hint));
    assert!(sidebar(&html).unwrap().contains(DE.waits_for_cool_mac));

    around.lock().unwrap().heat = Some(Heat::Normal);
    mac.app.wait_until(|app| is_in(app, "tool"));
    mac.app.change_tests(TestsState::cancel);
    mac.app.wait_until(|app| !is_testing(app));
}

#[test]
fn every_step_between_the_tests_has_its_words() {
    let home = home_with_entries();
    let keys = ["qwen3.5", "qwen3.8", "qwen4"];
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_tests(|mut tests| {
            let turns = keys.map(|key| (key, None));
            tests.queue.set(Some(super::queue(&turns, Some("gemma"))));
        });
        let (memory, heat) = (texts.memory_rest_hint, texts.heat_rest_hint);
        for (pause, stage, hint) in [
            (
                Pause::Rests(Rest::Memory),
                texts.waits_for_memory,
                Some(memory),
            ),
            (
                Pause::Rests(Rest::Heat),
                texts.waits_for_cool_mac,
                Some(heat),
            ),
            (Pause::StartsFormer, texts.starts_former, None),
        ] {
            let mut testing = in_queue(1, &keys, None);
            testing.in_queue.as_mut().unwrap().pause = Some(pause);
            show(&mut app, Some(testing));
            let line = in_menu(&app).unwrap();
            let expected = match hint {
                Some(_) => format!("{}, qwen3.8: {stage}", (texts.test_of)(2, 3)),
                None => format!("gemma: {stage}"),
            };
            assert_eq!(line, expected);
            // One click in the menu leads to the screen with more about it.
            let html = app.choose(Click::Test);
            let text = text_of(&html);
            assert!(text.contains(stage) && text.contains(texts.mac_stays_awake));
            assert!(hint.is_none_or(|hint| text.contains(hint)), "{text}");
            // Nothing is left to cancel while the model from before starts.
            assert_eq!(text.contains(texts.cancel_all_tests), hint.is_some());
            app.change(|mut state| state.screen.set(Screen::Find));
        }
    }
}

#[test]
fn a_former_model_that_does_not_start_has_a_message() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change(|mut state| state.screen.set(Screen::Tests));
        let mut over = super::queue(&[("qwen3.5", None), ("qwen3.8", None)], Some("gemma"));
        let failure = Failure::from(Reason::NotStopped);
        over.outcome = Some(Former::NotStarted(failure));
        let html = app.change_tests(|mut tests| tests.queue.set(Some(over)));
        let text = text_of(&html);
        assert!(text.contains(&(texts.former_not_started)("gemma")));
        assert!(text.contains(texts.why_not_stopped));
    }
}
