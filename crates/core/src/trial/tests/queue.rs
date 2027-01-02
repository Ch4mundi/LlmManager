//! Several tests in one go: whose turn it is, what is asked when, and what is left on the Mac.

use std::fs;

use super::whole::{files, with_splash};
use super::*;
use crate::compare::{self, Comparison, Setting};
use crate::control::{Occupant, Outcome, Phase};
use crate::memory::Estimate;
use crate::results::Results;
use crate::system::Usage;
use crate::trial::{Ending, Former, Item, News, Progress, QueueCancel, Rest, Turn};

/// A Mac with three models for a queue: `small` and `big` in llama-server, `gemma` in LM Studio
struct Row {
    desk: Desk,
    /// Answers for the model in LM Studio, as long as this lives
    _chat: FakeChat,
    sample: Arc<Mutex<Sample>>,
    items: Vec<Item>,
}

impl Row {
    /// Nothing runs, and `big` was used last.
    fn new() -> Self {
        let sample = Arc::<Mutex<Sample>>::default();
        let dialect = Dialect::LlamaServer;
        let respond = move |question: &Value| good_answer(question, false).script(dialect, true);
        let around = Arc::new(Mutex::new(quiet()));
        let desk = Desk::on(around, sample.clone(), dialect, respond).at_rest();
        let dialect = Dialect::LmStudio;
        let chat =
            FakeChat::new(move |question| good_answer(question, false).script(dialect, true));
        desk.studio.world().talk = Some(chat.talk());
        desk.studio.world().thinking = Some(r#"["off","on"]"#);

        let small = desk.mac.entry("small").clone();
        let gemma = Entry::for_lm_studio("maker/gemma", 65_536, &[]);
        let big = desk.mac.entry("big").clone();
        let items = [small, gemma, big].map(|entry| {
            let file = match &entry.runner {
                Runner::LlamaCpp { file } | Runner::Splash { file } => file.clone(),
                Runner::LmStudio { .. } => "/models/gemma/model.safetensors".into(),
            };
            Item {
                model: model(&entry, &file),
                entry,
                need: Estimate::about(10 * GB),
                agreed: Vec::new(),
            }
        });
        Self {
            desk,
            _chat: chat,
            sample,
            items: items.into(),
        }
    }

    /// The same, but this model runs already.
    fn running(key: &str) -> Self {
        let row = Self::new();
        row.desk.mac.fake.outside(|world| world.llm_start(key));
        row
    }

    /// Tests all of them, and does something at each news.
    fn test(
        &self,
        former: Option<&str>,
        cancel: &QueueCancel,
        change: impl Fn(&News),
    ) -> (Vec<Turn>, Former) {
        let turns = RefCell::new(Vec::new());
        let news = |news: News| {
            // Two large models do not fit into the memory, not even for a moment.
            assert!(self.desk.loaded().len() < 2, "{news:?}");
            change(&news);
            if let News::Ended { number, turn } = news {
                assert_eq!(number, turns.borrow().len());
                turns.borrow_mut().push(*turn);
            }
        };
        let former = former.map(|key| self.desk.mac.entry(key));
        let options = self.desk.options();
        let control = &self.desk.control;
        let former = control.test_all(&self.items, former, &options, cancel, &news);
        (turns.into_inner(), former)
    }

    fn stored(&self) -> Vec<String> {
        let results = Results::load(&self.desk.mac.paths).unwrap();
        let keys = results.reports.into_iter().map(|report| report.subject.key);
        keys.collect()
    }
}

/// `+` for a result, and else the first letters of the reason
fn endings(turns: &[Turn]) -> Vec<&'static str> {
    let ending = |turn: &Turn| match &turn.tested.ending {
        Ending::Done { .. } => "+",
        Ending::Cancelled => "cancelled",
        Ending::Asks(_) => "asks",
        Ending::TakenOver => "taken over",
        Ending::Occupied => "occupied",
        Ending::NotStarted(_) => "not started",
        Ending::Failed(TrialError::Stopped) => "stopped",
        Ending::Failed(TrialError::Crashed) => "crashed",
        Ending::Failed(_) => "failed",
    };
    turns.iter().map(ending).collect()
}

/// So much is free, and nothing else is known.
fn sample(free: u64) -> Sample {
    let usage = Usage {
        free,
        cached: 0,
        apps: 0,
        wired: 0,
        compressed: 0,
    };
    Sample {
        usage: Some(usage),
        ..Sample::default()
    }
}

fn is_part(news: &News, at: usize, part: Part) -> bool {
    *news
        == News::Tests {
            number: at,
            now: Progress::Testing(part),
        }
}

