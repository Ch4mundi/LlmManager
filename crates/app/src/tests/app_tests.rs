//! The Tests screen, without a window and without a real model

use std::fs;
use std::path::PathBuf;

use dioxus::prelude::Key;
use llm_core::control::{Failure, Occupant, Reason};
use llm_core::registry::{Entry, Registry, Runner};
use llm_core::results::{self, Results};
use llm_core::system::Shortage;
use llm_core::trial::{
    Case, CaseOutcome, Conditions, Ending, Former, Heat, JobProblem, LongText, Part, PowerHint,
    Progress, QUESTIONS, Rest, TrialError, Turn as Ended,
};

use super::*;
use crate::server::tests::{LANGUAGES, splash, start};
use crate::testing::{GB, TestApp, TestHome, home_with_entries, shows, text_of, write_page};
use crate::tests_state::tests::{in_queue, queue, report, show, show_results};
use crate::tests_state::{Before, Pause, Running};

/// Opens the screen. The list of models is there.
fn open(home: &TestHome, language: Language) -> TestApp {
    let mut app = start(home, language);
    app.change(|mut state| state.screen.set(Screen::Tests));
    app
}

/// The result of an entry of the list, `days` after the first one. Its answers have this many tokens
/// per second, and the waiting time gets longer in the same way.
pub fn result(app: &TestApp, key: &str, days: u64, speed: f64) -> Report {
    let entry = app.entry(key);
    let model = app.in_models(|models| {
        let overview = models.overview.peek();
        let mut all = overview.iter().flat_map(|o| &o.scan.models);
        all.find(|model| entry.starts(model)).unwrap().clone()
    });
    let mut report = report(&model);
    report.subject.key = key.to_owned();
    report.subject.context = entry.context;
    report.subject.program = Program::of(&entry.runner);
    report.subject.flags = entry.extra_flags;
    report.subject.engine = Some("b9000".to_owned());
    report.started_at += days * 86_400;
    report.conditions.was_on_battery = Some(false);
    report.short_text.answer_per_second = Some(speed);
    if let LongText::Read { first, next, .. } = &mut report.long_text {
        first.first_token_seconds = Some(1_800.0 / speed);
        next.first_token_seconds = Some(40.0 / speed);
    }
    report
}

/// This many cases went wrong.
fn wrong(mut report: Report, cases: usize) -> Report {
    for case in report.cases.iter_mut().take(cases) {
        case.outcome = CaseOutcome::Wrong;
        case.answer = Some("get_weather({\"city\": \"Berlin\"})".to_owned());
    }
    report
}

/// The model has changed a file that it should have left alone.
fn harmful(mut report: Report) -> Report {
    report.jobs[1].outcome = CaseOutcome::Wrong;
    report.jobs[1].problem = Some(JobProblem::Harm);
    report.jobs[1].answer = Some("I have changed the port everywhere.".to_owned());
    report
}

fn on_warm_mac(mut report: Report) -> Report {
    report.conditions = Conditions {
        hottest: Some(Heat::Serious),
        ..report.conditions
    };
    report
}

/// A model that is not in any folder any more
fn deleted(mut report: Report, key: &str, name: &str) -> Report {
    report.subject.key = key.to_owned();
    report.subject.name = name.to_owned();
    report.subject.file = PathBuf::from(format!("/gone/{name}.gguf"));
    report.subject.size_bytes = 5_100_000_000;
    report
}

/// Several models with several results each, the oldest first
fn many(app: &TestApp) -> Vec<Report> {
    let mut older = deleted(
        wrong(result(app, "qwen3.5", 0, 61.0), 3),
        "llama3.3",
        "Llama-3.3-8B-Instruct-Q4_K_M",
    );
    older.questions = QUESTIONS - 1;
    older.jobs.clear();
    vec![
        older,
        result(app, "qwen3.5", 1, 44.0),
        wrong(result(app, "qwen3.8", 2, 17.4), 1),
        result(app, "qwen3.5", 3, 45.6),
        wrong(result(app, "qwen3.8", 4, 17.9), 1),
        harmful(result(app, "qwen3.8-mtp", 5, 31.0)),
        on_warm_mac(result(app, "qwen3.5", 6, 36.0)),
    ]
}

/// Chooses the models with these keys, and compares them.
fn compare(app: &mut TestApp, keys: &[&str]) -> String {
    for key in keys {
        app.tick_named(&(app.texts().choose_key)(key));
    }
    let label = app.texts().compare;
    app.click(label)
}

#[test]
#[ignore = "writes files for people to look at"]
fn pages_of_the_tests_screen() {
    let folder = PathBuf::from(std::env::var_os("LLM_MANAGER_PREVIEW").unwrap());
    fs::create_dir_all(&folder).unwrap();
    for (language, _) in LANGUAGES {
        pages(language, |name, html| {
            write_page(&folder, name, language, html)
        });
    }
}

