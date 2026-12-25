//! The memory in the window: always with samples of a test, never with the ones of this Mac.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use llm_core::control::{Occupant, Others};
use llm_core::lm_studio::Instance;
use llm_core::system::{Memory, Pressure, RAISE_LIMIT, Sample, Shortage, Swap, Usage};
use llm_core::zsh_sync::State as ListState;

use super::lm_studio::{Both, KEY, instance, loaded, mistral, question};
use super::*;
use crate::testing::ROOMY;

/// An IDE and a browser are open: 14.5 GB can be had.
const BUSY: Sample = Sample {
    free_percent: Some(77),
    usage: Some(Usage {
        free: GB / 2,
        cached: 7 * GB,
        apps: 14 * GB,
        wired: 3 * GB,
        compressed: GB / 2,
    }),
    ..ROOMY
};

/// A large model runs, and somebody opens a browser.
pub const CRITICAL: Sample = Sample {
    free_percent: Some(4),
    pressure: Some(Pressure::Critical),
    swap: Some(Swap {
        used: 46 * GB / 10,
        total: 6 * GB,
    }),
    ..BUSY
};

pub const HIGH: Sample = Sample {
    pressure: Some(Pressure::High),
    ..CRITICAL
};

/// The notice that memory is almost full
fn notice(html: &str) -> Option<String> {
    let text = |texts: &Texts| {
        let all = (texts.ram_critical)("qwen3.5");
        let found = text_of(html).contains(&all);
        found.then_some(all)
    };
    text(&DE).or_else(|| text(&EN))
}