fn has_ended(news: &News, at: usize) -> bool {
    matches!(news, News::Ended { number, .. } if *number == at)
}

#[test]
fn a_failed_model_does_not_end_the_queue() {
    let row = Row::running("twin");
    let before = files(&row.desk);
    let cancel = QueueCancel::default();
    let seen = RefCell::new(Vec::new());
    let (turns, former) = row.test(Some("twin"), &cancel, |news| {
        seen.borrow_mut().push(news.clone());
        if is_part(news, 0, Part::LongText) {
            row.desk.mac.fake.world().run = Started::Crashes(0, "GGML_ASSERT\n");
        }
        if has_ended(news, 0) {
            row.desk.mac.fake.world().run = Started::Loads(2);
        }
    });
    assert_eq!(endings(&turns), ["crashed", "+", "+"]);
    assert!(turns.iter().all(|turn| !turn.began_warm));
    assert_eq!(former, Former::Started);
    // The model from before runs again, and the Mac is as it was.
    assert_eq!(row.desk.loaded(), ["twin"]);
    assert_eq!(files(&row.desk), before);
    assert_eq!(row.stored(), ["gemma", "big"]);
    assert!(!cancel.is_cancelled());
    let last = seen.into_inner().pop();
    assert_eq!(last, Some(News::StartsFormer(Phase::Loading)));
}

#[test]
fn the_same_file_in_both_programs_gives_two_rows() {
    let row = Row::new();
    let (desk, fake, in_splash) = with_splash(row.desk);
    let item = Item {
        model: model(&in_splash, in_splash.runner.file().unwrap()),
        entry: in_splash,
        ..row.items[2].clone()
    };
    let mut items = vec![row.items[2].clone(), item];
    let row = Row {
        items: items.clone(),
        desk,
        ..row
    };
    let (turns, former) = row.test(None, &QueueCancel::default(), |_| {
        // Never both at once
        let is_in_splash = fake.world().running.is_some();
        assert!(!is_in_splash || row.desk.loaded().is_empty());
    });
    assert_eq!(endings(&turns), ["+", "+"]);
    assert_eq!(former, Former::AsBefore);

    let results = Results::load(&row.desk.mac.paths).unwrap();
    let mut reports = results.reports;
    assert_eq!(
        reports
            .iter()
            .map(|r| r.subject.program)
            .collect::<Vec<_>>(),
        [Program::LlamaServer, Program::Splash]
    );
    // Here, they are two files.
    reports[0].subject.file = reports[1].subject.file.clone();
    let rows = compare::rows(reports.iter(), |_| Estimate::about(1));
    assert_eq!(rows.len(), 2);
    let comparison = Comparison::new(&rows);
    let differences = comparison.differences();
    assert!(differences.contains(&Setting::Program), "{differences:?}");
    assert!(!differences.contains(&Setting::Thinking), "{differences:?}");

    // The model that ran before in Splash comes back.
    let in_splash = items.pop().unwrap().entry;
    let start = (row.desk.control).start(&in_splash, &[], &Cancel::default(), &|_| {});
    assert_eq!(start, Ok(Outcome::Ready));
    let row = Row { items, ..row };
    let options = row.desk.options();
    let news = |_: News| {};
    let former = row.desk.control.test_all(
        &row.items,
        Some(&in_splash),
        &options,
        &QueueCancel::default(),
        &news,
    );
    assert_eq!(former, Former::Started);
    assert!(fake.world().running.is_some());
    assert_eq!(row.desk.loaded(), [""; 0]);
}

#[test]
fn without_a_model_from_before_nothing_runs_afterwards() {
    let row = Row::new();
    let before = files(&row.desk);
    let (turns, former) = row.test(None, &QueueCancel::default(), |_| {});
    assert_eq!((endings(&turns), former), (vec!["+"; 3], Former::AsBefore));
    row.desk.assert_as_before(&before);
}

#[test]
fn a_model_that_never_makes_room_just_goes_on() {
    let mut row = Row::running("small");
    row.items.truncate(1);
    let pid = row.desk.mac.fake.world().pid;
    let (turns, former) = row.test(Some("small"), &QueueCancel::default(), |_| {});
    assert_eq!((endings(&turns), former), (vec!["+"], Former::AsBefore));
    assert_eq!(row.desk.mac.fake.world().pid, pid);
}

#[test]
fn another_selection_than_the_running_model_stays_too() {
    let row = Row::running("twin");
    row.desk.select("small");
    let before = files(&row.desk);
    let (_, former) = row.test(Some("twin"), &QueueCancel::default(), |_| {});
    assert_eq!(former, Former::Started);
    assert_eq!(files(&row.desk), before);
}