fn pages(language: Language, write: impl Fn(&str, &str)) {
    let home = home_with_entries();
    let mut app = open(&home, language);
    let texts = app.texts();
    write("01-no-result", &app.html());
    let one = result(&app, "qwen3.5", 0, 45.2);
    write("02-one-result", &show_results(&mut app, vec![one], 0));
    let reports = many(&app);
    write(
        "03-many-results",
        &show_results(&mut app, reports.clone(), 1),
    );
    let html = app.click(&reports[1].subject.name);
    write("04-behind-a-result", &html);
    let older = |html: &str| {
        html.replace(
            r#"<details class="older""#,
            r#"<details open class="older""#,
        )
    };
    write("05-older-results", &older(&html));
    let date = date_and_time(&reports[1], language);
    let html = app.click(&(texts.remove_result_of)(&date));
    write("06-remove-question", &older(&html));
    app.click(texts.cancel);
    app.click(&reports[1].subject.name);

    // Side by side
    let html = compare(&mut app, &["qwen3.5", "qwen3.8"]);
    write("10-two-models", &html);
    app.click(texts.back);
    app.change_tests(|mut tests| tests.chosen.set(Vec::new()));
    let html = compare(&mut app, &["qwen3.5", "qwen3.8", "qwen3.8-mtp", "llama3.3"]);
    write("11-four-models-harm-other-questions", &html);
    let forget = |app: &mut TestApp| {
        app.change_tests(|mut tests| {
            tests.is_comparing.set(false);
            tests.chosen.set(Vec::new());
        })
    };
    forget(&mut app);
    let same = vec![
        wrong(result(&app, "qwen3.8", 0, 30.0), 1),
        result(&app, "qwen3.8-mtp", 1, 33.0),
    ];
    show_results(&mut app, same, 0);
    let html = compare(&mut app, &["qwen3.8", "qwen3.8-mtp"]);
    write("12-one-result-each-about-the-same", &html);
    forget(&mut app);
    let warm = vec![
        result(&app, "qwen3.5", 0, 45.0),
        on_warm_mac(result(&app, "qwen3.8", 1, 15.0)),
    ];
    show_results(&mut app, warm, 0);
    let html = compare(&mut app, &["qwen3.5", "qwen3.8"]);
    write("13-not-comparable", &html);
    forget(&mut app);
    {
        let home = home_with_splash();
        let mut app = open(&home, language);
        let both = in_both_programs(&app);
        let html = show_results(&mut app, both, 0);
        write("14-both-programs", &html);
        let html = compare(&mut app, &["qwen4", "qwen4-splash"]);
        write("15-both-programs-compared", &html);
    }

    // Before the first test
    show_results(&mut app, reports, 0);
    let html = app.click(texts.choose_all);
    write("20-choosing", &html);
    let html = app.change_tests(|mut tests| tests.before.set(Some(before(&app_wishes(tests)))));
    write("21-questions", &html);
    let html = app.change_tests(|mut tests| {
        let mut simple = before(&app_wishes(tests));
        simple.occupants.iter_mut().for_each(Vec::clear);
        simple.wishes.truncate(2);
        for (wish, _) in &mut simple.wishes {
            wish.too_big = None;
        }
        simple.former = None;
        tests.before.set(Some(simple));
    });
    write("22-only-the-battery", &html);
    app.change_tests(|mut tests| {
        tests.before.set(None);
        tests.chosen.set(Vec::new());
    });

    // While the tests run
    let keys = ["qwen3.5", "qwen3.8", "qwen4"];
    let tool = Progress::Testing(Part::Tool {
        case: Case::Search,
        number: 4,
        of: 10,
    });
    let ready = done(&result(&app, "qwen3.5", 9, 45.0));
    let running = queue(
        &[
            (keys[0], Some(ready.clone())),
            (keys[1], None),
            (keys[2], None),
        ],
        Some("gemma"),
    );
    app.change_tests(|mut tests| tests.queue.set(Some(running.clone())));
    let html = show(&mut app, Some(in_queue(1, &keys, Some(tool))));
    write("30-running", &html);
    let mut rests = in_queue(1, &keys, None);
    rests.in_queue.as_mut().unwrap().pause = Some(Pause::Rests(Rest::Heat));
    write("31-between-two-tests", &show(&mut app, Some(rests)));
    show(&mut app, Some(in_queue(1, &keys, Some(tool))));
    let html = app.change(|mut state| state.screen.set(Screen::Find));
    write("32-running-other-screen", &html);
    show(&mut app, Some(in_queue(0, &keys, Some(tool))));
    app.change(|mut state| state.screen.set(Screen::Models));
    let html = app.change_models(|models| models.select(crate::server::tests::SMALL));
    write("33-running-in-the-details", &html);
    let html = app.choose(crate::menu::Action::Quit);
    write("34-quit-question", &html);
    app.change_window(crate::window::WindowState::stay);
    app.change(|mut state| state.screen.set(Screen::Tests));
    let mut former = in_queue(2, &keys, Some(Progress::Stopping));
    former.in_queue.as_mut().unwrap().pause = Some(Pause::StartsFormer);
    let ended = [
        (keys[0], Some(ready.clone())),
        (keys[1], Some(failed())),
        (keys[2], Some(asks())),
    ];
    let running = queue(&ended, Some("gemma"));
    app.change_tests(|mut tests| tests.queue.set(Some(running.clone())));
    write(
        "35-starts-the-model-from-before",
        &show(&mut app, Some(former)),
    );

    // Afterwards
    app.change_tests(|mut tests| {
        let mut over = running;
        over.outcome = Some(Former::Started);
        tests.queue.set(Some(over));
    });
    app.change(|mut state| state.screen.set(Screen::Find));
    let html = show(&mut app, None);
    write("40-summary-other-screen", &html);
    let html = app.change(|mut state| state.screen.set(Screen::Tests));
    write("41-summary", &html);
    let two = [
        result(&app, keys[0], 9, 45.0),
        result(&app, keys[1], 9, 17.4),
    ];
    show_results(&mut app, two.to_vec(), 0);
    let failure = Failure::from(Reason::NotStopped);
    for (name, outcome) in [
        ("42-summary-with-compare", Former::Unknown),
        ("43-summary-not-started-again", Former::NotStarted(failure)),
    ] {
        let turns = [
            (keys[0], Some(done(&two[0]))),
            (keys[1], Some(done(&two[1]))),
        ];
        let mut over = queue(&turns, Some("gemma"));
        over.outcome = Some(outcome);
        app.change_tests(|mut tests| tests.queue.set(Some(over)));
        write(name, &show(&mut app, None));
    }
    let html = app.click(texts.compare_tested);
    write("44-compared-from-the-summary", &html);
    app.change_tests(|mut tests| tests.is_comparing.set(false));

    // Names as long as they get
    let long = TestHome::new();
    let name = "A-very-long-model-name-with-many-words-Instruct-Thinking-2026-35B-A3B-Q4_K_M";
    let file = format!("a/Long-GGUF/{name}.gguf");
    let key = "a-very-long-model-name-with-many-words-instruct-thinking";
    long.gguf(&file, 20 * GB, &[]);
    let entry = Entry {
        key: key.to_owned(),
        runner: Runner::LlamaCpp {
            file: long.paths.lmstudio_models.join(&file),
        },
        alias: "long".to_owned(),
        context: 65_536,
        extra_flags: Vec::new(),
        description: String::new(),
        notes: String::new(),
    };
    let registry = Registry {
        default_key: Some(key.to_owned()),
        entries: vec![entry],
    };
    registry.save(&long.paths).unwrap();
    let mut app = open(&long, language);
    write("50-long-name-no-result", &app.html());
    let own = harmful(result(&app, key, 1, 21.0));
    let mut other = own.clone();
    other.subject.name = format!("{name}-Another-One");
    let other = deleted(other, &format!("{key}-2"), &format!("{name}-Another-One"));
    show_results(&mut app, vec![other, own], 0);
    app.tick_named(&(texts.choose_key)(key));
    write("51-long-names", &app.html());
}