fn boxes(html: &str) -> usize {
    html.matches(r#"class="notice"#).count()
}

/// What the details say about this moment
fn room(html: &str) -> String {
    let (_, rest) = html.split_once(r#"<div class="room">"#).unwrap_or_default();
    text_of(&format!(
        ">{}",
        rest.split_once("</div>").unwrap_or_default().0
    ))
}

fn run_small(app: &mut TestApp) {
    app.change_server(|mut server| {
        let mut seen = seen(ready("qwen3.5-9b"), "qwen3.5").unwrap();
        seen.running_since = Instant::now().checked_sub(Duration::from_secs(12 * 60 + 5));
        server.seen.set(Some(seen));
    });
}

fn nothing_else(app: &mut TestApp) {
    app.change_server(|mut server| {
        server.seen.set(seen(State::Stopped, "qwen3.5"));
        server.others.set(loaded(Vec::new()));
    });
}

/// The terminal commands do not have the last change yet.
fn change_lists(app: &mut TestApp) {
    app.change_models(|mut models| {
        if let Some(look) = models.sync.look.write().as_mut() {
            look.state = ListState::Behind;
        }
    });
}

#[test]
fn the_sidebar_shows_the_memory_in_words_and_numbers() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let mut show = |sample: Sample| {
            let html = app.change_memory(sample);
            (parts(&html).memory, html)
        };
        let lines = |free: &str, word: &str, swap: &str| {
            format!(
                "{} {} {free} {} {word} {} {swap} {}",
                texts.ram,
                texts.ram_free,
                texts.pressure,
                texts.swap,
                (texts.pressure_is)(word)
            )
        };
        let gb = |tenths: f64| format!("{} GB", language.decimal(tenths, 1));

        let (memory, _) = show(ROOMY);
        assert_eq!(memory, lines("82 %", texts.pressure_normal, &gb(0.8)));
        let (memory, html) = show(HIGH);
        assert_eq!(memory, lines("4 %", texts.pressure_high, &gb(4.6)));
        assert!(html.contains(r#"<dd class="high""#));
        let (memory, html) = show(CRITICAL);
        assert_eq!(memory, lines("4 %", texts.pressure_critical, &gb(4.6)));
        assert!(html.contains(r#"<dd class="critical""#));
        // No model runs, so there is nothing to stop.
        assert_eq!(boxes(&html), 0);

        // The unit stays the same, and what macOS does not say is not a zero.
        let swap = Some(Swap { used: 0, total: 0 });
        let (memory, _) = show(Sample { swap, ..ROOMY });
        assert!(memory.contains(&gb(0.0)), "{memory}");
        let (memory, _) = show(Sample::default());
        let unknown = texts.unknown;
        assert_eq!(memory, lines(unknown, unknown, unknown));
    }
}

#[test]
fn only_the_pressure_is_read_out() {
    let home = home_with_entries();
    let mut app = start(&home, Language::English);
    let spoken = |html: &str| {
        let (_, memory) = html.split_once(r#"<section class="memory""#).unwrap();
        let (_, rest) = memory.split_once(r#"class="only-spoken""#).unwrap();
        rest.split_once("</p>").unwrap().0.to_owned()
    };
    let before = spoken(&app.change_memory(ROOMY));
    assert!(before.contains(r#"role="status""#));
    let free_percent = Some(40);
    let numbers = Sample {
        free_percent,
        ..BUSY
    };
    assert_eq!(spoken(&app.change_memory(numbers)), before);
    let after = spoken(&app.change_memory(HIGH));
    assert!(after.contains("Memory pressure: high"), "{after}");
}

#[test]
fn a_running_model_shows_its_context_and_how_long_it_runs() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        run_small(&mut app);
        let parts = parts(&app.html());
        let time = language.duration(Duration::from_secs(12 * 60));
        let expected = format!(
            "{} {}",
            (texts.with_context)("64K"),
            (texts.runs_for)(&time)
        );
        assert_eq!(parts.runs, expected);
        // The minutes would be read out again and again.
        assert!(!parts.announced.contains(&time));

        // LM Studio says the context, but not the time.
        let html = app.change_server(|mut server| {
            server.seen.set(seen(State::Stopped, ""));
            server.others.set(loaded(vec![instance(KEY, Some(8192))]));
        });
        assert_eq!(super::parts(&html).runs, (texts.with_context)("8K"));
        let html = app.change_server(|mut server| server.others.set(loaded(Vec::new())));
        assert_eq!(super::parts(&html).runs, "");
    }
}

#[test]
fn a_full_memory_is_one_notice_that_stays_closed() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        run_small(&mut app);
        assert_eq!(notice(&app.change_memory(HIGH)), None);
        let html = app.change_memory(CRITICAL);
        assert!(notice(&html).is_some());
        assert_eq!(boxes(&html), 1);
        let (_, own) = html.split_once(r#"class="notice""#).unwrap();
        let stop = format!(r#"aria-label="{}""#, (texts.stop_key)("qwen3.5"));
        assert!(own.contains(&stop) && own.contains(texts.close));
        // On every screen
        let html = app.change(|mut state| state.screen.set(Screen::Tests));
        assert!(notice(&html).is_some());
        // It does not come and go at the edge.
        assert!(notice(&app.change_memory(HIGH)).is_some());
        assert_eq!(notice(&app.change_memory(ROOMY)), None);

        app.change_memory(CRITICAL);
        assert_eq!(notice(&app.click(texts.close)), None);
        for sample in [HIGH, CRITICAL, HIGH, CRITICAL] {
            assert_eq!(notice(&app.change_memory(sample)), None);
        }
        app.change_memory(ROOMY);
        assert!(notice(&app.change_memory(CRITICAL)).is_some());

        // Closed is only closed for this model.
        app.click(texts.close);
        app.change_server(|mut server| server.seen.set(seen(State::Stopped, "qwen3.5")));
        app.change_memory(CRITICAL);
        run_small(&mut app);
        assert!(notice(&app.change_memory(CRITICAL)).is_some());

        // Loading a model fills the memory for a moment. Afterwards, high is not critical.
        app.change_memory(ROOMY);
        app.change_server(|mut server| {
            server
                .action
                .set(starting(&home, "qwen3.5", Phase::Loading));
        });
        assert_eq!(notice(&app.change_memory(CRITICAL)), None);
        let html = app.change_server(|mut server| server.action.set(None));
        assert_eq!(notice(&html), None);
        assert_eq!(notice(&app.change_memory(HIGH)), None);
        assert!(notice(&app.change_memory(CRITICAL)).is_some());

        // Nothing is left to stop.
        let html = app.change_server(|mut server| {
            server.seen.set(seen(State::Stopped, "qwen3.5"));
        });
        assert_eq!(notice(&html), None);
    }
}

#[test]
fn one_message_at_a_time() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        change_lists(&mut app);
        let lists = texts.zsh_behind;
        assert!(shows(&app.html(), lists));

        // The reason may tell the user to look at the message about the lists.
        let problem = Problem {
            task: Task::Start(Some("qwen3.8".to_owned())),
            failure: Reason::NotInZshList.into(),
        };
        let title = (texts.start_failed)("qwen3.8");
        let html = app.change_server(|mut server| server.problem.set(Some(problem)));
        assert!(shows(&html, lists) && shows(&html, &title));
        assert_eq!(boxes(&html), 2);

        run_small(&mut app);
        let html = app.change_memory(CRITICAL);
        assert!(notice(&html).is_some() && !shows(&html, lists) && !shows(&html, &title));
        assert_eq!(boxes(&html), 1);

        let consent = Consent::Start(too_big(&home), Vec::new());
        let html = app.change_server(|mut server| server.consent.set(Some(consent)));
        assert!(question(&html).is_some() && notice(&html).is_none());
        assert_eq!(boxes(&html), 1);
        // The question is only on the first screen, so it hides nothing on the others.
        let html = app.change(|mut state| state.screen.set(Screen::Tests));
        assert!(notice(&html).is_some());
        app.change(|mut state| state.screen.set(Screen::Models));

        // Everything that had to wait is still there.
        assert!(notice(&app.click(texts.cancel)).is_some());
        let html = app.change_memory(ROOMY);
        assert!(shows(&html, lists) && shows(&html, &title));
    }
}

#[test]
fn the_details_say_whether_there_is_room_now() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        nothing_else(&mut app);
        app.change_models(|models| models.select(TIGHT));
        assert_eq!(room(&app.change_memory(ROOMY)), texts.room_enough);
        let missing = |html: &str| {
            let size = language.size(4 * GB + GB / 2);
            assert_eq!(room(html), (texts.room_short)(&size));
        };
        missing(&app.change_memory(BUSY));
        // A small change of the apps does not change the text.
        let usage = BUSY.usage.map(|usage| Usage {
            apps: usage.apps + GB / 10,
            ..usage
        });
        missing(&app.change_memory(Sample { usage, ..BUSY }));
        let html = app.change_memory(Sample::default());
        assert_eq!(room(&html), texts.room_unknown);

        // More free memory does not help a model that is too big.
        app.change_models(|models| models.select(HUGE));
        assert_eq!(room(&app.change_memory(BUSY)), "");
        // This one runs already.
        app.change_models(|models| models.select(SMALL));
        assert_eq!(room(&app.change_memory(ROOMY)), texts.room_enough);
        run_small(&mut app);
        assert_eq!(room(&app.html()), "");
    }
}

#[test]
fn the_details_warn_of_swap_a_low_limit_and_ollama() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        nothing_else(&mut app);
        app.change_models(|models| models.select(SMALL));
        let swap = (texts.much_swap)(&language.size(4_600_000_000));
        let swapped = Sample {
            swap: CRITICAL.swap,
            ..ROOMY
        };
        let html = app.change_memory(swapped);
        assert_eq!(room(&html), format!("{} {swap}", texts.room_enough));

        // The Mac was restarted, and nothing has set the limit again.
        app.change_memory(ROOMY);
        let html = app.change_models(|mut models| {
            if let Some(overview) = models.overview.write().as_mut() {
                overview.limit = Ok(MemoryLimit::new(0, 24 << 30));
            }
        });
        let (now, better) = (language.size(17_179_869_184), language.size(21_474_836_480));
        let limit = (texts.low_limit)(&now, &better);
        let expected = format!("{} {limit} {RAISE_LIMIT}", texts.room_enough);
        assert_eq!(room(&html), expected);
        with_fixed_limit(&mut app);

        let html = app.change_server(|mut server| {
            server.others.set(Some(Others {
                ollama: Some(vec![mistral()]),
                ..loaded(Vec::new()).unwrap()
            }));
        });
        assert!(room(&html).contains("ollama stop mistral:latest"));
    }
}