#[test]
fn one_test_or_all_of_them_can_be_cancelled() {
    let row = Row::running("twin");
    let before = files(&row.desk);
    let cancel = QueueCancel::default();
    let (turns, former) = row.test(Some("twin"), &cancel, |news| {
        if is_part(news, 0, Part::LongText) {
            cancel.cancel_one(0);
            assert!(cancel.is_one_cancelled(0) && !cancel.is_cancelled());
        }
        if has_ended(news, 1) {
            // Too late for this one, and nothing happens to the next one.
            cancel.cancel_one(1);
            assert!(!cancel.is_one_cancelled(2));
        }
    });
    assert_eq!(endings(&turns), ["cancelled", "+", "+"]);
    assert_eq!(
        (former, files(&row.desk)),
        (Former::Started, before.clone())
    );

    // The window shows the next one a moment before it begins.
    let cancel = QueueCancel::default();
    let (turns, former) = row.test(Some("twin"), &cancel, |news| {
        if has_ended(news, 0) {
            cancel.cancel_one(1);
            assert!(cancel.is_one_cancelled(1) && !cancel.is_cancelled());
        }
    });
    assert_eq!(endings(&turns), ["+", "cancelled", "+"]);
    assert_eq!(
        (former, files(&row.desk)),
        (Former::Started, before.clone())
    );

    let cancel = QueueCancel::default();
    let (turns, former) = row.test(Some("twin"), &cancel, |news| {
        if is_part(news, 1, Part::ShortText) {
            cancel.cancel_all();
        }
    });
    assert_eq!(endings(&turns), ["+", "cancelled", "cancelled"]);
    assert_eq!(row.desk.loaded(), ["twin"]);
    assert_eq!(
        (former, files(&row.desk)),
        (Former::Started, before.clone())
    );

    // Something else is going to be started, so nothing may be in its way.
    let cancel = QueueCancel::default();
    let (turns, former) = row.test(Some("twin"), &cancel, |news| {
        if is_part(news, 0, Part::ShortText) {
            cancel.give_way();
        }
    });
    assert_eq!(
        (endings(&turns), former),
        (vec!["cancelled"; 3], Former::LeftAlone)
    );
    row.desk.assert_as_before(&before);
}

#[test]
fn a_question_that_comes_up_later_leaves_one_out() {
    let row = Row::new();
    let before = files(&row.desk);
    // The user loads a model in LM Studio, and unloads it again.
    let (turns, _) = row.test(None, &QueueCancel::default(), |news| {
        let studio = &row.desk.studio;
        if has_ended(news, 0) {
            studio.outside(|world| world.load("maker/gpt", "maker/gpt", Some(8192)));
        }
        if has_ended(news, 1) {
            studio.outside(|world| {
                let models = world.models.iter_mut();
                models.for_each(|model| model.instances.clear());
            });
        }
    });
    assert_eq!(endings(&turns), ["+", "asks", "+"]);
    let Ending::Asks(occupants) = &turns[1].tested.ending else {
        unreachable!();
    };
    assert!(matches!(&occupants[..], [Occupant::LmStudio(_)]));
    row.desk.assert_as_before(&before);
}

#[test]
fn everything_is_asked_before_and_a_yes_counts_once() {
    let mut row = Row::new();
    assert_eq!(
        row.desk.control.questions(&row.items),
        [vec![], vec![], vec![]]
    );
    row.desk
        .studio
        .outside(|world| world.load("maker/gpt", "maker/gpt", Some(8192)));
    let questions = row.desk.control.questions(&row.items);
    assert!(questions.iter().all(|question| question.len() == 1));
    assert_eq!(row.desk.mac.fake.world().calls, [""; 0]);
    assert_eq!(row.desk.loaded(), ["maker/gpt"]);

    // The first test unloads it. The user loads it again, so it is needed.
    for (item, agreed) in row.items.iter_mut().zip(questions) {
        item.agreed = agreed;
    }
    let (turns, _) = row.test(None, &QueueCancel::default(), |news| {
        if has_ended(news, 0) {
            let studio = &row.desk.studio;
            studio.outside(|world| world.load("maker/gpt", "maker/gpt", Some(8192)));
        }
    });
    assert_eq!(endings(&turns), ["+", "asks", "asks"]);
    assert_eq!(row.desk.loaded(), ["maker/gpt"]);
}