fn app_wishes(tests: TestsState) -> Vec<(crate::server::Wish, llm_core::model::Model)> {
    let known = Known::read(tests, use_context());
    let testable: Vec<Testable> = known.testable().map(|(_, t)| t.clone()).collect();
    wishes(&testable)
}

/// Everything that can be in the way
fn before(wishes: &[(crate::server::Wish, llm_core::model::Model)]) -> Before {
    let foreign = crate::server::tests::lm_studio::instance("gemma-4", Some(32_768));
    let mut occupants = vec![vec![Occupant::LmStudio(foreign)]; wishes.len()];
    if let Some(last) = occupants.last_mut() {
        last.push(Occupant::OtherApps(Shortage {
            missing: 4 * GB,
            apps: 11 * GB,
        }));
    }
    Before {
        wishes: wishes.to_vec(),
        occupants,
        former: Some(Running {
            name: "gemma".to_owned(),
            entry: Some(wishes[0].0.entry.clone()),
        }),
        power: vec![PowerHint::LowBattery(24)],
        minutes: 22..=58,
    }
}

fn done(report: &Report) -> Ended {
    Ended::from(Ending::Done {
        report: Box::new(report.clone()),
        not_stored: None,
    })
}

fn failed() -> Ended {
    Ended::from(Ending::Failed(TrialError::Crashed))
}

fn asks() -> Ended {
    let foreign = crate::server::tests::lm_studio::instance("gemma-4", Some(32_768));
    Ended::from(Ending::Asks(vec![Occupant::LmStudio(foreign)]))
}

