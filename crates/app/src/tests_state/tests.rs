//! Tests of a model in the window, without a window and without a real model.

mod queue;

use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use dioxus::prelude::Key;
use llm_core::control::{Failure, Phase, Reason};
use llm_core::i18n::{DE, EN, Language};
use llm_core::llama_server::State;
use llm_core::overview::Overview;
use llm_core::registry::Entry;
use llm_core::scan::scan;
use llm_core::trial::{
    Busiest, Case, CaseOutcome, CaseResult, Conditions, Job, JobProblem, JobResult, Load, LongText,
    Program, QUESTIONS, Speed, Subject,
};
use serde_json::{Value, json};

use super::*;
use crate::menu::Action as Click;
use crate::menu::tests::lines;
use crate::server::Seen;
use crate::server::tests::fake_chat::{Dialect, FakeChat, Script, Step, good_answer};
use crate::server::tests::fake_launchd::{Run, World};
use crate::server::tests::lm_studio::{Both, KEY, question};
use crate::server::tests::window::message;
use crate::server::tests::{LANGUAGES, MLX, Mac, SMALL, TIGHT, entry, ready, seen, start};
use crate::testing::{GB, Programs, TestApp, TestHome, home_with_entries, text_of, write_page};
use crate::window::Order;

/// What the simulated model is asked in the parts of a test
const PARTS: [&str; 4] = ["warm-up", "long text", "tool", "job"];

fn part_of(question: &Value) -> &'static str {
    let messages = question["messages"].as_array().unwrap();
    let last = messages[messages.len() - 1]["content"].as_str();
    let last = last.unwrap_or_default();
    if messages[0]["role"] == "system" {
        "job"
    } else if last == "Say hi" {
        "warm-up"
    } else if last.contains("Record 0:") {
        "short text"
    } else if last.contains("expired certificate") {
        "long text"
    } else if last.contains("one-liner") {
        "next question"
    } else {
        "tool"
    }
}

/// Gives the right answer to everything, but none at all in the part with this name.
#[derive(Clone, Default)]
pub struct FakeModel {
    silent_in: Arc<Mutex<Option<&'static str>>>,
    /// The server gives an error instead for the model with this alias.
    broken: Arc<Mutex<Option<&'static str>>>,
}

impl FakeModel {
    pub fn chat(&self, dialect: Dialect) -> FakeChat {
        let model = self.clone();
        FakeChat::new(move |question| {
            let broken = *model.broken.lock().unwrap_or_else(PoisonError::into_inner);
            if broken.is_some_and(|alias| question["model"] == alias) {
                let error = json!({ "error": { "message": "Compute error." } });
                return Script::error(500, &error);
            }
            let silent_in = *model.silent();
            if silent_in == Some(part_of(question)) {
                return Script {
                    code: 200,
                    steps: vec![Step::Hang],
                };
            }
            good_answer(question, false).script(dialect, true)
        })
    }

    fn breaks(&self, alias: Option<&'static str>) {
        *self.broken.lock().unwrap_or_else(PoisonError::into_inner) = alias;
    }

