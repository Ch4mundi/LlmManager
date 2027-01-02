//! MLX models, and models of LM Studio and Ollama that the app has not loaded.

use std::fs;

use llm_core::control::{InOllama, Occupant, Others, Program};
use llm_core::lm_studio::{self, Instance};
use llm_core::model::Format;
use llm_core::splash::Holder;
use llm_core::system::Memory;

use super::fake_lm_studio::{FakeLmStudio, FakeModel, Load};
use super::*;

pub const KEY: &str = "google/gemma-4-26b";

fn home() -> TestHome {
    let home = home_with_entries();
    home.lms_key(KEY, "community/gemma-4-26B-A4B-it-QAT-MLX-4bit");
    home
}

/// The entry that the app makes for the MLX model
fn gemma(context: u64) -> Entry {
    Entry::for_lm_studio(KEY, context, &[])
}

pub fn instance(identifier: &str, context: Option<u64>) -> Instance {
    Instance {
        identifier: Some(identifier.to_owned()),
        context,
        key: Some(KEY.to_owned()),
        display_name: Some("Gemma 4 26B".to_owned()),
        publisher: Some("google".to_owned()),
        size_bytes: Some(15_600_000_000),
        format: Some(Format::Mlx),
        is_embedding: false,
    }
}

fn own(context: u64) -> Instance {
    instance("llm-manager/gemma-4-26b", Some(context))
}

pub fn loaded(instances: Vec<Instance>) -> Option<Others> {
    Some(Others {
        lm_studio: lm_studio::State::Running {
            loaded: instances,
            keys: vec![KEY.to_owned()],
        },
        ollama: Some(Vec::new()),
    })
}

pub fn mistral() -> InOllama {
    InOllama {
        name: "mistral:latest".to_owned(),
        size_bytes: Some(5_137_025_024),
        is_embedding: false,
    }
}

fn starting_gemma(phase: Phase) -> Option<Action> {
    let loading_since = match phase {
        Phase::LateLoad { until } => Some(until),
        Phase::Loading => Some(std::time::Instant::now()),
        _ => None,
    };
    Some(Action::Start {
        entry: gemma(65_536),
        phase: Some(phase),
        loading_since,
        cancel: Cancel::default(),
    })
}