#[test]
fn one_question_for_everything_that_speaks_against_a_start() {
    let home = home_with_entries();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let mut ask = |wish: Wish, occupants: Vec<Occupant>| {
            let html = app.change_server(|mut server| {
                server.consent.set(Some(Consent::Start(wish, occupants)));
            });
            assert_eq!(boxes(&html), 1);
            question(&html).unwrap()
        };
        let apps = Occupant::OtherApps(Shortage {
            missing: 6 * GB + GB / 2,
            apps: 12 * GB,
        });
        let short = (texts.short_of_memory)(&language.size(6_500_000_000), &language.size(12 * GB));
        let small = Wish::from(entry(&home, "qwen3.5"));
        let anyway = (texts.start_anyway_question)("qwen3.5");
        let (cancel, yes) = (texts.cancel, texts.start_anyway);
        let asked = ask(small, vec![apps.clone()]);
        assert_eq!(asked, format!("{short} {anyway} {cancel} {yes}"));

        let foreign = instance(KEY, Some(8192));
        let everything = vec![
            Occupant::LmStudio(foreign),
            Occupant::Ollama(mistral()),
            apps,
        ];
        let asked = ask(too_big(&home), everything);
        let need = format!("{} {}", texts.about, language.size(24_800_000_000));
        let big = (texts.too_big_question)(&need, &language.size(21_474_836_480));
        assert!(asked.starts_with(&format!("{big} {short} mistral:latest")));
        let end = (texts.unload_question)(1, "qwen4");
        let yes = texts.unload_and_start;
        assert!(
            asked.ends_with(&format!("LM Studio{} {end} {cancel} {yes}", {
                if language == Language::German {
                    " geladen."
                } else {
                    "."
                }
            }))
        );
    }
}