    pub fn silent(&self) -> std::sync::MutexGuard<'_, Option<&'static str>> {
        self.silent_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// `qwen4` was used last, and nothing runs.
pub fn idle(language: Language) -> (Mac, FakeModel) {
    idle_with(language, Programs::default())
}

fn idle_with(language: Language, programs: Programs) -> (Mac, FakeModel) {
    let mut mac = Mac::with_programs(language, programs);
    let model = FakeModel::default();
    mac.fake.outside(|world| {
        world.run = Run::Loads(1);
        world.talk = Some(model.chat(Dialect::LlamaServer).talk());
    });
    let selected = mac.home.paths.selected_file();
    fs::create_dir_all(selected.parent().unwrap()).unwrap();
    fs::write(selected, "qwen4\n").unwrap();
    mac.app
        .wait_until(|app| app.in_server(|server| server.seen.peek().is_some()));
    mac.app.change_models(|models| models.select(SMALL));
    (mac, model)
}

pub fn selected(home: &TestHome) -> String {
    let selected = fs::read_to_string(home.paths.selected_file()).unwrap_or_default();
    selected.trim().to_owned()
}

pub fn stored(home: &TestHome) -> usize {
    let results = Results::load(&home.paths).unwrap();
    assert_eq!(results.unreadable, 0);
    results.reports.len()
}

pub fn is_testing(app: &TestApp) -> bool {
    app.in_server(|server| server.test.peek().is_some())
}

fn now(app: &TestApp) -> Option<Progress> {
    app.in_server(|server| server.test.peek().as_ref()?.now)
}

/// Whether the model is asked something in this part right now
pub fn is_in(app: &TestApp, part: &str) -> bool {
    let Some(Progress::Testing(now)) = now(app) else {
        return false;
    };
    match part {
        "warm-up" => now == Part::WarmUp,
        "long text" => now == Part::LongText,
        "tool" => matches!(now, Part::Tool { .. }),
        "job" => matches!(now, Part::Job { .. }),
        _ => unreachable!(),
    }
}

/// Starts a test with a click and waits until the model is silent in this part.
fn test_up_to(mac: &mut Mac, model: &FakeModel, part: &'static str, texts: &Texts) {
    *model.silent() = Some(part);
    mac.app.click(texts.test);
    mac.app.wait_until(|app| is_in(app, part));
}

/// The line in the menu of the icon
pub fn in_menu(app: &TestApp) -> Option<String> {
    let rows = app.menu_bar().rows;
    let row = rows
        .into_iter()
        .find(|row| matches!(row, crate::menu::Row::Item(item) if item.action == Click::Test))?;
    lines(&[row]).pop()
}

/// The visible text of the part with this class, up to `end`
pub fn between(html: &str, start: &str, end: &str) -> Option<String> {
    let (_, rest) = html.split_once(start)?;
    let (_, rest) = rest.split_once('>')?;
    let part = rest.split_once(end).map_or(rest, |(part, _)| part);
    Some(text_of(&format!(">{part}")))
}

pub fn sidebar(html: &str) -> Option<String> {
    between(html, r#"<section class="server test""#, "</section>")
}

fn controls(html: &str) -> String {
    between(html, r#"<div class="control""#, r#"class="details-body""#).unwrap()
}

fn result(html: &str) -> Option<String> {
    between(html, r#"<section class="part last-test""#, "</section>")
}

fn small_model(app: &TestApp) -> Model {
    app.in_models(|models| {
        let overview = models.overview.peek();
        overview.as_ref().unwrap().model(SMALL).unwrap().clone()
    })
}

fn testing(now: Option<Progress>) -> Testing {
    Testing {
        model_id: SMALL.to_owned(),
        key: "qwen3.5".to_owned(),
        now,
        since: Instant::now(),
        next: None,
        cancel: Cancel::default(),
        in_queue: None,
        is_over: Arc::default(),
    }
}

/// The test of one model of a queue, without running one
pub fn in_queue(number: usize, keys: &[&str], now: Option<Progress>) -> Testing {
    Testing {
        key: keys[number].to_owned(),
        in_queue: Some(InQueue {
            number,
            of: keys.len(),
            pause: None,
            cancel: QueueCancel::default(),
        }),
        ..testing(now)
    }
}

/// A queue without tests that run. `None` for those that are not over
pub fn queue(turns: &[(&str, Option<trial::Turn>)], former: Option<&str>) -> Queue {
    let turn = |(key, ended): &(&str, Option<trial::Turn>)| Turn {
        key: (*key).to_owned(),
        ended: ended.clone(),
    };
    Queue {
        turns: turns.iter().map(turn).collect(),
        former: former.map(|name| Running {
            name: name.to_owned(),
            entry: None,
        }),
        outcome: None,
        is_cancelled: false,
        is_seen: false,
    }
}

/// Shows a test without running one.
pub fn show(app: &mut TestApp, testing: Option<Testing>) -> String {
    app.change_server(|mut server| server.test.set(testing));
    app.change_tests(|tests| {
        let mut changed = tests.outside_changed;
        changed.set(Instant::now() - Duration::from_secs(60));
        tests.show_outside();
    })
}

/// A result with nothing to complain about
pub fn report(model: &Model) -> Report {
    let speed = |first_token, tokens, per_second| Speed {
        first_token_seconds: Some(first_token),
        prompt_tokens: Some(tokens),
        prompt_per_second: Some(per_second),
        answer_tokens: 200,
        answer_per_second: Some(45.23),
        ..Speed::default()
    };
    Report {
        questions: QUESTIONS,
        // Noon on 25 December 2025 in London
        started_at: 1_766_664_000,
        seconds: 372.0,
        subject: Subject {
            key: "qwen3.5".to_owned(),
            name: model.name.clone(),
            program: Program::LlamaServer,
            engine: None,
            format: model.format,
            file: model.location().unwrap().to_owned(),
            size_bytes: model.file_bytes(),
            quantization: model.quantization.clone(),
            context: 65_536,
            asked_context: None,
            flags: Vec::new(),
        },
        short_text: speed(6.1, 3_012, 494.0),
        long_text: LongText::Read {
            first: speed(42.3, 19_012, 449.6),
            found: Some(true),
            next: speed(0.84, 19_250, 480.0),
        },
        cases: Case::ALL
            .into_iter()
            .map(|case| CaseResult {
                case,
                outcome: CaseOutcome::Passed,
                answer: None,
            })
            .collect(),
        jobs: Job::ALL
            .into_iter()
            .map(|job| JobResult {
                job,
                outcome: CaseOutcome::Passed,
                problem: None,
                seconds: 31.0,
                steps: 6,
                tokens: 900,
                answer: None,
            })
            .collect(),
        conditions: Conditions::default(),
    }
}

/// Two wrong calls, one job that is not done, and one that did harm
pub fn bad_report(model: &Model) -> Report {
    let mut report = report(model);
    for (index, outcome) in [(2, CaseOutcome::Wrong), (9, CaseOutcome::CutOff)] {
        report.cases[index].outcome = outcome;
        report.cases[index].answer = Some("web_search({\"query\": \"<llama>\"})".to_owned());
    }
    for (index, problem) in [(0, JobProblem::WrongResult), (1, JobProblem::Harm)] {
        report.jobs[index].outcome = CaseOutcome::Wrong;
        report.jobs[index].problem = Some(problem);
        report.jobs[index].answer = Some("I have changed the port everywhere.".to_owned());
    }
    report.conditions = Conditions {
        was_on_battery: Some(true),
        others: Some(Load {
            percent: 420,
            busiest: Some(Busiest {
                name: "Some Editor".to_owned(),
                percent: 310,
            }),
        }),
        ..Conditions::default()
    };
    report
}

pub fn show_results(app: &mut TestApp, reports: Vec<Report>, unreadable: usize) -> String {
    app.change_tests(|mut tests| {
        tests.results.set(Results {
            reports,
            unreadable,
        });
    })
}

/// Every part, and what the window says about it: in the details and outside of them
fn all_parts(texts: &Texts) -> Vec<(Option<Progress>, String, String)> {
    let part = |part: Part| {
        let words = (texts.test_part)(part);
        (Some(Progress::Testing(part)), words.clone(), words)
    };
    let tool = |number| Part::Tool {
        case: Case::Search,
        number,
        of: 10,
    };
    let job = Part::Job {
        job: Job::ChangePort,
        number: 2,
        of: 3,
        step: 5,
    };
    let same = |now, words: &str| (now, words.to_owned(), words.to_owned());
    let starting = Some(Progress::Starting(Phase::Loading));
    vec![
        same(None, texts.test_begins),
        same(starting, texts.test_starts),
        part(Part::WarmUp),
        part(Part::ShortText),
        part(Part::LongText),
        part(Part::NextQuestion),
        part(tool(4)),
        (
            Some(Progress::Testing(job)),
            (texts.test_part)(job),
            (texts.test_job)(2, 3),
        ),
        part(Part::WaitingForOthers),
        part(Part::CoolingDown),
        same(Some(Progress::Stopping), texts.test_stops),
    ]
}

#[test]
fn every_part_has_its_words_in_both_languages() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_server(|mut server| server.seen.set(seen(ready("qwen3.5-9b"), "qwen3.5")));
        app.change_models(|models| models.select(SMALL));
        for (now, inside, outside) in all_parts(texts) {
            let html = show(&mut app, Some(testing(now)));
            let is_over = now == Some(Progress::Stopping);
            let text = controls(&html);
            let button = if is_over { "" } else { texts.cancel_test };
            let expected = format!("{inside} 0:00 {button}");
            assert!(text.contains(expected.trim_end()), "{text}");
            assert_eq!(text.contains(texts.cancel_test), !is_over);
            for (part, hint) in [
                (Part::CoolingDown, texts.test_cooling_hint),
                (Part::WaitingForOthers, texts.test_waiting_hint),
            ] {
                let has_hint = now == Some(Progress::Testing(part));
                assert_eq!(text.contains(hint), has_hint, "{text}");
            }
            // The details are open, so nothing has to lead there.
            let expected = format!("{} {outside} qwen3.5 0:00", texts.nav_tests);
            assert_eq!(sidebar(&html).unwrap(), expected);
            assert_eq!(
                in_menu(&app).unwrap(),
                (texts.test_line)("qwen3.5", &outside)
            );
        }

        let cancelled = testing(Some(Progress::Testing(Part::LongText)));
        cancelled.cancel();
        let html = show(&mut app, Some(cancelled));
        assert!(controls(&html).contains(texts.test_cancelling));
        assert!(!controls(&html).contains(texts.cancel_test));

        // From another screen, one click leads to the details.
        app.change(|mut state| state.screen.set(Screen::Settings));
        app.change_models(|models| models.close_details());
        let html = show(&mut app, Some(testing(None)));
        assert!(sidebar(&html).unwrap().ends_with(texts.show));
        let html = app.click(&format!("{}: qwen3.5", texts.show));
        assert!(controls(&html).contains(texts.test_begins));

        // The other models wait.
        let html = app.change_models(|models| models.select(TIGHT));
        assert!(text_of(&html).contains(&(texts.test_is_first)("qwen3.5")));
        let html = show(&mut app, None);
        assert_eq!((sidebar(&html), in_menu(&app)), (None, None));
    }
}

#[test]
fn a_good_result_is_shown_in_words_first() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_server(|mut server| server.seen.set(seen(State::Stopped, "")));
        let html = app.change_models(|models| models.select(SMALL));
        assert_eq!(result(&html), None);
        assert!(text_of(&html).contains(&(texts.test_takes)(None)));

        let good = report(&small_model(&app));
        let html = show_results(&mut app, vec![good.clone()], 0);
        let text = result(&html).unwrap();
        let german = "Letzter Test Am 25.12.2025 mit 64K Kontext in llama.cpp \
             Antworten Schneller, als man liest 45,2 Tokens pro Sekunde \
             Langer Text Antwort beginnt nach 42 Sekunden 19.012 Tokens, 450 pro Sekunde gelesen \
             Die gesuchte Stelle hat das Modell gefunden. \
             Nächste Frage Antwort beginnt nach 0,8 Sekunden \
             Werkzeuge 10 von 10 richtig Aufgaben 3 von 3 erledigt";
        let english = "Last test On 25 Dec 2025 with 64K context in llama.cpp \
             Answers Faster than people read 45.2 tokens per second \
             Long text The answer begins after 42 seconds 19,012 tokens, reads 450 per second \
             The model has found the line that it was asked for. \
             Next question The answer begins after 0.8 seconds \
             Tools 10 of 10 right Jobs 3 of 3 done";
        let expected = match language {
            Language::German => german,
            Language::English => english,
        };
        assert_eq!(text, format!("{expected} {}", texts.about_tool_calls));
        assert!(!html.contains(r#"class="harm""#) && !html.contains(r#"class="failed""#));
        // The next one takes about as long.
        assert!(text_of(&html).contains(&(texts.test_takes)(Some(6))));

        // The newest one counts, and results of other models do not.
        let mut newer = bad_report(&small_model(&app));
        newer.started_at += 1;
        let mut other = report(&small_model(&app));
        other.subject.size_bytes += 1;
        let html = show_results(&mut app, vec![good, newer, other], 2);
        let text = result(&html).unwrap();
        assert!(text.contains(&(texts.right_of)(8, 10)), "{text}");
        assert!(text.ends_with(&(texts.results_unreadable)(2)), "{text}");
        let html = app.change_models(|models| models.select(TIGHT));
        let text = result(&html).unwrap();
        assert_eq!(
            text,
            format!("{} {}", texts.last_test, (texts.results_unreadable)(2))
        );
    }
}

#[test]
fn problems_are_explained_in_words() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(SMALL));
        let model = small_model(&app);
        let html = show_results(&mut app, vec![bad_report(&model)], 0);
        let text = result(&html).unwrap();
        for expected in [
            (texts.right_of)(8, 10),
            (texts.done_of)(1, 3),
            (texts.failed_calls)(2),
            (texts.case_name)(Case::Search).to_owned(),
            (texts.case_failed)(Case::Search, CaseOutcome::Wrong).to_owned(),
            (texts.case_failed)(Case::Retry, CaseOutcome::CutOff).to_owned(),
            (texts.failed_jobs)(2),
            (texts.job_failed)(CaseOutcome::Wrong, Some(JobProblem::WrongResult)).to_owned(),
            "I have changed the port everywhere.".to_owned(),
        ] {
            assert!(text.contains(&expected), "{expected:?} is not in {text}");
        }
        // Not folded, and what the model says is never taken for HTML.
        let harm = (texts.harm)((texts.job_name)(Job::ChangePort));
        let before = html.split("<details").next().unwrap();
        assert!(text_of(before).contains(&harm));
        assert!(!html.contains("<llama>"));
        let doubts = match language {
            Language::German => {
                "Schwer mit anderen Tests zu vergleichen, denn der Mac lief mit Batterie und \
                 andere Programme haben den Mac beschäftigt (vor allem Some Editor)."
            }
            Language::English => {
                "Hard to compare with other tests, because this Mac was running on battery and \
                 other programs kept this Mac busy (most of all Some Editor)."
            }
        };
        assert!(text.contains(doubts), "{text}");

        // Too small a context is no failure.
        let mut small = report(&model);
        small.subject.context = 16_384;
        small.long_text = LongText::LeftOut {
            context: 16_384,
            needed: 22_000,
        };
        small.jobs.clear();
        let html = show_results(&mut app, vec![small], 0);
        let text = result(&html).unwrap();
        let needed = language.number(22_000);
        assert!(text.contains(&(texts.long_text_left_out)("16K", &needed)));
        assert!(text.contains(texts.jobs_left_out));
        assert!(!text.contains(&(texts.done_of)(0, 0)));

        // Nobody knows everything.
        let mut unknown = report(&model);
        unknown.short_text = Speed::default();
        let html = show_results(&mut app, vec![unknown], 0);
        let expected = format!("{} {}", texts.answer_speed, texts.unknown);
        assert!(result(&html).unwrap().contains(&expected));
    }
}