#[test]
fn a_model_that_runs_already_needs_no_answer() {
    let row = Row::running("small");
    *row.sample.lock().unwrap() = sample(GB);
    let questions = row.desk.control.questions(&row.items);
    assert_eq!(questions[0], []);
    assert!(matches!(questions[2][..], [Occupant::OtherApps(_)]));
}

#[test]
fn what_somebody_starts_in_between_is_left_alone() {
    for at in [0, 1] {
        let row = Row::running("twin");
        let (turns, former) = row.test(Some("twin"), &QueueCancel::default(), |news| {
            if has_ended(news, at) {
                row.desk.mac.fake.outside(|world| world.llm_start("small"));
            }
        });
        let expected = [["+", "occupied", "occupied"], ["+", "+", "occupied"]];
        assert_eq!(endings(&turns), expected[at]);
        assert_eq!(former, Former::LeftAlone);
        assert_eq!(row.desk.loaded(), ["small"]);
        assert_eq!(row.desk.selected().as_deref(), Some("small\n"));
    }
}

#[test]
fn what_somebody_stops_does_not_come_back() {
    let row = Row::running("twin");
    let (turns, former) = row.test(Some("twin"), &QueueCancel::default(), |news| {
        if is_part(news, 2, Part::ShortText) {
            row.desk.mac.fake.outside(|world| world.llm_stop());
        }
    });
    assert_eq!(endings(&turns), ["+", "+", "stopped"]);
    assert_eq!(former, Former::LeftAlone);
    assert_eq!(row.desk.loaded(), [""; 0]);
    assert_eq!(row.desk.selected().as_deref(), Some("twin\n"));
}

#[test]
fn the_next_one_waits_for_a_cool_mac() {
    let mut row = Row::new();
    row.items.truncate(2);
    row.desk.timing = Timing {
        between: Duration::from_secs(20),
        cooling: Duration::from_secs(20),
        ..TIMING
    };
    let is_warm = |is_warm: bool| {
        let heat = if is_warm { Heat::Fair } else { Heat::Normal };
        row.desk.around.lock().unwrap().heat = Some(heat);
    };
    let rests = RefCell::new(Vec::new());
    let (turns, _) = row.test(None, &QueueCancel::default(), |news| {
        if let News::Rests { number, why } = news {
            rests.borrow_mut().push((*number, *why));
            is_warm(false);
        }
        if has_ended(news, 0) {
            is_warm(true);
        }
    });
    assert_eq!(rests.take(), [(1, Rest::Heat)]);
    assert_eq!(endings(&turns), ["+", "+"]);
    assert!(!turns[1].began_warm);

    // It does not get cool. The test itself does not wait again: that would take 40 seconds here.
    row.desk.timing.between = Duration::from_millis(20);
    let cools = RefCell::new(0);
    let start = Instant::now();
    let (turns, _) = row.test(None, &QueueCancel::default(), |news| {
        if has_ended(news, 0) {
            is_warm(true);
        }
        *cools.borrow_mut() += usize::from(is_part(news, 1, Part::CoolingDown));
    });
    assert_eq!(endings(&turns), ["+", "+"]);
    assert_eq!((turns[0].began_warm, turns[1].began_warm), (false, true));
    assert_eq!(cools.take(), 0);
    assert!(start.elapsed() < Duration::from_secs(20));
    let Ending::Done { report, .. } = &turns[1].tested.ending else {
        unreachable!();
    };
    assert_eq!(report.doubts(), [crate::trial::Doubt::Heat(Heat::Fair)]);
}