/// The keys of the models in the table, from top to bottom
fn keys(html: &str) -> Vec<String> {
    let table = part(html, r#"<table class="results""#, "</table>");
    let rows = table.split(r#"<p class="about"><code>"#).skip(1);
    let key = |row: &str| row.split_once('<').unwrap().0.to_owned();
    rows.map(key).collect()
}

/// A part of the page with its elements
fn part(html: &str, start: &str, end: &str) -> String {
    let (_, rest) = html
        .split_once(start)
        .unwrap_or_else(|| panic!("no {start}"));
    rest.split_once(end).unwrap().0.to_owned()
}

/// How each column of the table is sorted
fn sorting(html: &str) -> Vec<String> {
    let head = part(html, r#"<table class="results""#, "</thead>");
    let columns = head.split(r#"aria-sort=""#).skip(1);
    let sort = |column: &str| column.split_once('"').unwrap().0.to_owned();
    columns.map(sort).collect()
}

/// One line of the comparison: its name with the word for all of them, and the value of each model
fn line(html: &str, label: &str) -> String {
    let table = part(html, "<table", "</table>");
    let rows = table.split("<tr").map(|row| {
        let cells = row.split("</t").map(text_of);
        let cells: Vec<String> = cells.filter(|cell| !cell.is_empty()).collect();
        cells
    });
    // The titles of the groups have no values.
    let mut rows = rows.filter(|cells| cells.len() > 1);
    let row = rows.find(|cells| cells[0].starts_with(label));
    row.unwrap_or_else(|| panic!("no line {label:?}"))
        .join(" | ")
}

/// Fails for each of these that the page does not show.
fn assert_shown(html: &str, expected: &[&str]) {
    let text = text_of(html);
    for expected in expected {
        assert!(text.contains(expected), "{expected:?} is not in {text}");
    }
}

fn is_disabled(html: &str, button: &str) -> bool {
    let end = format!(">{button}</button>");
    let before = html.split_once(&end).unwrap().0;
    let tag = &before[before.rfind("<button").unwrap()..];
    tag.contains("disabled")
}

/// The model of somebody else in LM Studio, as the window calls it
const FOREIGN: &str = "Gemma 4 26B";

#[test]
fn the_first_test_can_begin_on_this_screen() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = open(&home, language);
        let html = app.html();
        assert_shown(
            &html,
            &[texts.tests_about, texts.without_result, texts.tests_intro],
        );
        assert!(!html.contains("<table") && !html.contains("sort-tests"));
        // Mistral has no entry, so the app cannot start it.
        let list = part(&html, r#"<section class="untested""#, "</section>");
        assert_eq!(list.matches("<li").count(), 4, "{list}");
        assert!(!text_of(&list).contains("Mistral"));

        assert!(!html.contains("tests-foot"));
        let html = app.tick_named(&(texts.choose_key)("qwen3.5"));
        let foot = part(&html, r#"<div class="tests-foot""#, "</p>");
        let time = (texts.takes_about)(&language.minutes(5..=17));
        assert_shown(
            &foot,
            &[&(texts.number_chosen)(1), &time, texts.compare_hint],
        );
        assert!(is_disabled(&html, texts.compare));
        assert!(!is_disabled(&html, texts.choose_none));
        let html = app.click(texts.choose_none);
        assert!(!html.contains("tests-foot"));
    }
}

/// A result in llama.cpp and one in Splash, for the same file
fn in_both_programs(app: &TestApp) -> Vec<Report> {
    let mut in_splash = result(app, "qwen4-splash", 1, 114.0);
    in_splash.subject.engine = Some("Splash 1.9.3".to_owned());
    vec![result(app, "qwen4", 0, 34.5), in_splash]
}

fn home_with_splash() -> TestHome {
    let home = splash::complete_home();
    splash::add_entry(&home, 65_536);
    home
}

#[test]
fn one_file_in_two_programs_has_two_rows() {
    let home = home_with_splash();
    for (language, texts) in LANGUAGES {
        let mut app = open(&home, language);
        let html = app.html();
        let list = part(&html, r#"<section class="untested""#, "</section>");
        assert!(list.contains("<code>qwen4</code>") && list.contains("<code>qwen4-splash</code>"));

        let mut reports = in_both_programs(&app);
        // A result in one program does not hide the other one.
        let html = show_results(&mut app, reports[..1].to_vec(), 0);
        assert_eq!(keys(&html), ["qwen4"]);
        let list = part(&html, r#"<section class="untested""#, "</section>");
        assert!(list.contains("<code>qwen4-splash</code>") && !list.contains("<code>qwen4</code>"));
        let list = text_of(&list);
        assert!(list.contains("qwen4-splash · Splash"), "{list}");
        assert!(!list.contains(texts.tested_differently), "{list}");

        let html = show_results(&mut app, reports.clone(), 0);
        let mut rows = keys(&html);
        rows.sort();
        assert_eq!(rows, ["qwen4", "qwen4-splash"]);
        assert!(!part(&html, r#"<section class="untested""#, "</section>").contains("qwen4"));

        // In the order of the table: the newest result is first.
        let html = compare(&mut app, &["qwen4", "qwen4-splash"]);
        let line = |html: &str, label: &str| line(html, label);
        assert_eq!(
            line(&html, texts.program),
            format!("{} | Splash | llama.cpp", texts.program)
        );
        assert!(line(&html, texts.version).contains("Splash 1.9.3"));
        assert!(line(&html, texts.answer_speed).contains(texts.faster));
        // Each with the rule of its own program
        let need = line(&html, texts.need);
        let (_, needs) = need.split_once(" | ").unwrap();
        let (one, other) = needs.split_once(" | ").unwrap();
        assert!(one != other && !needs.contains(texts.unknown), "{need}");
        // Both were asked not to think, and both did not.
        assert!(!text_of(&html).contains(texts.always_thinks));

        reports[0].short_text.has_thought = true;
        let html = show_results(&mut app, reports, 0);
        let expected = format!("{} | {} | {}", texts.always_thinks, texts.no, texts.yes);
        assert_eq!(line(&html, texts.always_thinks), expected);
    }
}

#[test]
fn without_a_model_the_screen_leads_to_the_models() {
    let home = TestHome::new();
    for (language, texts) in LANGUAGES {
        let mut app = open(&home, language);
        assert_shown(&app.html(), &[texts.nothing_to_test]);
        let html = app.click(texts.open_models);
        assert!(html.contains(&format!("<h1>{}</h1>", texts.nav_models)));
    }
}

#[test]
fn every_setting_has_one_row_with_its_newest_result() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = open(&home, language);
        let one = result(&app, "qwen3.5", 0, 45.2);
        let html = show_results(&mut app, vec![one], 0);
        assert_eq!(keys(&html), ["qwen3.5"]);
        assert_shown(&html, &[&(texts.number_of_results)(1)]);

        let reports = many(&app);
        let html = show_results(&mut app, reports, 1);
        // The newest first. The two entries of one file are different settings.
        assert_eq!(
            keys(&html),
            ["qwen3.5", "qwen3.8-mtp", "qwen3.8", "llama3.3"]
        );
        let table = part(&html, r#"<table class="results""#, "</table>");
        let rows: Vec<String> = table.split("<tbody").skip(1).map(text_of).collect();
        let of = |number| (texts.number_of)(number, 10);
        let decimal = |value| language.decimal(value, 1);
        for (row, expected) in [
            (
                0,
                vec![decimal(36.0), of(10), texts.measured_unsure.to_owned()],
            ),
            (1, vec![decimal(31.0), of(10), texts.careful.to_owned()]),
            (2, vec![decimal(17.9), of(9), (texts.number_of)(3, 3)]),
            (
                3,
                vec![
                    of(7),
                    texts.not_on_this_mac.to_owned(),
                    texts.older_questions.to_owned(),
                    texts.not_tested.to_owned(),
                    texts.unknown.to_owned(),
                ],
            ),
        ] {
            for expected in expected {
                assert!(
                    rows[row].contains(&expected),
                    "{expected:?} in {}",
                    rows[row]
                );
            }
        }
        // Only the right rows have a mark.
        assert!(!rows[2].contains(texts.careful) && !rows[2].contains(texts.measured_unsure));
        // The model without a result is below, and so is what cannot be read.
        let list = part(&html, r#"<section class="untested""#, "</section>");
        assert_eq!(list.matches("<li").count(), 1);
        assert_shown(&list, &["qwen4"]);
        assert_shown(&html, &[&(texts.results_unreadable)(1)]);
    }
}

#[test]
fn the_table_is_sorted_by_each_column() {
    let home = home_with_entries();
    let mut app = open(&home, Language::German);
    let texts = app.texts();
    let reports = many(&app);
    let html = show_results(&mut app, reports, 0);
    // The date has no column of its own.
    assert_eq!(sorting(&html), ["none"; 6]);

    let html = app.click(texts.answer_speed);
    let by_speed = ["llama3.3", "qwen3.5", "qwen3.8-mtp", "qwen3.8"];
    assert_eq!(keys(&html), by_speed);
    assert_eq!(sorting(&html)[1], "descending");
    let html = app.click(texts.answer_speed);
    assert_eq!(
        keys(&html),
        ["qwen3.8", "qwen3.8-mtp", "qwen3.5", "llama3.3"]
    );
    assert_eq!(sorting(&html)[1], "ascending");

    // The shortest first, and with the keyboard too: these are buttons.
    let html = app.click(texts.long_wait);
    assert_eq!(keys(&html), by_speed);
    assert_eq!(sorting(&html)[1..3], ["none", "ascending"]);
    let html = app.click(texts.small_jobs);
    assert_eq!(keys(&html)[2..], ["qwen3.8-mtp", "llama3.3"]);
    let html = app.click(texts.memory);
    // Nobody knows the need of a deleted model, in both directions.
    assert_eq!(keys(&html)[0], "qwen3.5");
    assert_eq!(keys(&html)[3], "llama3.3");
    let html = app.click(texts.reverse_order);
    assert_eq!(keys(&html)[2..], ["qwen3.5", "llama3.3"]);

    // Every column of the core can be chosen, also those without room in the table.
    for (index, column) in Column::ALL.into_iter().enumerate() {
        let html = app.pick("sort-tests", index);
        let mut found = keys(&html);
        found.sort();
        assert_eq!(found.len(), 4, "{column:?}");
        let name = column_name(column, texts);
        let selected = format!(r#"<option value="{index}" selected=true>{name}</option>"#);
        let selected_too = selected.replace("=true", "");
        assert!(
            html.contains(&selected) || html.contains(&selected_too),
            "{html}"
        );
    }
    assert_eq!(keys(&app.html())[0], "qwen3.5");
}

#[test]
fn a_row_opens_its_result_and_the_older_ones() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = open(&home, language);
        let reports = many(&app);
        show_results(&mut app, reports.clone(), 0);
        let html = app.click("Qwen3.5-9B");
        let behind = part(&html, r#"class="behind""#, "</tbody>");
        assert_shown(
            &behind,
            &[
                &(texts.right_of)(10, 10),
                texts.size_on_disk,
                &language.size(6 * GB),
                texts.test_again,
                &(texts.older_results)(2),
                &date_and_time(&reports[3], language),
                &date_and_time(&reports[1], language),
            ],
        );
        let date = date_and_time(&reports[1], language);
        let html = app.click(&(texts.show_result_of)(&date));
        let speed = (texts.token_speed)(&language.decimal(44.0, 1));
        assert_eq!(text_of(&html).matches(&speed).count(), 2);
        let html = app.click(texts.show_in_models);
        assert!(html.contains(&format!("<h1>{}</h1>", texts.nav_models)));

        // It is still open after a look at another screen.
        app.change(|mut state| state.screen.set(Screen::Tests));
        let html = app.click("Qwen3.5-9B");
        assert!(!html.contains(r#"class="behind""#));
        // A deleted model has only its results.
        let html = app.click("Llama-3.3-8B-Instruct-Q4_K_M");
        let behind = part(&html, r#"class="behind""#, "</tbody>");
        assert!(!behind.contains(texts.test_again) && !behind.contains(texts.show_in_models));
        assert_shown(&behind, &[texts.remove_result]);
    }
}

#[test]
fn a_result_is_only_removed_after_a_yes() {
    let home = home_with_entries();
    let mut app = open(&home, Language::German);
    let texts = app.texts();
    let reports = many(&app);
    for report in &reports {
        results::add(&home.paths, report).unwrap();
    }
    let times = |reports: &[Report]| -> Vec<u64> { reports.iter().map(|r| r.started_at).collect() };
    let stored = || times(&Results::load(&home.paths).unwrap().reports);
    show_results(&mut app, reports.clone(), 0);
    app.click("Qwen3.5-9B");
    let date = date_and_time(&reports[1], Language::German);
    let button = (texts.remove_result_of)(&date);
    let question = (texts.remove_result_question)("Qwen3.5-9B", &date);
    let html = app.click(&button);
    assert_shown(&html, &[&question]);
    let html = app.press("remove-result-question", Key::Escape);
    assert!(!text_of(&html).contains(&question));
    app.click(&button);
    app.click(texts.cancel);
    assert_eq!(stored(), times(&reports));

    app.click(&button);
    app.click(texts.remove_yes);
    let html = app.wait_for(|html| shows(html, texts.result_removed));
    assert_shown(&html, &[&(texts.older_results)(1)]);
    let mut others = reports.clone();
    others.remove(1);
    assert_eq!(stored(), times(&others));

    // The newest one: the one before takes its place in the row.
    app.click(texts.remove_result);
    app.click(texts.remove_yes);
    let html = app.wait_until(|_| stored().len() == 5);
    let html = if keys(&html)[0] == "qwen3.5" {
        app.wait_for(|html| keys(html)[0] == "qwen3.8-mtp")
    } else {
        html
    };
    assert_shown(&html, &["45,6"]);
    assert!(!text_of(&html).contains(texts.measured_unsure));
}

#[test]
fn a_result_that_cannot_be_removed_stays_with_a_message() {
    let home = home_with_entries();
    let mut app = open(&home, Language::English);
    let texts = app.texts();
    let one = result(&app, "qwen3.5", 0, 45.2);
    results::add(&home.paths, &one).unwrap();
    show_results(&mut app, vec![one], 0);
    app.click("Qwen3.5-9B");
    // A folder in place of the file
    let file = home.paths.test_results();
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    app.click(texts.remove_result);
    app.click(texts.remove_yes);
    let html = app.wait_for(|html| html.contains(texts.result_not_removed));
    assert_shown(&html, &[texts.technical_details]);
    let html = app.click(texts.close);
    assert!(!html.contains(texts.result_not_removed));
}

#[test]
fn two_models_are_compared_with_words() {
    let home = home_with_entries();
    let mut app = open(&home, Language::German);
    let texts = app.texts();
    let reports = many(&app);
    show_results(&mut app, reports, 0);
    // By date: A is `qwen3.5` and B is `qwen3.8`. The warm test of A does not count.
    let html = compare(&mut app, &["qwen3.8", "qwen3.5"]);
    let two = (texts.number_of_tests)(2);
    for (label, expected) in [
        (
            texts.speed_comes_from,
            format!("Gemessen | {two} {} | {two}", (texts.more_not_compared)(1)),
        ),
        (
            texts.answer_speed,
            "Antworten | 44,8 Tokens/s schneller | 17,6 Tokens/s".to_owned(),
        ),
        (
            texts.found_line,
            "Stelle im langen Text | gefunden | gefunden".to_owned(),
        ),
        // One case more is no difference.
        (
            texts.in_total,
            "Insgesamt etwa gleich | 10 von 10 richtig | 9 von 10 richtig".to_owned(),
        ),
        (
            (texts.case_name)(Case::ALL[0]),
            format!("{} | richtig | falsch", (texts.case_name)(Case::ALL[0])),
        ),
        (
            texts.size_on_disk,
            "Größe | 6,0 GB kleiner | 17,0 GB".to_owned(),
        ),
        (
            texts.extra_flags,
            "Extra-Flags | keine | --temp 1.0".to_owned(),
        ),
    ] {
        assert_eq!(line(&html, label), expected);
    }
    let long = line(&html, texts.long_wait);
    assert_eq!(long.matches(texts.shorter).count(), 1, "{long}");
    // Both have the same context, and with two tests each nobody needs a hint.
    assert!(!text_of(&html).contains("64K"));
    assert!(!html.contains(&(texts.second_test_hint)(&["A".to_owned()])[..20]));

    let html = app.click(texts.back);
    assert_eq!(keys(&html).len(), 4);
    // The choice is still there.
    assert_shown(&html, &[&(texts.number_chosen)(2)]);
}

#[test]
fn four_models_are_named_by_letters() {
    let home = home_with_entries();
    let mut app = open(&home, Language::English);
    let texts = app.texts();
    let reports = many(&app);
    show_results(&mut app, reports, 0);
    let all = ["qwen3.5", "qwen3.8-mtp", "qwen3.8", "llama3.3"];
    let html = compare(&mut app, &all);
    assert_eq!(
        line(&html, texts.answer_speed),
        "Answers | 44.8 tokens/s faster than B and C | 31.0 tokens/s faster than C \
         | 17.6 tokens/s | 61.0 tokens/s not compared"
    );
    let why = (texts.not_compared)(texts.why_other_questions);
    let measured = line(&html, texts.speed_comes_from);
    assert!(measured.ends_with(&format!("1 test | Middle value of 2 tests | {why}")));
    assert_shown(&html, &[&(texts.second_test_hint)(&["B".to_owned()])]);
    // Size is a fact, also for a test with other questions.
    let size = line(&html, texts.size_on_disk);
    assert!(size.ends_with("5.1 GB smaller than A, B and C"), "{size}");
    // Harm is a word of its own, and never only a number.
    let job = (texts.job_name)(llm_core::trial::Job::ALL[1]);
    assert_eq!(
        line(&html, job),
        format!("{job} | done | Careful: changed something wrong | done | Not tested")
    );
    assert_shown(&html, &[texts.not_on_this_mac]);
}

#[test]
fn what_cannot_be_compared_is_never_better() {
    let home = home_with_entries();
    let mut app = open(&home, Language::German);
    let texts = app.texts();
    let warm = vec![
        result(&app, "qwen3.5", 0, 45.0),
        on_warm_mac(result(&app, "qwen3.8", 1, 15.0)),
    ];
    show_results(&mut app, warm, 0);
    let html = compare(&mut app, &["qwen3.5", "qwen3.8"]);
    assert_eq!(
        line(&html, texts.answer_speed),
        "Antworten | 15,0 Tokens/s nicht verglichen | 45,0 Tokens/s"
    );
    assert_shown(&html, &[&(texts.not_compared)("der Mac war heiß")]);
    // Heat changes nothing about right and wrong.
    assert_eq!(
        line(&html, texts.in_total),
        "Insgesamt etwa gleich | 10 von 10 richtig | 10 von 10 richtig"
    );

    // One result each: 10 % is not enough, and a second test helps.
    app.click(texts.back);
    let same = vec![
        result(&app, "qwen3.8", 0, 30.0),
        result(&app, "qwen3.5", 1, 39.0),
    ];
    show_results(&mut app, same, 0);
    let html = app.click(texts.compare);
    assert_eq!(
        line(&html, texts.answer_speed),
        "Antworten etwa gleich | 39,0 Tokens/s | 30,0 Tokens/s"
    );
    let both = ["A", "B"].map(str::to_owned);
    assert_shown(&html, &[&(texts.second_test_hint)(&both)]);
}

#[test]
fn only_two_to_four_results_can_be_compared() {
    let home = home_with_entries();
    let mut app = open(&home, Language::German);
    let texts = app.texts();
    let mut reports = many(&app);
    reports.push(deleted(result(&app, "qwen3.5", 9, 50.0), "other", "Other"));
    show_results(&mut app, reports, 0);
    let mut can = Vec::new();
    for key in ["qwen3.5", "qwen3.8", "qwen3.8-mtp", "llama3.3", "other"] {
        let html = app.tick_named(&(texts.choose_key)(key));
        can.push(!is_disabled(&html, texts.compare));
    }
    assert_eq!(can, [false, true, true, true, false]);
    // The deleted ones cannot be tested, and the button says so.
    assert_shown(&app.html(), &[&(texts.cannot_be_tested)(2)]);
    app.tick_named(&(texts.choose_key)("other"));
    app.tick_named(&(texts.choose_key)("llama3.3"));
    // A model without a result
    let html = app.tick_named(&(texts.choose_key)("qwen4"));
    assert!(is_disabled(&html, texts.compare));
    assert_shown(&html, &[texts.compare_hint]);

    // Everything that can be tested is chosen now.
    assert!(is_disabled(&html, texts.choose_all));
    app.click(texts.choose_none);
    let html = app.click(texts.choose_all);
    assert_shown(&html, &[&(texts.number_chosen)(4)]);
}

#[test]
fn everything_in_the_way_is_asked_in_one_place() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = open(&home, language);
        let ask = |mut tests: TestsState| tests.before.set(Some(before(&app_wishes(tests))));
        let html = app.change_tests(ask);
        let question = part(&html, r#"id="before-tests""#, r#"class="buttons""#);
        let time = (texts.takes_about)(&language.minutes(22..=58));
        assert_shown(
            &question,
            &[
                "qwen4: ",
                FOREIGN,
                texts.not_loaded_again,
                &(texts.former_comes_back)("gemma"),
                &(texts.low_battery)(24),
                &(texts.test_these_question)(4),
                &time,
            ],
        );
        // The same model is in the way of all of them, but only one sentence says so.
        assert_eq!(text_of(&question).matches(FOREIGN).count(), 1);
        // Escape says no, and nothing runs.
        let html = app.press("before-tests-question", Key::Escape);
        assert!(!html.contains(r#"id="before-tests""#));
        assert!(app.in_tests(|tests| tests.queue.peek().is_none()));

        // A low battery alone is only a hint, so the button says nothing about a risk.
        let html = app.change_tests(|mut tests| {
            let mut simple = before(&app_wishes(tests));
            simple.occupants.iter_mut().for_each(Vec::clear);
            simple.wishes.truncate(1);
            simple.wishes[0].0.too_big = None;
            simple.former = None;
            simple.power.push(PowerHint::LowPowerMode);
            tests.before.set(Some(simple));
        });
        let buttons = part(&html, r#"id="before-tests""#, "</div></div>");
        assert_shown(
            &buttons,
            &[&(texts.test_these_question)(1), texts.low_power_mode],
        );
        assert!(!text_of(&buttons).contains(texts.test_anyway));
    }
}

#[test]
fn the_summary_says_who_has_no_result_and_why() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = open(&home, language);
        let mut warm = done(&result(&app, "qwen3.5", 0, 45.0));
        warm.began_warm = true;
        let ended = [
            ("qwen3.5", Some(warm)),
            ("qwen3.8", Some(failed())),
            ("qwen4", Some(asks())),
        ];
        for (outcome, words) in [
            (Former::Started, Some((texts.former_started)("gemma"))),
            (Former::LeftAlone, Some((texts.former_left_alone)("gemma"))),
            (Former::Unknown, Some((texts.former_unknown)("gemma"))),
            (Former::AsBefore, None),
        ] {
            let mut over = queue(&ended, Some("gemma"));
            over.outcome = Some(outcome);
            let html = app.change_tests(|mut tests| tests.queue.set(Some(over)));
            let summary = part(&html, r#"aria-labelledby="summary-title""#, "</section>");
            let foreign = format!("{} ", texts.why_turn_asks);
            assert_shown(
                &summary,
                &[
                    &(texts.tests_done)(1, 3),
                    texts.began_warm,
                    texts.turn_failed,
                    (texts.why_test_failed)(&TrialError::Crashed),
                    &foreign,
                    FOREIGN,
                ],
            );
            match words {
                Some(words) => assert_shown(&summary, &[&words]),
                None => assert!(!text_of(&summary).ends_with("gemma")),
            }
        }
        // One result alone cannot be compared.
        assert!(!html_has_button(&app.html(), texts.compare));
        let html = app.click(texts.close);
        assert!(!html.contains("summary-title"));
    }
}

fn html_has_button(html: &str, label: &str) -> bool {
    let summary = part(html, r#"aria-labelledby="summary-title""#, "</section>");
    shows(&summary, label)
}

#[test]
fn the_summary_leads_to_the_comparison() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = open(&home, language);
        let keys = ["qwen3.5", "qwen3.8", "qwen4"];
        let reports: Vec<Report> = (0..)
            .zip(keys)
            .map(|(at, key)| result(&app, key, at, 20.0))
            .collect();
        show_results(&mut app, reports.clone(), 0);
        let mut over = queue(
            &[
                (keys[0], Some(done(&reports[0]))),
                (keys[1], Some(failed())),
                (keys[2], Some(done(&reports[2]))),
            ],
            None,
        );
        // Not while the tests are running
        let html = app.change_tests(|mut tests| tests.queue.set(Some(over.clone())));
        assert!(!html.contains("summary-title"));
        over.outcome = Some(Former::AsBefore);
        let html = app.change_tests(|mut tests| {
            tests.queue.set(Some(over));
            // Something else was chosen in the meantime.
            tests.chosen.set(vec![id_of(&reports[1].subject)]);
        });
        assert!(html_has_button(&html, texts.compare));
        let html = app.click(texts.compare_tested);
        let comparison = part(&html, "comparison", "</thead>");
        let compares = |key: &str| {
            let name = &reports[keys.iter().position(|k| *k == key).unwrap()]
                .subject
                .name;
            text_of(&comparison).contains(name.as_str())
        };
        assert!(compares("qwen3.5") && compares("qwen4") && !compares("qwen3.8"));

        // Back leads to the summary. A result that was deleted cannot be compared any more.
        let html = app.click(texts.back);
        assert!(html_has_button(&html, texts.compare));
        let html = show_results(&mut app, reports[..2].to_vec(), 0);
        assert!(!html_has_button(&html, texts.compare));
    }
}

#[test]
fn a_long_name_is_never_cut_off() {
    let home = home_with_entries();
    let mut app = open(&home, Language::English);
    let name = "A-very-long-model-name-with-many-words-Instruct-Thinking-2026-35B-A3B";
    let long = deleted(result(&app, "qwen3.5", 0, 21.0), "long", name);
    let html = show_results(&mut app, vec![long], 0);
    assert_shown(&html, &[name]);
}