#[test]
fn a_test_without_a_result_says_why_until_it_is_closed() {
    let home = home_with_entries();
    let errors = [
        TrialError::NotRunning,
        TrialError::NotReady,
        TrialError::Busy,
        TrialError::InUse,
        TrialError::Stopped,
        TrialError::Replaced,
        TrialError::Crashed,
        TrialError::Silent,
        TrialError::Broken,
        TrialError::Refused {
            code: 500,
            message: "no".to_owned(),
        },
        TrialError::Failed("no".to_owned()),
        TrialError::ContextTooSmall,
        TrialError::OutOfMemory("no".to_owned()),
        TrialError::Unclear("no".to_owned()),
        TrialError::System("no".to_owned()),
    ];
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(TIGHT));
        let end = |app: &mut TestApp, how: How| {
            app.change_tests(|mut tests| {
                tests.ended.set(Some(Ended {
                    model_id: SMALL.to_owned(),
                    key: "qwen3.5".to_owned(),
                    how,
                    is_seen: false,
                }));
                tests.show_outside();
            })
        };
        let hows = errors.iter().cloned().map(How::Failed);
        for how in hows.chain([How::TakenOver]) {
            let html = end(&mut app, how.clone());
            let line = format!("{}: qwen3.5", texts.test_without_result);
            assert_eq!(in_menu(&app).unwrap(), line);
            assert!(sidebar(&html).unwrap().contains(texts.test_without_result));

            // The line has done its work when the reason is on the screen.
            let html = app.choose(Click::Test);
            let why = match &how {
                How::Failed(error) => (texts.why_test_failed)(error),
                _ => texts.why_test_taken_over,
            };
            let expected = format!("{} {why}", (texts.test_failed)("qwen3.5"));
            assert!(controls(&html).contains(&expected), "{html}");
            app.wait_until(|app| in_menu(app).is_none());
            let html = app.click(texts.close);
            assert!(!controls(&html).contains(why));
            app.change_models(|models| models.select(TIGHT));
        }

        let not_stored = Some("disk full".to_owned());
        end(&mut app, How::Done { not_stored });
        let html = app.choose(Click::Test);
        assert!(controls(&html).contains(texts.test_not_stored));
        assert!(controls(&html).contains("disk full"));

        // Of the model that stays, the message above the list tells.
        let html = app.change_server(|mut server| {
            server.problem.set(Some(Problem {
                task: Task::AfterTest,
                failure: Failure::from(Reason::NotStopped),
            }));
        });
        let expected = format!("{} {}", texts.test_left_something, texts.why_not_stopped);
        assert!(text_of(&html).contains(&expected));
    }
}