#[test]
fn a_rest_can_be_cancelled() {
    let mut row = Row::new();
    row.desk.timing.between = Duration::from_secs(20);
    let cancel = QueueCancel::default();
    let start = Instant::now();
    let (turns, _) = row.test(None, &cancel, |news| {
        if has_ended(news, 0) {
            row.desk.around.lock().unwrap().heat = Some(Heat::Serious);
        }
        match news {
            News::Rests { number: 1, .. } => cancel.cancel_one(1),
            News::Rests { .. } => cancel.cancel_all(),
            _ => {}
        }
    });
    assert_eq!(endings(&turns), ["+", "cancelled", "cancelled"]);
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn the_next_one_waits_for_free_memory() {
    let mut row = Row::new();
    row.items.truncate(2);
    row.desk.timing.between = Duration::from_secs(20);
    *row.sample.lock().unwrap() = sample(100 * GB);
    let rests = RefCell::new(Vec::new());
    let test = |row: &Row, then: Option<u64>| {
        let (turns, _) = row.test(None, &QueueCancel::default(), |news| {
            if has_ended(news, 0) {
                *row.sample.lock().unwrap() = sample(GB);
            }
            if let News::Rests { why, .. } = news {
                rests.borrow_mut().push(*why);
                if let Some(available) = then {
                    *row.sample.lock().unwrap() = sample(available);
                }
            }
        });
        *row.sample.lock().unwrap() = sample(100 * GB);
        (endings(&turns), rests.take())
    };
    let expected = (vec!["+", "+"], vec![Rest::Memory]);
    assert_eq!(test(&row, Some(100 * GB)), expected);

    // Other apps have taken it. Nobody has agreed to that.
    row.desk.timing.between = Duration::from_millis(20);
    assert_eq!(test(&row, None), (vec!["+", "asks"], vec![Rest::Memory]));

    // With a yes from the beginning, waiting would change nothing.
    row.desk.timing.between = Duration::from_secs(20);
    *row.sample.lock().unwrap() = sample(GB);
    let mut questions = row.desk.control.questions(&row.items);
    assert!(matches!(questions[1][..], [Occupant::OtherApps(_)]));
    row.items[1].agreed = questions.remove(1);
    *row.sample.lock().unwrap() = sample(100 * GB);
    assert_eq!(test(&row, None), (vec!["+", "+"], vec![]));
}

#[test]
fn a_former_model_that_does_not_start_is_reported() {
    let row = Row::running("twin");
    let (turns, former) = row.test(Some("twin"), &QueueCancel::default(), |news| {
        if has_ended(news, 2) {
            row.desk.mac.fake.world().run = Started::Exits(1, "error: unknown argument: --x\n");
        }
    });
    assert_eq!(endings(&turns), ["+"; 3]);
    assert!(matches!(former, Former::NotStarted(_)), "{former:?}");
    assert_eq!(row.desk.selected().as_deref(), Some("twin\n"));
}

#[test]
fn a_model_of_lm_studio_comes_back_too() {
    let mut row = Row::new();
    row.items.remove(1);
    let gemma = Entry::for_lm_studio("maker/gemma", 32_768, &[]);
    let name = gemma.model_name();
    row.desk
        .studio
        .outside(|world| world.load("maker/gemma", &name, Some(32_768)));
    let options = row.desk.options();
    let cancel = QueueCancel::default();
    let control = &row.desk.control;
    let former = control.test_all(&row.items, Some(&gemma), &options, &cancel, &|_| {});
    assert_eq!(former, Former::Started);
    assert_eq!(row.desk.loaded(), [name.as_str()]);
    let world = row.desk.studio.world();
    let mut models = world.models.iter();
    let loaded = models.find(|model| model.key == "maker/gemma").unwrap();
    assert_eq!(loaded.instances, [(name, Some(32_768))]);
}

#[test]
fn a_former_model_that_nobody_knows_is_reported() {
    let row = Row::running("twin");
    let (turns, former) = row.test(None, &QueueCancel::default(), |_| {});
    assert_eq!((endings(&turns), former), (vec!["+"; 3], Former::Unknown));
    assert_eq!(row.desk.mac.fake.world().pid, None);

    // Nothing has happened to it if no test has begun.
    let row = Row::running("twin");
    let cancel = QueueCancel::default();
    cancel.cancel_all();
    let (_, former) = row.test(None, &cancel, |_| {});
    assert_eq!(former, Former::AsBefore);
    assert!(row.desk.mac.fake.world().pid.is_some());
}

#[test]
fn a_second_copy_that_tests_blocks_all_of_them() {
    let row = Row::new();
    let paths = &row.desk.mac.paths;
    let _lock = control::lock_file(&paths.trial_lock()).unwrap();
    let (turns, former) = row.test(None, &QueueCancel::default(), |_| {});
    assert_eq!(former, Former::AsBefore);
    let busy = Ending::Failed(TrialError::Busy);
    assert!(turns.len() == 3 && turns.iter().all(|turn| turn.tested.ending == busy));
    assert_eq!(row.desk.mac.fake.world().calls, [""; 0]);
    assert!(fs::read(paths.test_results()).is_err());
}

/// The server gives a conversation less than the entry says, for example with `--parallel`.
#[test]
fn a_result_remembers_the_setting_of_its_entry() {
    let mut row = Row::new();
    row.items.truncate(1);
    row.desk.mac.fake.world().context = 32_768;
    let (turns, _) = row.test(None, &QueueCancel::default(), |_| {});
    let Ending::Done { report, .. } = &turns[0].tested.ending else {
        panic!("{turns:?}");
    };
    let subject = &report.subject;
    assert_eq!(
        (subject.context, subject.asked_context),
        (32_768, Some(65_536))
    );
    assert!(crate::compare::is_setting_of(subject, &row.items[0].entry));
}