/// A sample that a test can change while the app looks at it again and again
fn changing(first: Sample) -> (Arc<Mutex<Sample>>, Memory) {
    let shared = Arc::new(Mutex::new(first));
    let source = shared.clone();
    (shared, Memory::new(move || *source.lock().unwrap()))
}

#[test]
fn a_start_with_short_memory_asks_before_anything_is_stopped() {
    let (sample, memory) = changing(ROOMY);
    let mut both = Both::with_memory(Language::English, memory);
    both.wait_for_sidebar("Stopped");
    both.app.change_models(|models| models.select(SMALL));
    both.app.click(EN.start);
    both.wait_for_sidebar("Running qwen3.5 Stop");

    // 3 GB can be had, and nothing of it comes back from the model that runs.
    *sample.lock().unwrap() = Sample {
        usage: Some(Usage {
            free: 0,
            cached: 0,
            apps: 6 * GB,
            wired: 3 * GB,
            compressed: 15 * GB,
        }),
        ..ROOMY
    };
    both.app.change_models(|models| models.select(MLX));
    both.app.wait_for(|html| room(html).contains("are missing"));
    both.app.click(EN.switch);
    let html = both.app.wait_for(|html| question(html).is_some());
    let asked = question(&html).unwrap();
    assert!(
        asked.contains("because other apps use about 6.0 GB"),
        "{asked}"
    );
    assert!(asked.ends_with("Start gemma-4-26b anyway? Cancel Start anyway"));
    let journal = || both.studio.world().journal.lock().unwrap().clone();
    assert_eq!(journal(), ["+ qwen3.5"]);
    assert!(parts(&html).sidebar.contains("Running qwen3.5"));

    both.app.click(EN.start_anyway);
    let html = both.wait_for_sidebar("Running gemma-4-26b in LM Studio Stop");
    assert_eq!(question(&html), None);
    // The app has loaded it itself, so it knows since when.
    assert_eq!(parts(&html).runs, "64K context For less than 1 min");
    let journal = both.studio.world().journal.lock().unwrap().clone();
    assert_eq!(
        journal,
        ["+ qwen3.5", "- qwen3.5", "+ llm-manager/gemma-4-26b"]
    );
}