/// The part with the address for other programs
pub fn connection(html: &str) -> String {
    let (_, rest) = html
        .split_once(r#"class="part connection""#)
        .unwrap_or_default();
    let (part, _) = rest.split_once("</section>").unwrap_or_default();
    text_of(part)
}

/// The question above the list
pub fn question(html: &str) -> Option<String> {
    let (_, rest) = html.split_once(r#"class="notice question""#)?;
    let (part, _) = rest.split_once(r#"class="toolbar""#)?;
    Some(text_of(part))
}

#[test]
fn an_mlx_model_has_the_same_words_and_buttons() {
    let home = home();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(MLX));
        let mut show = |state: Option<Seen>, others: Option<Others>, action: Option<Action>| {
            let html = app.change_server(|mut server| {
                server.seen.set(state);
                server.others.set(others);
                server.action.set(action);
            });
            (parts(&html), html)
        };
        let server = texts.server;
        let stopped = || seen(State::Stopped, "qwen3.5");
        let chosen = (texts.starts_with_chosen)("64K");

        // Whether LM Studio runs makes no difference before the click.
        let closed = Some(Others {
            lm_studio: lm_studio::State::Closed,
            ollama: Some(Vec::new()),
        });
        for others in [closed.clone(), loaded(Vec::new())] {
            let (parts, html) = show(stopped(), others, None);
            assert_eq!(parts.sidebar, format!("{server} {}", texts.server_stopped));
            assert_eq!(parts.controls, format!("{} {chosen}", texts.start));
            assert_eq!(connection(&html), "");
            assert!(text_of(&html).contains(texts.mlx_without_entry));
        }
        // Neither does a LaunchAgent that is missing.
        let unknown = Seen::new(Err(Reason::NoAgent.into()), None);
        let (parts, html) = show(Some(unknown), closed.clone(), None);
        assert_eq!(parts.controls, format!("{} {chosen}", texts.start));
        assert!(!html.contains("disabled"));

        let (parts, _) = show(stopped(), closed, starting_gemma(Phase::StartingLmStudio));
        let word = texts.opening_lm_studio;
        assert_eq!(parts.controls, format!("{word} {}", texts.cancel));
        let place = (texts.in_program)("LM Studio");
        let expected = format!("{server} {word} gemma-4-26b {place} {}", texts.cancel);
        assert_eq!(parts.sidebar, expected);

        let (parts, _) = show(stopped(), None, starting_gemma(Phase::Loading));
        let word = texts.server_loading;
        assert_eq!(parts.controls, format!("{word} 0:00 {}", texts.cancel));
        let row = format!("gemma-4-26B-A4B-it-QAT-MLX-4bit {word}");
        assert!(parts.list.contains(&row), "{}", parts.list);

        let until = std::time::Instant::now() + Duration::from_secs(12);
        let late = starting_gemma(Phase::LateLoad { until });
        let (parts, _) = show(stopped(), None, late);
        let word = texts.server_switching;
        let expected = format!("{word} 0:12 {} {}", texts.cancel, texts.late_load_hint);
        assert_eq!(parts.controls, expected);

        // Ready, with everything that another program needs
        let running = texts.server_running;
        let (parts, html) = show(stopped(), loaded(vec![own(65_536)]), None);
        assert_eq!(parts.controls, format!("{running} {}", texts.stop));
        let expected = format!("{server} {running} Gemma 4 26B {place} {}", texts.stop);
        assert_eq!(parts.sidebar, expected);
        assert!(
            parts
                .list
                .contains(&format!("gemma-4-26B-A4B-it-QAT-MLX-4bit {running}"))
        );
        let expected = format!(
            "{} {} http://127.0.0.1:1/v1 {copy} {} llm-manager/gemma-4-26b {copy} {} {} {}",
            texts.for_programs,
            texts.address,
            texts.model_name,
            texts.context,
            language.number(65_536),
            texts.others_keep_settings,
            copy = texts.copy,
        );
        assert_eq!(connection(&html), expected);
        for spoken in [texts.copy_address, texts.copy_model_name] {
            assert!(html.contains(&format!(r#"aria-label="{spoken}""#)));
        }
        let (_, html) = show(
            stopped(),
            loaded(vec![instance("llm-manager/gemma-4-26b", None)]),
            None,
        );
        assert!(connection(&html).contains(&format!("{} {}", texts.context, texts.unknown)));

        // Loaded with another context than the one that is chosen
        let (parts, _) = show(stopped(), loaded(vec![own(32_768)]), None);
        let again = (texts.restart_with_context)("64K");
        assert_eq!(parts.controls, format!("{running} {} {again}", texts.stop));
        let target = Target::LmStudio {
            instance: own(65_536),
            agreed: false,
        };
        let (parts, _) = show(
            stopped(),
            loaded(vec![own(65_536)]),
            Some(Action::Stop(target)),
        );
        assert_eq!(parts.controls, texts.server_stopping);
    }
}

#[test]
fn models_of_others_are_shown_but_not_mixed_up() {
    let home = home();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        app.change_models(|models| models.select(MLX));
        let mut show = |state: State, others: Option<Others>| {
            let html = app.change_server(|mut server| {
                server.seen.set(seen(state, "qwen3.5"));
                server.others.set(others);
            });
            (parts(&html), html)
        };
        let (server, running) = (texts.server, texts.server_running);
        let place = (texts.in_program)("LM Studio");

        let foreign = instance(KEY, Some(8192));
        let (parts, _) = show(State::Stopped, loaded(vec![foreign.clone()]));
        let again = (texts.restart_with_context)("64K");
        let (stop, why) = (texts.stop, texts.not_from_app);
        assert_eq!(parts.controls, format!("{running} {stop} {why} {again}"));

        // Next to llama-server, which comes first
        let (parts, _) = show(ready("qwen3.5-9b"), loaded(vec![foreign.clone()]));
        let also = (texts.also_loaded)("Gemma 4 26B", "LM Studio");
        let expected = format!("{server} {running} qwen3.5 {stop} {also}");
        assert_eq!(parts.sidebar, expected);

        // A name that `lms` would take for an option, and no context
        let nameless = Instance {
            identifier: None,
            context: None,
            ..foreign.clone()
        };
        let (parts, html) = show(State::Stopped, loaded(vec![nameless]));
        assert_eq!(
            parts.sidebar,
            format!("{server} {running} Gemma 4 26B {place}")
        );
        let expected = format!("{running} {why} {} {again}", texts.unload_it_there);
        assert_eq!(parts.controls, expected);
        assert!(!connection(&html).contains(texts.model_name));

        // A small embedding model is not worth a word.
        let small = Instance {
            size_bytes: Some(84_000_000),
            is_embedding: true,
            ..foreign
        };
        let (parts, _) = show(State::Stopped, loaded(vec![small]));
        assert_eq!(parts.sidebar, format!("{server} {}", texts.server_stopped));

        let others = Others {
            lm_studio: lm_studio::State::Unclear,
            ollama: Some(vec![mistral()]),
        };
        let (parts, _) = show(State::Stopped, Some(others));
        let ollama = (texts.also_loaded)("mistral:latest", "Ollama");
        let unclear = (texts.maybe_loaded)("LM Studio");
        let expected = format!("{server} {} {ollama} {unclear}", texts.server_stopped);
        assert_eq!(parts.sidebar, expected);
    }
}

#[test]
fn the_question_names_what_is_unloaded() {
    let home = home();
    for (language, texts) in LANGUAGES {
        let mut app = start(&home, language);
        let mut ask = |occupants: Vec<Occupant>| {
            let html = app.change_server(|mut server| {
                let consent = Consent::Start(gemma(65_536).into(), occupants);
                server.consent.set(Some(consent));
            });
            question(&html).unwrap()
        };
        let size = language.size(15_600_000_000);
        let foreign = Occupant::LmStudio(instance(KEY, None));
        let line = (texts.is_loaded_in)(&format!("Gemma 4 26B ({size})"), "LM Studio");
        let one = (texts.unload_question)(1, "gemma-4-26b");
        let (cancel, yes) = (texts.cancel, texts.unload_and_start);
        let asked = ask(vec![foreign.clone()]);
        assert_eq!(asked, format!("{line} {one} {cancel} {yes}"));

        let two = (texts.unload_question)(2, "gemma-4-26b");
        let asked = ask(vec![foreign.clone(), foreign.clone()]);
        assert_eq!(asked, format!("{line} {line} {two} {cancel} {yes}"));

        // Ollama is never stopped, so there is another button.
        let anyway = (texts.start_anyway_question)("gemma-4-26b");
        let asked = ask(vec![Occupant::Ollama(mistral())]);
        let name = format!("mistral:latest ({})", language.size(5_137_025_024));
        let ollama = (texts.is_loaded_in)(&name, "Ollama");
        let hint = (texts.ollama_hint)("mistral:latest");
        let yes = texts.start_anyway;
        assert_eq!(asked, format!("{ollama} {hint} {anyway} {cancel} {yes}"));
        assert!(asked.contains("ollama stop mistral:latest"));
        // What is unloaded comes last, next to the question.
        let asked = ask(vec![foreign.clone(), Occupant::Ollama(mistral())]);
        let (and_start, ollama) = (texts.unload_and_start, format!("{ollama} {hint}"));
        let expected = format!("{ollama} {line} {one} {cancel} {and_start}");
        assert_eq!(asked, expected);
        let asked = ask(vec![Occupant::OtherProgram]);
        let port = (texts.port_is_taken)(1);
        assert_eq!(asked, format!("{port} {anyway} {cancel} {yes}"));
        // One in the terminal is ended, like a model that is unloaded.
        let mut holder = Holder {
            port: 8001,
            pid: Some(1),
            model: Some("maker/x:Q4_0".to_owned()),
        };
        let and_start = texts.unload_and_start;
        for name in [Some("maker/x:Q4_0"), None] {
            let asked = ask(vec![Occupant::Splash(holder.clone())]);
            let line = (texts.in_foreign_splash)(name, 8001);
            assert_eq!(asked, format!("{line} {one} {cancel} {and_start}"));
            holder.model = None;
        }
        let asked = ask(vec![Occupant::Unclear(Program::LmStudio)]);
        let unclear = (texts.maybe_loaded)("LM Studio");
        assert_eq!(asked, format!("{unclear} {anyway} {cancel} {yes}"));

        let html = app.change_server(|mut server| {
            let consent = Consent::Unload(instance(KEY, None));
            server.consent.set(Some(consent));
        });
        let asked = (texts.unload_foreign_question)(&format!("Gemma 4 26B ({size})"));
        let expected = format!("{asked} {cancel} {}", texts.unload);
        assert_eq!(question(&html).unwrap(), expected);
    }
}

/// The app with both runners
pub struct Both {
    pub app: TestApp,
    pub studio: FakeLmStudio,
    pub mac: FakeLaunchd,
    pub home: TestHome,
}

impl Both {
    pub fn new(language: Language) -> Self {
        Self::with_memory(language, Programs::default().memory)
    }

    pub fn with_memory(language: Language, memory: Memory) -> Self {
        let programs = Programs {
            memory,
            ..Programs::default()
        };
        Self::with_programs(language, programs)
    }

    /// Only the runners are replaced in `programs`.
    pub fn with_programs(language: Language, programs: Programs) -> Self {
        let home = home();
        let paths = &home.paths;
        let mac = FakeLaunchd::install(
            &paths.home,
            &paths.llama_serve(),
            &paths.launch_agents,
            &paths.selected_file(),
        );
        let alias = ("qwen3.5".to_owned(), "qwen3.5-9b".to_owned());
        mac.world().aliases = [alias].into();
        let model = |key: &str, publisher: &str, name: &str, format, size_bytes| FakeModel {
            key: key.to_owned(),
            publisher: publisher.to_owned(),
            name: name.to_owned(),
            format,
            size_bytes,
            is_embedding: false,
            path: String::new(),
            instances: Vec::new(),
        };
        let models = vec![
            model(KEY, "google", "Gemma 4 26B", "mlx", 6 * GB),
            model("qwen3.5-9b", "unsloth", "Qwen3.5 9B", "gguf", 6 * GB),
        ];
        let studio = FakeLmStudio::install(&paths.home, models);
        mac.world().journal = studio.world().journal.clone();
        let programs = Programs {
            launchctl: mac.launchctl.clone(),
            llama_port: mac.port,
            lms: studio.lms.clone(),
            lm_studio_port: studio.port,
            ollama_port: studio.ollama_port,
            ..programs
        };
        let interval = Duration::from_millis(20);
        let mut app = TestApp::with_programs(paths, language, programs, interval);
        app.settle();
        with_fixed_limit(&mut app);
        Self {
            app,
            studio,
            mac,
            home,
        }
    }

    pub fn wait_for_sidebar(&mut self, expected: &str) -> String {
        self.app
            .wait_for(|html| parts(html).sidebar.contains(expected))
    }

    fn wait_for_question(&mut self) -> String {
        let html = self.app.wait_for(|html| question(html).is_some());
        question(&html).unwrap()
    }

    /// Every start and stop of a model
    pub fn journal(&self) -> Vec<String> {
        self.studio.world().journal.lock().unwrap().clone()
    }

    fn saved_context(&self) -> Option<u64> {
        let registry = Registry::load(&self.home.paths).unwrap().unwrap();
        let mlx = |entry: &&Entry| matches!(entry.runner, Runner::LmStudio { .. });
        registry.entries.iter().find(mlx).map(|entry| entry.context)
    }
}

#[test]
fn start_switch_and_stop_an_mlx_model_with_clicks() {
    let mut both = Both::new(Language::German);
    let zsh_list = fs::read(both.home.paths.zsh_list()).unwrap();
    let models_before = fs::read_to_string(both.home.paths.models_file()).unwrap();
    // LM Studio is not open.
    both.studio.outside(|world| world.runs = false);
    both.wait_for_sidebar("Gestoppt");
    both.app.change_models(|models| models.select(MLX));
    let html = both.app.change_models(|models| {
        models.change_selection(|selection| selection.context = 131_072);
    });
    let expected = "Starten Startet mit 128K Kontext, wie unten gewählt.";
    assert_eq!(parts(&html).controls, expected);
    both.app.click(DE.start);
    let html = both.wait_for_sidebar("Läuft gemma-4-26b in LM Studio Stoppen");
    assert!(connection(&html).contains("Kontext 131.072"));
    assert_eq!(parts(&html).controls, "Läuft Stoppen");

    // The choice is in the list of the app, but not in the one of the terminal commands.
    assert_eq!(both.saved_context(), Some(131_072));
    let models_after = fs::read_to_string(both.home.paths.models_file()).unwrap();
    assert!(models_after.starts_with(&models_before));
    assert!(text_of(&html).contains("Alias llm-manager/gemma-4-26b"));
    assert_eq!(fs::read(both.home.paths.zsh_list()).unwrap(), zsh_list);

    // The next model replaces it without a question, although only one list has the MLX model.
    let entry = both.app.entry("qwen3.5");
    both.app.change_server(|server| server.start(entry));
    both.wait_for_sidebar("Läuft qwen3.5 Stoppen");

    // The details remember the context.
    both.app.change_models(|models| models.select(SMALL));
    let html = both.app.change_models(|models| models.select(MLX));
    let hint = (DE.starts_with_chosen)("128K");
    assert_eq!(parts(&html).controls, format!("{} {hint}", DE.switch));
    both.app.click(DE.switch);
    both.wait_for_sidebar("Läuft gemma-4-26b");
    // One start for each model, and no other calls
    assert_eq!(both.mac.world().calls, ["kickstart", "kill SIGTERM"]);
    let target = both.app.in_server(|server| {
        let views = server.views(&[]);
        views.main.end()
    });
    let Some(crate::server::End::Stop(target)) = target else {
        panic!("{target:?}");
    };
    both.app.change_server(|server| server.stop(target));
    both.wait_for_sidebar("Gestoppt");
    let expected = [
        "+ llm-manager/gemma-4-26b",
        "- llm-manager/gemma-4-26b",
        "+ qwen3.5",
        "- qwen3.5",
        "+ llm-manager/gemma-4-26b",
        "- llm-manager/gemma-4-26b",
    ];
    assert_eq!(both.journal(), expected);
}

#[test]
fn a_failed_load_explains_itself() {
    let mut both = Both::new(Language::English);
    both.wait_for_sidebar("Stopped");
    both.studio.world().load = Load::Fails("Error: something new\n");
    both.app.change_models(|models| models.select(MLX));
    both.app.click(EN.start);
    let html = both.wait_for_sidebar("Start failed gemma-4-26b");
    let text = text_of(&html);
    let expected = format!("gemma-4-26b was not started. {}", EN.why_lm_studio_failed);
    assert!(text.contains(&expected), "{text}");
    assert!(text.contains("Error: something new"));
    assert_eq!(both.saved_context(), None);
}

#[test]
fn a_model_that_a_program_has_loaded_needs_a_yes() {
    let mut both = Both::new(Language::English);
    both.studio.world().load(KEY, KEY, Some(8192));
    both.wait_for_sidebar("Running Gemma 4 26B in LM Studio Stop");

    let entry = both.app.entry("qwen3.5");
    both.app.change_server(|server| server.start(entry.clone()));
    let expected = "Gemma 4 26B (6.0 GB) is loaded in LM Studio. Unload it and start qwen3.5? \
                    Cancel Unload and start";
    assert_eq!(both.wait_for_question(), expected);
    // Nothing has happened, and "no" leaves it like that.
    let html = both.app.click(EN.cancel);
    assert_eq!(question(&html), None);
    assert_eq!(both.journal(), [format!("+ {KEY}")]);
    assert!(both.studio.world().calls.is_empty());

    both.app.change_server(|server| server.start(entry));
    both.wait_for_question();
    both.app.click(EN.unload_and_start);
    both.wait_for_sidebar("Running qwen3.5 Stop");
    let expected = [format!("+ {KEY}"), format!("- {KEY}"), "+ qwen3.5".into()];
    assert_eq!(both.journal(), expected);
}

/// A GGUF model that somebody uses in LM Studio, seen from another screen
#[test]
fn a_gguf_model_in_lm_studio_can_be_unloaded() {
    let mut both = Both::new(Language::English);
    both.wait_for_sidebar("Stopped");
    both.app.change_models(|models| models.select(SMALL));
    let load = |both: &Both| {
        let mut world = both.studio.world();
        world.load("qwen3.5-9b", "qwen3.5-9b", Some(4096));
    };
    load(&both);
    let html = both.wait_for_sidebar("Running Qwen3.5 9B in LM Studio Stop");
    let expected = format!("Running Stop {} Start with llama.cpp", EN.not_from_app);
    assert_eq!(parts(&html).controls, expected);
    assert!(parts(&html).list.contains("Qwen3.5-9B Running"));
    assert!(connection(&html).contains("Model name qwen3.5-9b Copy Context 4,096"));

    both.app
        .change(|mut state| state.screen.set(Screen::Settings));
    let end = both.app.in_server(|server| server.views(&[]).main.end());
    let Some(crate::server::End::Stop(target)) = end else {
        panic!("{end:?}");
    };
    let html = both.app.change_server(|server| server.stop(target));
    assert!(parts(&html).sidebar.ends_with("Stop Show"));
    let html = both
        .app
        .change(|mut state| state.screen.set(Screen::Models));
    let expected = "Qwen3.5 9B (6.0 GB) was not loaded by LlmManager. Unload it anyway? \
                    Cancel Unload";
    assert_eq!(question(&html).unwrap(), expected);
    assert!(both.studio.world().calls.is_empty());
    both.app.change_server(ServerState::agree);
    both.wait_for_sidebar("Stopped");
    assert_eq!(both.studio.world().calls, ["unload qwen3.5-9b"]);
}

#[test]
fn a_context_that_cannot_be_saved_does_not_stop_the_model() {
    let mut both = Both::new(Language::English);
    both.wait_for_sidebar("Stopped");
    both.app.change_models(|models| models.select(MLX));
    fs::write(both.home.paths.models_file(), "damaged").unwrap();
    both.app.click(EN.start);
    let html = both.wait_for_sidebar("in LM Studio Stop");
    let text = text_of(&html);
    assert!(text.contains(EN.not_remembered) && text.contains(EN.why_not_remembered));
    assert_eq!(both.studio.world().loaded(), ["llm-manager/gemma-4-26b"]);
    let list = fs::read_to_string(both.home.paths.models_file()).unwrap();
    assert_eq!(list, "damaged");
}

/// The guard in `actions.rs` also stops these buttons, so the clipboard stays as it is.
#[test]
fn copying_says_whether_it_has_worked() {
    let home = home();
    for label in [EN.copy_address, EN.copy_model_name] {
        let mut app = start(&home, Language::English);
        app.change_server(|mut server| {
            server.seen.set(seen(State::Stopped, ""));
            server.others.set(loaded(vec![own(65_536)]));
        });
        let html = app.change_models(|models| models.select(MLX));
        assert!(!html.contains(EN.text_not_copied));
        app.click(label);
        app.wait_for(|html| shows(html, EN.text_not_copied));
    }
}

/// Pages for people to look at, see the function with the same name for llama-server.
pub fn preview(language: Language, write: impl Fn(&str, &str)) {
    let home = home();
    let mut app = start(&home, language);
    let mut page = |name: &str, id: &str, others, action, problem, consent| {
        app.change_models(|models| models.select(id));
        let html = app.change_server(|mut server| {
            server.seen.set(seen(State::Stopped, "qwen3.5"));
            server.others.set(others);
            server.action.set(action);
            server.problem.set(problem);
            server.consent.set(consent);
        });
        // The real port. The tests must not use it.
        write(name, &html.replace("127.0.0.1:1/", "127.0.0.1:1234/"));
    };
    let nothing = || loaded(Vec::new());
    let foreign = || Instance {
        key: Some("qwen3.6-35b-a3b".to_owned()),
        display_name: Some("Qwen3.6 35B A3B".to_owned()),
        size_bytes: Some(22_100_000_000),
        ..instance("qwen3.6-35b-a3b", Some(8192))
    };
    let ask = |occupants| Some(Consent::Start(gemma(65_536).into(), occupants));
    let failed = |reason: Reason, log: &[&str]| {
        Some(Problem {
            task: Task::Start(Some("gemma-4-26b".to_owned())),
            failure: Failure {
                reason,
                log: log.iter().map(|&line| line.to_owned()).collect(),
            },
        })
    };

    page("40-mlx-stopped", MLX, nothing(), None, None, None);
    let action = starting_gemma(Phase::StartingLmStudio);
    page("41-mlx-opening-lm-studio", MLX, None, action, None, None);
    let action = starting_gemma(Phase::Loading);
    page("42-mlx-loading", MLX, nothing(), action, None, None);
    let ready = || loaded(vec![own(65_536)]);
    page("43-mlx-ready", MLX, ready(), None, None, None);
    let smaller = loaded(vec![own(32_768)]);
    page("44-mlx-other-context", MLX, smaller, None, None, None);
    let until = std::time::Instant::now() + Duration::from_secs(12);
    let action = starting_gemma(Phase::LateLoad { until });
    page("45-mlx-late-load", MLX, nothing(), action, None, None);
    let problem = failed(Reason::OutOfMemory, &["Error: not enough memory"]);
    page("46-mlx-failed", MLX, nothing(), None, problem, None);
    let problem = failed(Reason::LmStudioNotStarted, &[]);
    page("47-lm-studio-not-started", MLX, None, None, problem, None);

    let others = || loaded(vec![foreign()]);
    let consent = ask(vec![Occupant::LmStudio(foreign())]);
    page("48-question", MLX, others(), None, None, consent);
    let several = Some(Others {
        lm_studio: loaded(vec![foreign()]).unwrap().lm_studio,
        ollama: Some(vec![mistral()]),
    });
    let occupants = vec![Occupant::LmStudio(foreign()), Occupant::Ollama(mistral())];
    let consent = ask(occupants);
    page("49-question-several", MLX, several, None, None, consent);
    let consent = Some(Consent::Unload(foreign()));
    page("50-question-unload", MLX, others(), None, None, consent);

    let gguf = Instance {
        publisher: Some("unsloth".to_owned()),
        key: Some("qwen3.5-9b".to_owned()),
        display_name: Some("Qwen3.5 9B".to_owned()),
        size_bytes: Some(6 * GB),
        format: Some(Format::Gguf),
        ..instance("qwen3.5-9b", Some(4096))
    };
    let others = Some(Others {
        lm_studio: loaded(vec![gguf]).unwrap().lm_studio,
        ollama: Some(vec![mistral()]),
    });
    page("51-gguf-in-lm-studio", SMALL, others, None, None, None);
    let unclear = Some(Others {
        lm_studio: lm_studio::State::Unclear,
        ollama: Some(Vec::new()),
    });
    page("52-lm-studio-unclear", SMALL, unclear, None, None, None);
}