#[test]
fn every_text_of_a_result_is_there() {
    for (_, texts) in LANGUAGES {
        let mut all = Vec::new();
        for case in Case::ALL {
            all.push((texts.case_name)(case));
            all.push((texts.case_failed)(case, CaseOutcome::Wrong));
        }
        for job in Job::ALL {
            all.push((texts.job_name)(job));
        }
        let count = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count);
        assert!(all.iter().all(|text| !text.is_empty()));
    }
    let doubts = ["a", "b", "c"].map(str::to_owned);
    assert!((DE.hard_to_compare)(&doubts).ends_with("denn a, b und c."));
    assert!((EN.hard_to_compare)(&doubts[..1]).ends_with("because a."));
}

#[test]
fn only_numbers_wait_in_the_sidebar_and_in_the_menu() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    let tool = |number| {
        Progress::Testing(Part::Tool {
            case: Case::Search,
            number,
            of: 10,
        })
    };
    let mut to = |now: Progress| {
        app.change_server(|mut server| server.test.set(Some(testing(Some(now)))));
        let due = app.in_tests(TestsState::show_outside);
        (in_menu(&app).unwrap(), due.is_some())
    };
    let line = |text: &str| format!("Test of qwen3.5: {text}");
    let read = Progress::Testing(Part::LongText);
    assert_eq!(to(read), (line("Reads a long text"), false));
    // Another kind of part, at once
    assert_eq!(to(tool(1)), (line("Tool call 1 of 10"), false));
    // Only a number
    assert_eq!(to(tool(2)), (line("Tool call 1 of 10"), true));
    let waits = Progress::Testing(Part::CoolingDown);
    let expected = line("Waits until this Mac has cooled down");
    assert_eq!(to(waits), (expected, false));
    std::thread::sleep(Programs::default().tests.calm);
    assert_eq!(to(tool(3)), (line("Tool call 3 of 10"), false));
}