#[test]
fn an_entry_without_a_limit_for_old_prompts_says_so() {
    let home = home_with_entries();
    let mut registry = Registry::load(&home.paths).unwrap().unwrap();
    let limited = registry.entries.iter_mut().find(|e| e.key == "qwen3.8-mtp");
    limited.unwrap().extra_flags = vec!["--cache-ram".to_owned(), "1024".to_owned()];
    std::fs::remove_file(home.paths.models_file()).unwrap();
    registry.save(&home.paths).unwrap();

    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let hint = (texts.keeps_prompts)(&language.size(8_589_934_592));
        let html = app.change_models(|models| models.select(TIGHT));
        assert_eq!(html.matches(&hint).count(), 1);
        assert!(!html.contains(&(texts.limit_prompts_of)("qwen3.8-mtp")));
        // The button opens the form of this entry. The app adds nothing by itself.
        let html = app.click(&(texts.limit_prompts_of)("qwen3.8"));
        assert!(html.contains(r#"<form class="edit""#) && html.contains(r#"value="qwen3.8""#));
        assert!(!html.contains("--cache-ram") && html.contains("edit-flags"));

        // LM Studio has no such flag.
        app.change_models(|models| models.leave_form());
        let html = app.change_models(|models| models.select(MLX));
        assert!(!html.contains(&hint));
    }
}

/// Pages for people to look at, see the function with the same name for llama-server.
pub fn preview(language: Language, write: impl Fn(&str, &str)) {
    let home = home_with_entries();
    let mut app = start(&home, language);
    let big = |app: &mut TestApp| {
        app.change_server(|mut server| {
            let mut seen = seen(ready("qwen3.8-27b"), "qwen3.8").unwrap();
            seen.running_since = Instant::now().checked_sub(Duration::from_secs(3 * 3600 + 725));
            server.seen.set(Some(seen));
        });
    };
    let foreign = || Instance {
        display_name: Some("Qwen3.6 35B A3B".to_owned()),
        size_bytes: Some(22_100_000_000),
        ..instance("qwen3.6-35b-a3b", Some(8192))
    };
    let apps = || {
        Occupant::OtherApps(Shortage {
            missing: 6 * GB + GB / 2,
            apps: 12 * GB,
        })
    };

    nothing_else(&mut app);
    app.change_models(|models| models.select(TIGHT));
    write("90-room-enough", &app.change_memory(ROOMY));
    write("91-room-short", &app.change_memory(BUSY));
    app.change_models(|models| models.select(SMALL));
    app.change_models(|mut models| {
        if let Some(overview) = models.overview.write().as_mut() {
            overview.limit = Ok(MemoryLimit::new(0, 24 << 30));
        }
    });
    app.change_server(|mut server| {
        server.others.set(Some(Others {
            ollama: Some(vec![mistral()]),
            ..loaded(Vec::new()).unwrap()
        }));
    });
    let swap = CRITICAL.swap;
    write("92-all-hints", &app.change_memory(Sample { swap, ..BUSY }));
    with_fixed_limit(&mut app);
    write("93-unknown", &app.change_memory(Sample::default()));

    nothing_else(&mut app);
    big(&mut app);
    app.change_models(|models| models.select(TIGHT));
    let free_percent = Some(12);
    let running = Sample {
        free_percent,
        ..ROOMY
    };
    write("94-running", &app.change_memory(running));
    write("95-pressure-high", &app.change_memory(HIGH));
    write("96-memory-full", &app.change_memory(CRITICAL));
    let html = app.change(|mut state| state.screen.set(Screen::Settings));
    write("97-memory-full-on-another-screen", &html);
    app.change(|mut state| state.screen.set(Screen::Models));

    // Both of them have to wait while the memory is full.
    change_lists(&mut app);
    let problem = Problem {
        task: Task::Start(Some("qwen3.8".to_owned())),
        failure: Reason::NotInZshList.into(),
    };
    let html = app.change_server(|mut server| server.problem.set(Some(problem)));
    write("98-memory-full-and-everything-else", &html);
    let html = app.change_memory(ROOMY);
    write("99-failed-with-lists", &html);

    app.change_memory(BUSY);
    let mut ask = |name: &str, wish: Wish, occupants: Vec<Occupant>| {
        let html = app.change_server(|mut server| {
            server.consent.set(Some(Consent::Start(wish, occupants)));
        });
        write(name, &html);
    };
    let small = || Wish::from(entry(&home, "qwen3.8-mtp"));
    ask("100-question-short", small(), vec![apps()]);
    let both = vec![Occupant::LmStudio(foreign()), apps()];
    ask("101-question-short-and-unload", small(), both);
    let all = vec![
        Occupant::LmStudio(foreign()),
        Occupant::Ollama(mistral()),
        apps(),
    ];
    ask("102-question-everything", too_big(&home), all);
}