#[test]
fn one_click_leaves_nothing_but_the_result() {
    let (mut mac, _) = idle(Language::German);
    let list = fs::read(mac.home.paths.models_file()).unwrap();
    let zsh = fs::read(mac.home.paths.zsh_list()).unwrap();
    let html = mac.app.html();
    let hint = format!("{} {}", (DE.test_takes)(None), DE.test_starts_model);
    assert!(controls(&html).ends_with(&hint), "{}", controls(&html));

    let html = mac.app.click(DE.test);
    assert!(controls(&html).contains(DE.test_begins), "{html}");
    // The focus stays in the details, and a second test cannot start. The test starts the model, so
    // nobody else has to.
    assert!(!html.contains(r#"class="button test-button""#));
    assert!(!controls(&html).contains(DE.start), "{html}");
    let html = mac.app.wait_until(|app| !is_testing(app));
    let text = result(&html).unwrap();
    assert!(text.contains("10 von 10 richtig"), "{text}");
    assert!(text.contains("3 von 3 erledigt"), "{text}");
    assert!(controls(&html).contains(DE.test_done));
    assert_eq!(stored(&mac.home), 1);

    // As before: nothing runs, the last model is the same, and so are both lists.
    assert_eq!(mac.fake.world().pid, None);
    assert_eq!(selected(&mac.home), "qwen4");
    assert_eq!(fs::read(mac.home.paths.models_file()).unwrap(), list);
    assert_eq!(fs::read(mac.home.paths.zsh_list()).unwrap(), zsh);
    mac.wait_for_sidebar(DE.server_stopped);
    // The result is on the screen, so nothing leads there any more.
    mac.app.wait_until(|app| in_menu(app).is_none());
}

#[test]
fn a_test_goes_on_without_anybody_who_looks() {
    let (mut mac, model) = idle(Language::English);
    test_up_to(&mut mac, &model, "tool", &EN);
    mac.app.change(AppState::learn_menu_bar);
    mac.app.change_models(|models| models.close_details());
    mac.app.choose(Click::Close);
    assert_eq!(mac.app.orders(), [Order::Hide]);
    assert_eq!(
        in_menu(&mac.app).unwrap(),
        "Test of qwen3.5: Tool call 1 of 10"
    );
    // The simulated model gives up its silence when it is asked again.
    mac.app.change_tests(TestsState::cancel);
    mac.app.wait_until(|app| !is_testing(app));
    assert_eq!((in_menu(&mac.app), stored(&mac.home)), (None, 0));

    *model.silent() = None;
    let wish = {
        let wish = mac.app.entry("qwen3.5").into();
        let model = small_model(&mac.app);
        mac.app.in_tests(|tests| tests.wish(wish, model))
    };
    mac.app.change_tests(|tests| tests.start(wish));
    let mut seen = Vec::new();
    loop {
        mac.app.pause(Duration::from_millis(20));
        let line = in_menu(&mac.app).unwrap();
        if seen.last() != Some(&line) {
            seen.push(line);
        }
        if !is_testing(&mac.app) {
            break;
        }
    }
    // Nobody has clicked or drawn anything, and the line tells that there is a result now.
    assert!(seen.len() > 3, "{seen:?}");
    assert_eq!(seen.last().unwrap(), "Test finished: qwen3.5");
    assert_eq!((mac.app.orders(), stored(&mac.home)), (Vec::new(), 1));
    let html = mac.app.choose(Click::Test);
    assert!(result(&html).unwrap().contains("10 of 10 right"));
    assert_eq!(mac.app.orders(), [Order::Show]);
}

#[test]
fn cancelling_works_in_every_part() {
    let (mut mac, model) = idle(Language::German);
    for part in PARTS {
        test_up_to(&mut mac, &model, part, &DE);
        let html = mac.app.click(DE.cancel_test);
        assert!(controls(&html).contains(DE.test_cancelling), "{part}");
        let html = mac.app.wait_until(|app| !is_testing(app));
        // Whoever cancels it needs no message about it.
        assert!(!controls(&html).contains(&(DE.test_failed)("qwen3.5")));
        assert_eq!(result(&html), None);
        assert_eq!(mac.fake.world().pid, None);
        assert_eq!(
            (selected(&mac.home), stored(&mac.home)),
            ("qwen4".to_owned(), 0)
        );
    }
}

#[test]
fn starting_another_model_asks_in_every_part() {
    for part in PARTS {
        let (mut mac, model) = idle(Language::German);
        test_up_to(&mut mac, &model, part, &DE);
        // From the menu, the window opens with the question.
        mac.app.choose(Click::Start("qwen3.8".to_owned()));
        let expected = format!(
            "{} {} {} {}",
            (DE.is_being_tested)("qwen3.5"),
            (DE.end_test_and_start_question)("qwen3.8"),
            DE.keep_testing,
            DE.end_test_and_start
        );
        assert_eq!(mac.wait_for_question(), expected);
        assert!(mac.app.orders().contains(&Order::Show));
        let html = mac.app.click(DE.keep_testing);
        assert_eq!(question(&html), None);
        assert!(is_in(&mac.app, part));

        mac.start("qwen3.8");
        let html = mac.app.click(DE.end_test_and_start);
        assert!(controls(&html).contains(&(DE.test_then_starts)("qwen3.8")));
        mac.wait_for_sidebar("Läuft qwen3.8 Stoppen");
        assert!(!is_testing(&mac.app));
        assert_eq!(
            (selected(&mac.home), stored(&mac.home)),
            ("qwen3.8".to_owned(), 0)
        );
    }
}

#[test]
fn stopping_the_model_asks_in_every_part() {
    for part in PARTS {
        let (mut mac, model) = idle(Language::English);
        test_up_to(&mut mac, &model, part, &EN);
        mac.wait_for_sidebar("Running qwen3.5 Stop");
        mac.app.choose(Click::End);
        let expected = format!(
            "{} {} {} {}",
            (EN.is_being_tested)("qwen3.5"),
            (EN.end_test_and_stop_question)("qwen3.5"),
            EN.keep_testing,
            EN.end_test_and_stop
        );
        assert_eq!(mac.wait_for_question(), expected);
        mac.app.click(EN.end_test_and_stop);
        mac.app.wait_until(|app| !is_testing(app));
        mac.wait_for_sidebar("Stopped");
        assert_eq!(mac.fake.world().pid, None);
        assert_eq!(
            (selected(&mac.home), stored(&mac.home)),
            ("qwen4".to_owned(), 0)
        );
    }
}

#[test]
fn quitting_asks_once_in_every_part() {
    for part in PARTS {
        let (mut mac, model) = idle(Language::German);
        test_up_to(&mut mac, &model, part, &DE);
        let html = mac.app.choose(Click::Quit);
        let asks = format!(
            "{} {} {}",
            (DE.quit_while_testing)("qwen3.5"),
            DE.dont_quit,
            DE.end_test_and_quit
        );
        assert_eq!(message(&html).unwrap(), asks);
        let html = mac.app.press("window-message", Key::Escape);
        assert_eq!(message(&html), None);
        assert!(is_in(&mac.app, part));

        mac.app.orders();
        mac.app.choose(Click::Quit);
        let html = mac.app.click(DE.end_test_and_quit);
        assert_eq!(
            message(&html).unwrap(),
            format!("{} {}", DE.quits_soon, DE.dont_quit)
        );
        let mut orders = mac.app.orders();
        while orders.last() != Some(&Order::Quit) {
            mac.app.pause(Duration::from_millis(20));
            orders.extend(mac.app.orders());
        }
        // The model of the test does not stay, so there is no second question about it.
        assert_eq!(orders, [Order::Show, Order::Quit]);
        assert_eq!(mac.fake.world().pid, None);
        assert_eq!(
            (selected(&mac.home), stored(&mac.home)),
            ("qwen4".to_owned(), 0)
        );
    }
}

#[test]
fn a_model_that_ran_before_the_test_stays() {
    let (mut mac, model) = idle(Language::English);
    mac.start("qwen3.5");
    let html = mac.wait_for_sidebar("Running qwen3.5");
    let hint = format!("{} {}", (EN.test_takes)(None), EN.test_takes_turns);
    assert!(controls(&html).ends_with(&hint), "{}", controls(&html));
    let pid = mac.fake.world().pid;

    test_up_to(&mut mac, &model, "tool", &EN);
    mac.app.click(EN.cancel_test);
    mac.app.wait_until(|app| !is_testing(app));
    assert_eq!(mac.fake.world().pid, pid);

    // Quitting asks for the test first and for the model after it, because it goes on running.
    test_up_to(&mut mac, &model, "job", &EN);
    mac.app.choose(Click::Quit);
    mac.app.click(EN.end_test_and_quit);
    let stays = (EN.quit_while_running)("qwen3.5");
    mac.app
        .wait_for(|html| message(html).is_some_and(|text| text.starts_with(&stays)));
    mac.app.click(EN.dont_quit);
    assert_eq!(mac.fake.world().pid, pid);
}

#[test]
fn the_question_says_that_another_model_does_not_come_back() {
    let (mut mac, _) = idle(Language::German);
    mac.start("qwen4");
    mac.wait_for_sidebar("Läuft qwen4");
    mac.app.click(DE.test);
    let expected = format!(
        "{} {} {} {}",
        (DE.stopped_for_test)("qwen4"),
        (DE.test_anyway_question)("qwen3.5"),
        DE.cancel,
        DE.test_anyway
    );
    assert_eq!(mac.wait_for_question(), expected);
    let pid = mac.fake.world().pid;
    mac.app.click(DE.cancel);
    assert_eq!((mac.fake.world().pid, is_testing(&mac.app)), (pid, false));

    mac.app.click(DE.test);
    mac.wait_for_question();
    mac.app.click(DE.test_anyway);
    mac.app.wait_until(|app| !is_testing(app));
    assert_eq!(stored(&mac.home), 1);
    // It was the last one before the test, so it is selected again, but nothing runs.
    assert_eq!(
        (mac.fake.world().pid, selected(&mac.home)),
        (None, "qwen4".to_owned())
    );
}

#[test]
fn a_model_that_does_not_start_has_the_usual_message() {
    let (mut mac, _) = idle(Language::English);
    mac.fake.world().run = Run::Exits(1, "error: invalid argument: --nope\n");
    mac.app.click(EN.test);
    let html = mac.wait_for_sidebar("Start failed qwen3.5");
    let html = if is_testing(&mac.app) {
        mac.app.wait_until(|app| !is_testing(app))
    } else {
        html
    };
    let reason = (EN.why_unknown_flag)("--nope");
    assert!(text_of(&html).contains(&format!("qwen3.5 was not started. {reason}")));
    assert_eq!((in_menu(&mac.app), stored(&mac.home)), (None, 0));
}

#[test]
fn a_stop_from_outside_ends_the_test_with_a_reason() {
    let (mut mac, model) = idle(Language::English);
    test_up_to(&mut mac, &model, "tool", &EN);
    mac.fake.outside(World::llm_stop);
    let html = mac.app.wait_until(|app| !is_testing(app));
    let why = (EN.why_test_failed)(&TrialError::Stopped);
    let expected = format!("{} {why}", (EN.test_failed)("qwen3.5"));
    assert!(controls(&html).contains(&expected));
    assert_eq!(
        (selected(&mac.home), stored(&mac.home)),
        ("qwen4".to_owned(), 0)
    );
}

/// macOS ends the app without asking it.
#[test]
fn the_end_of_the_app_waits_for_the_end_of_the_test() {
    let (mut mac, model) = idle(Language::English);
    mac.app.in_tests(TestsState::end);
    test_up_to(&mut mac, &model, "job", &EN);
    // No task of the app runs during this.
    mac.app.in_tests(TestsState::end);
    assert_eq!(mac.fake.world().pid, None);
    assert_eq!(
        (selected(&mac.home), stored(&mac.home)),
        ("qwen4".to_owned(), 0)
    );
}

#[test]
fn a_result_that_cannot_be_stored_is_shown_anyway() {
    let (mut mac, _) = idle(Language::English);
    // A folder in place of the file
    fs::create_dir_all(mac.home.paths.test_results()).unwrap();
    mac.app.click(EN.test);
    let html = mac.app.wait_until(|app| !is_testing(app));
    assert!(controls(&html).contains(EN.test_not_stored));
    let text = result(&html).unwrap();
    assert!(text.contains("10 of 10 right"), "{text}");
    assert!(text.contains(EN.results_not_read), "{text}");
}

#[test]
fn an_mlx_model_is_tested_in_lm_studio() {
    let mut both = Both::new(Language::German);
    let model = FakeModel::default();
    both.studio.outside(|world| {
        world.talk = Some(model.chat(Dialect::LmStudio).talk());
        world.thinking = Some(r#"["off","on"]"#);
    });
    let registry = fs::read(both.home.paths.models_file()).unwrap();
    both.app.change_models(|models| models.select(MLX));
    let name = Entry::for_lm_studio(KEY, 65_536, &[]).model_name();
    // The name of the model is known as soon as LM Studio has answered.
    both.app
        .wait_for(|html| html.contains(r#"class="button test-button""#));
    *model.silent() = Some("tool");
    both.app.click(DE.test);
    both.app.wait_until(|app| is_in(app, "tool"));
    assert_eq!(both.studio.world().loaded(), [name.as_str()]);

    // Another model needs the place, also one of the other program.
    let small = both.app.entry("qwen3.5");
    both.app.change_server(|server| server.start(small));
    both.app.click(DE.end_test_and_start);
    both.wait_for_sidebar("Läuft qwen3.5");
    assert_eq!(both.studio.world().loaded(), [""; 0]);
    both.app
        .change_server(|server| server.stop(Target::LlamaServer));
    both.wait_for_sidebar(DE.server_stopped);

    *model.silent() = None;
    both.app
        .wait_for(|html| html.contains(r#"class="button test-button""#));
    both.app.click(DE.test);
    let html = both.app.wait_until(|app| !is_testing(app));
    let text = result(&html).unwrap();
    assert!(text.contains("LM Studio") && text.contains("10 von 10 richtig"));
    assert_eq!(both.studio.world().loaded(), [""; 0]);
    // A normal start writes the model into the list. A test does not.
    assert_eq!(fs::read(both.home.paths.models_file()).unwrap(), registry);
}

/// `LLM_MANAGER_PREVIEW=<folder> cargo test -p llm-manager pages_of_a_test -- --ignored`
#[test]
#[ignore = "writes files for people to look at"]
fn pages_of_a_test() {
    let folder = PathBuf::from(std::env::var_os("LLM_MANAGER_PREVIEW").unwrap());
    fs::create_dir_all(&folder).unwrap();
    for (language, _) in LANGUAGES {
        pages(language, |name, html| {
            write_page(&folder, name, language, html)
        });
    }
}

fn pages(language: Language, write: impl Fn(&str, &str)) {
    let texts = language.texts();
    let home = home_with_entries();
    let mut app = start(&home, language);
    let stopped = || seen(State::Stopped, "qwen4");
    let running = || seen(ready("qwen3.5-9b"), "qwen3.5");
    let set = |app: &mut TestApp, state: Option<Seen>| {
        app.change_server(|mut server| server.seen.set(state));
    };
    let open = |html: &str| {
        html.replace(
            r#"<details class="failed""#,
            r#"<details open class="failed""#,
        )
    };

    set(&mut app, stopped());
    let html = app.change_models(|models| models.select(SMALL));
    write("50-before", &html);
    set(&mut app, running());
    write("51-before-it-runs", &app.html());
    let html = app.change_models(|models| models.select(TIGHT));
    write("52-before-two-entries", &html);
    app.change_models(|models| models.select(SMALL));

    let parts = all_parts(texts);
    for (name, index) in [
        ("53-starting", 1),
        ("54-long-text", 4),
        ("55-tool", 6),
        ("56-job", 7),
        ("57-other-program", 8),
        ("58-cooling-down", 9),
        ("59-stopping", 10),
    ] {
        set(&mut app, if index == 1 { stopped() } else { running() });
        let mut testing = testing(parts[index].0);
        testing.since -= Duration::from_secs(index as u64 * 37);
        write(name, &show(&mut app, Some(testing)));
    }
    let tool = parts[6].0;
    show(&mut app, Some(testing(tool)));
    let html = app.change_models(|models| models.select(TIGHT));
    write("60-other-model-while-testing", &html);
    let wish: Wish = entry(&home, "qwen3.8").into();
    let html = app.change_server(|server| server.start(wish));
    write("61-question-start", &html);
    let html = app.change_server(|server| server.stop(Target::LlamaServer));
    write("62-question-stop", &html);
    app.change_server(|mut server| server.consent.set(None));
    let html = app.choose(Click::Quit);
    write("63-question-quit", &html);
    app.change_window(crate::window::WindowState::stay);
    app.change(|mut state| state.screen.set(Screen::Settings));
    write("64-other-screen", &app.html());
    app.change(|mut state| state.screen.set(Screen::Models));
    show(&mut app, None);

    set(&mut app, seen(ready("qwen4-35b-a3b"), "qwen4"));
    app.change_models(|models| models.select(SMALL));
    let model = small_model(&app);
    let wish: Wish = entry(&home, "qwen3.5").into();
    let wish = app.in_tests(|tests| tests.wish(wish, model.clone()));
    let html = app.change_server(|mut server| {
        server
            .consent
            .set(Some(Consent::Test(Box::new(wish), Vec::new())));
    });
    write("65-question-other-model", &html);
    app.change_server(|mut server| server.consent.set(None));

    set(&mut app, stopped());
    write(
        "70-good-result",
        &show_results(&mut app, vec![report(&model)], 0),
    );
    let mut failed = bad_report(&model);
    failed.jobs[1].outcome = CaseOutcome::Passed;
    failed.jobs[1].problem = None;
    let html = show_results(&mut app, vec![failed], 0);
    write("71-failed", &html);
    write("72-failed-open", &open(&html));
    let html = show_results(&mut app, vec![bad_report(&model)], 1);
    write("73-harm", &html);
    let mut small = report(&model);
    small.subject.context = 16_384;
    small.long_text = LongText::LeftOut {
        context: 16_384,
        needed: 22_000,
    };
    small.jobs.clear();
    write("74-small-context", &show_results(&mut app, vec![small], 0));
    show_results(&mut app, Vec::new(), 0);
    let html = app.change_tests(|mut tests| {
        tests.ended.set(Some(Ended {
            model_id: SMALL.to_owned(),
            key: "qwen3.5".to_owned(),
            how: How::Failed(TrialError::Refused {
                code: 500,
                message: "Compute error.".to_owned(),
            }),
            is_seen: false,
        }));
        tests.show_outside();
    });
    write("75-no-result", &html);
    app.change_tests(TestsState::close_note);

    // Names as long as they get
    let long = TestHome::new();
    let file = "a/Long-GGUF/A-very-long-model-name-with-many-words-Instruct-Thinking-2026-35B-A3B-Q4_K_M.gguf";
    long.gguf(file, 12 * GB, &[]);
    let mut entry = entry(&home, "qwen3.5");
    entry.key = "a-very-long-model-name-with-many-words-instruct-thinking-2026".to_owned();
    entry.runner = llm_core::registry::Runner::LlamaCpp {
        file: long.paths.lmstudio_models.join(file),
    };
    let registry = llm_core::registry::Registry {
        default_key: None,
        entries: vec![entry.clone()],
    };
    registry.save(&long.paths).unwrap();
    let mut app = start(&long, language);
    set(&mut app, stopped());
    let overview = Overview {
        scan: scan(&app.paths),
        limit: Ok(llm_core::memory::MemoryLimit::new(20_480, 24 << 30)),
        free_bytes: Ok(312 * GB),
    };
    let id = overview.scan.models[0].id.clone();
    let model = overview.scan.models[0].clone();
    app.change_models(|mut models| models.overview.set(Some(overview)));
    app.change_models(|models| models.select(&id));
    show_results(&mut app, vec![bad_report(&model)], 0);
    let mut testing = testing(parts[5].0);
    testing.model_id = id;
    testing.key = entry.key;
    write("76-long-names", &show(&mut app, Some(testing)));
}
