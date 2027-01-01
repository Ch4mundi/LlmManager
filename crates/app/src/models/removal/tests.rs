//! Deleting in the window, without a window. Every folder is temporary, also the Trash.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use llm_core::i18n::{DE, EN, Language, Texts};
use llm_core::memory::MemoryLimit;
use llm_core::overview::Overview;
use llm_core::registry::Registry;
use llm_core::results::Results;
use llm_core::scan::scan;

use super::*;
use crate::menu::Action as Click;
use crate::server::tests::fake_ollama::{Delete as OnDelete, FakeOllama};
use crate::server::tests::{LANGUAGES, MLX, SMALL, TIGHT, ready, seen};
use crate::testing::{
    GB, Programs, TestApp, TestHome, header, home_with_entries, text_of, write_page,
};
use crate::tests::app_tests::result;
use crate::window::Order;

const LIBRARY: &str = ".ollama/models/manifests/registry.ollama.ai/library";
const OWN: &str = "ollama:registry.ollama.ai/library/own/x";
const UNREADABLE: &str = "lmstudio:a/Bad-GGUF/Bad-Q8_0.gguf";
const UNFINISHED: &str = "lmstudio:a/Loading-GGUF/Loading-Q8_0.gguf";

/// `own:x` and `other:x` share their weights, and `own:x` has a text of its own.
fn with_ollama(home: &TestHome) -> FakeOllama {
    let blob = |digit: &str, size: u64| {
        let digest = digit.repeat(64);
        let path = format!(".ollama/models/blobs/sha256-{digest}");
        home.write(&path, header(&[]), size);
        let kind = match digit {
            "c" => "config",
            "1" => "license",
            _ => "model",
        };
        let size = fs::metadata(home.path(&path)).unwrap().len();
        format!(
            r#"{{"mediaType": "application/vnd.ollama.image.{kind}",
                "digest": "sha256:{digest}", "size": {size}}}"#
        )
    };
    let config = blob("c", 0);
    home.write(
        &format!(".ollama/models/blobs/sha256-{}", "c".repeat(64)),
        r#"{"model_format": "gguf"}"#,
        0,
    );
    let config = config.replace(&format!("\"size\": {}", header(&[]).len()), "\"size\": 24");
    let (own, other) = (blob("a", 2 * GB), blob("b", GB));
    for (name, layers) in [("own", own), ("other", other)] {
        let manifest = format!(r#"{{"config": {config}, "layers": [{layers}]}}"#);
        home.write(&format!("{LIBRARY}/{name}/x"), manifest, 0);
    }
    FakeOllama::install(&home.paths.ollama)
}

/// The usual models, and everything else that can be deleted
fn full_home() -> TestHome {
    let home = home_with_entries();
    home.write(".lmstudio/models/a/Bad-GGUF/Bad-Q8_0.gguf", "no header", 0)
        .gguf(
            "a/Loading-GGUF/downloading_Loading-Q8_0.gguf.part",
            3 * GB,
            &[],
        )
        .write(".lmstudio/models/old/weights/pytorch-1.bin", "", 4 * GB)
        .write(".lmstudio/models/old/weights/pytorch-2.bin", "", 2 * GB)
        .write(".ollama/models/blobs/sha256-unused", "", GB);
    home
}

fn start(home: &TestHome, language: Language, programs: Programs) -> TestApp {
    let hour = Duration::from_secs(3600);
    let mut app = TestApp::with_programs(&home.paths, language, programs, hour);
    app.settle();
    // Does not depend on the Mac that runs the test.
    let overview = Overview {
        scan: scan(&app.paths),
        limit: Ok(MemoryLimit::new(20_480, 24 << 30)),
        free_bytes: Ok(312 * GB),
    };
    app.change_models(|mut models| models.overview.set(Some(overview)));
    app
}

fn open(home: &TestHome, language: Language) -> TestApp {
    start(home, language, Programs::default())
}

fn select(app: &mut TestApp, id: &str) -> String {
    let html = app.change_models(|models| models.select(id));
    assert_eq!(
        app.in_models(|models| models.selected_id()).as_deref(),
        Some(id)
    );
    html
}

/// Clicks "Delete …" and waits for the answer.
fn ask(app: &mut TestApp, name: &str) -> String {
    let label = (app.texts().delete_name)(name);
    app.click(&label);
    app.wait_until(|app| !matches!(stage(app), Some(Stage::Checking)))
}

fn stage(app: &TestApp) -> Option<Stage> {
    app.in_removal(|removal| removal.talk.peek().as_ref().map(|(_, stage)| stage.clone()))
}

fn note(app: &TestApp) -> Option<Note> {
    app.in_removal(|removal| removal.note.peek().clone())
}

fn yes(app: &mut TestApp) -> String {
    let label = app.texts().move_to_trash;
    app.click(label);
    wait_for_note(app)
}

fn wait_for_note(app: &mut TestApp) -> String {
    app.wait_until(|app| note(app).is_some() && !app.in_models(|models| *models.refreshing.peek()))
}

/// Shows an answer to the open question, whatever the real one was.
fn show(app: &mut TestApp, stage: Stage) -> String {
    app.change_removal(|mut removal| {
        let number = *removal.count.peek();
        removal.talk.set(Some((number, stage)));
    })
}

/// Everything in the home folder that matters to somebody
fn everything(home: &TestHome) -> BTreeMap<PathBuf, Option<u64>> {
    fn list(folder: &Path, found: &mut BTreeMap<PathBuf, Option<u64>>) {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let file = entry.metadata().unwrap();
            found.insert(entry.path(), file.is_file().then_some(file.len()));
            if file.is_dir() {
                list(&entry.path(), found);
            }
        }
    }
    let mut found = BTreeMap::new();
    list(&home.path(".lmstudio"), &mut found);
    found
}

fn lists(home: &TestHome) -> [Vec<u8>; 3] {
    let paths = &home.paths;
    let files = [paths.models_file(), paths.zsh_list(), paths.selected_file()];
    files.map(|file| fs::read(file).unwrap_or_default())
}

fn assert_shown(html: &str, texts: &[&str]) {
    let shown = text_of(html);
    for text in texts {
        assert!(shown.contains(text), "{text:?} is not in {shown}");
    }
}

#[test]
fn delete_with_two_entries_and_take_it_back() {
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        fs::create_dir_all(&home.paths.llm_serve).unwrap();
        fs::write(home.paths.selected_file(), "qwen3.8\n").unwrap();
        let before = (everything(&home), lists(&home));
        let mut app = open(&home, language);
        select(&mut app, TIGHT);
        let html = ask(&mut app, "Qwen3.8-27B Q4_K_XL");
        let size = language.size(17 * GB);
        let keys = ["qwen3.8", "qwen3.8-mtp"].map(str::to_owned);
        let commands = ["llm-start qwen3.8", "llm-start qwen3.8-mtp"].map(str::to_owned);
        assert_shown(
            &html,
            &[
                &(texts.delete_question)("Qwen3.8-27B Q4_K_XL", &size),
                &(texts.into_trash)(1),
                &(texts.entries_go)(&keys),
                &(texts.commands_stop)(&commands),
                "Qwen3.8-27B-Q4_K_XL.gguf",
            ],
        );
        // Without a result, nobody has to know that there could be one.
        assert!(!text_of(&html).contains((texts.was_tested)("").trim()));
        assert!(!html.contains(texts.gone_for_good));

        // The safe answer changes nothing, and neither does Escape.
        let html = app.click(texts.cancel);
        assert!(!html.contains("delete-question"));
        assert_eq!((everything(&home), lists(&home)), before);
        ask(&mut app, "Qwen3.8-27B Q4_K_XL");
        app.click(texts.move_to_trash);
        // In the middle of it, nothing else can be deleted.
        assert!(app.in_removal(|removal| removal.is_busy()) || note(&app).is_some());
        let html = wait_for_note(&mut app);
        assert_shown(
            &html,
            &[
                &(texts.deleted)("Qwen3.8-27B Q4_K_XL"),
                &(texts.in_trash)(&size),
            ],
        );
        assert!(
            !everything(&home)
                .keys()
                .any(|path| path.ends_with("Qwen3.8-27B-GGUF"))
        );
        assert!(home.path(".Trash/Qwen3.8-27B-GGUF").is_dir());
        let entries = Registry::load(&home.paths).unwrap().unwrap().entries;
        let keys: Vec<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
        assert_eq!(keys, ["qwen3.5", "qwen4"]);

        app.click(texts.take_back);
        app.wait_until(|app| matches!(note(app), Some(Note::CameBack { .. })));
        let html = app.settle();
        assert_shown(&html, &[&(texts.came_back)("Qwen3.8-27B Q4_K_XL")]);
        assert_eq!((everything(&home), lists(&home)), before);
        assert!(!text_of(&html).contains(&(texts.last_deleted)("Qwen3.8-27B Q4_K_XL")));
        app.click(texts.close);
        assert_eq!(note(&app), None);
    }
}

#[test]
fn the_next_model_in_the_list_opens() {
    let home = home_with_entries();
    let mut app = open(&home, Language::English);
    // By name: gemma, Mistral, Qwen3.5, Qwen3.8, Qwen4
    let selected = |app: &TestApp| app.in_models(|models| models.selected_id()).unwrap();
    select(&mut app, "lmstudio:a/Mistral-7B-GGUF/Mistral-7B-Q8_0.gguf");
    ask(&mut app, "Mistral-7B Q8_0");
    yes(&mut app);
    assert_eq!(selected(&app), SMALL);
    select(&mut app, MLX);
    ask(&mut app, "gemma-4-26B-A4B-it-QAT-MLX-4bit");
    yes(&mut app);
    assert_eq!(selected(&app), SMALL);

    // The last one: the one above it
    let last = "lmstudio:unsloth/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B-Q4_K_M.gguf";
    select(&mut app, last);
    ask(&mut app, "Qwen4-35B-A3B Q4_K_M");
    yes(&mut app);
    assert_eq!(selected(&app), TIGHT);

    // Whoever looks at another model by now goes on there.
    ask(&mut app, "Qwen3.8-27B Q4_K_XL");
    app.click(EN.move_to_trash);
    app.change_models(|models| models.select(SMALL));
    wait_for_note(&mut app);
    assert_eq!(selected(&app), SMALL);
    let names = scan(&home.paths).models.into_iter().map(|model| model.name);
    assert_eq!(names.collect::<Vec<_>>(), ["Qwen3.5-9B"]);
}

#[test]
fn every_reason_says_what_helps() {
    let file = PathBuf::from("/models/draft.gguf");
    let key = || "qwen3.8".to_owned();
    let holders = [
        Holder::LlamaServer,
        Holder::LmStudio,
        Holder::Ollama,
        Holder::Splash,
    ];
    let mut reasons = vec![
        Obstacle::Test,
        Obstacle::Download,
        Obstacle::StillLoading,
        Obstacle::Busy,
        Obstacle::LeftToOllama,
        Obstacle::NoOllama,
        Obstacle::UnknownToOllama,
        Obstacle::NoList("damaged".to_owned()),
        Obstacle::NamedBy { key: key(), file },
    ];
    reasons.extend([true, false].map(|is_only| Obstacle::Default {
        key: key(),
        is_only,
    }));
    reasons.extend(holders.map(Obstacle::Runs));
    reasons.extend(holders.map(Obstacle::Loads));
    reasons.extend(holders.map(Obstacle::Unclear));
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        let mut app = open(&home, language);
        select(&mut app, TIGHT);
        ask(&mut app, "Qwen3.8-27B Q4_K_XL");
        let Some(Stage::Asks { plan, .. }) = stage(&app) else {
            panic!("no question");
        };
        for reason in &reasons {
            let mut plan = plan.clone();
            plan.obstacles = vec![reason.clone()];
            let is_changed = false;
            let html = show(&mut app, Stage::Refused { plan, is_changed });
            let text = (texts.obstacle)(reason, "Qwen3.8-27B Q4_K_XL", "/models/draft.gguf");
            assert_shown(&html, &[texts.cannot_delete, &text]);
            // A sentence for the reason, and one for what to do
            assert!(
                text.matches(['.', ',']).count() >= 1 && text.ends_with('.'),
                "{text}"
            );
            assert!(!html.contains("delete-question"));
        }
    }
    let differ = |texts: &Texts| {
        let all = reasons
            .iter()
            .map(|reason| (texts.obstacle)(reason, "a", "b"));
        all.collect::<std::collections::BTreeSet<_>>().len()
    };
    // Loaded in Ollama, or about to be: that needs the same.
    assert_eq!(
        (differ(&DE), differ(&EN)),
        (reasons.len() - 1, reasons.len() - 1)
    );
}

#[test]
fn what_the_window_knows_is_said_without_a_click() {
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        let mut app = open(&home, language);
        let default = Obstacle::Default {
            key: "qwen3.5".to_owned(),
            is_only: false,
        };
        let html = select(&mut app, SMALL);
        assert_shown(&html, &[&(texts.obstacle)(&default, "", "")]);
        assert!(!html.contains(&(texts.delete_name)("Qwen3.5-9B Q4_K_M")));

        let html = select(&mut app, TIGHT);
        assert!(html.contains(&(texts.delete_name)("Qwen3.8-27B Q4_K_XL")));
        let html =
            app.change_server(|mut server| server.seen.set(seen(ready("qwen3.8-27b"), "qwen3.8")));
        let runs = Obstacle::Runs(Holder::LlamaServer);
        assert_shown(&html, &[&(texts.obstacle)(&runs, "", "")]);
        assert!(!html.contains(&(texts.delete_name)("Qwen3.8-27B Q4_K_XL")));
    }
}

/// The program runs, but its server does not, so the answer only comes after a click.
#[test]
fn what_only_a_look_finds_is_said_after_the_click() {
    let home = home_with_entries();
    let programs = Programs {
        running: Running::new(|| {
            vec!["/Applications/LM Studio.app/Contents/MacOS/LM Studio".into()]
        }),
        ..Programs::default()
    };
    let mut app = start(&home, Language::English, programs);
    select(&mut app, TIGHT);
    let html = ask(&mut app, "Qwen3.8-27B Q4_K_XL");
    let unclear = Obstacle::Unclear(Holder::LmStudio);
    assert_shown(&html, &[EN.cannot_delete, &(EN.obstacle)(&unclear, "", "")]);
    // It can be tried again, and the reason belongs to this model only.
    assert!(html.contains(&(EN.delete_name)("Qwen3.8-27B Q4_K_XL")));
    select(&mut app, MLX);
    let html = select(&mut app, TIGHT);
    assert!(!text_of(&html).contains(EN.cannot_delete));
}

#[test]
fn a_change_after_the_question_is_shown_first() {
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        let mut app = open(&home, language);
        select(&mut app, TIGHT);
        ask(&mut app, "Qwen3.8-27B Q4_K_XL");
        // Somebody has changed the list and put another file into the folder.
        home.gguf("unsloth/Qwen3.8-27B-GGUF/mmproj-F16.gguf", GB, &[]);
        let list = fs::read_to_string(home.paths.models_file()).unwrap();
        fs::write(home.paths.models_file(), format!("# mine\n{list}")).unwrap();
        let before = everything(&home);
        app.click(texts.move_to_trash);
        let html = app.wait_until(|app| matches!(stage(app), Some(Stage::Asks { .. })));
        let size = language.size(18 * GB);
        assert_shown(
            &html,
            &[
                texts.changed_since,
                &(texts.delete_question)("Qwen3.8-27B Q4_K_XL", &size),
                &(texts.into_trash)(2),
            ],
        );
        assert_eq!(everything(&home), before);

        // Then the default changes, and now it is not possible at all.
        fs::write(
            home.paths.models_file(),
            list.replace("default = \"qwen3.5\"", "default = \"qwen3.8\""),
        )
        .unwrap();
        app.click(texts.move_to_trash);
        let html = app.wait_until(|app| matches!(stage(app), Some(Stage::Refused { .. })));
        assert_shown(&html, &[texts.why_changed]);
        assert_eq!(everything(&home), before);

        // Nobody is there any more to see the new question.
        fs::write(home.paths.models_file(), &list).unwrap();
        app.settle();
        app.change_models(ModelsState::refresh);
        app.settle();
        ask(&mut app, "Qwen3.8-27B Q4_K_XL");
        fs::write(home.paths.models_file(), list.replace("65536", "4096")).unwrap();
        app.click(texts.move_to_trash);
        select(&mut app, SMALL);
        let html = wait_for_note(&mut app);
        assert_shown(
            &html,
            &[
                &(texts.not_deleted)("Qwen3.8-27B Q4_K_XL"),
                texts.why_changed,
            ],
        );
        assert_eq!(everything(&home), before);
    }
}

#[test]
fn a_model_that_is_already_gone() {
    let home = home_with_entries();
    let mut app = open(&home, Language::English);
    select(&mut app, MLX);
    let folder = ".lmstudio/models/community";
    fs::remove_dir_all(home.path(folder)).unwrap();
    app.click(&(EN.delete_name)("gemma-4-26B-A4B-it-QAT-MLX-4bit"));
    let html = wait_for_note(&mut app);
    let text = (EN.nothing_left)("gemma-4-26B-A4B-it-QAT-MLX-4bit");
    assert_shown(&html, &[&text]);
    assert_eq!(app.in_models(|models| models.selected_id()), None);
}

#[test]
fn a_failure_says_that_everything_is_as_before() {
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        let refuses = Trash::new(|_| Err(std::io::Error::other("no permission")));
        let programs = Programs {
            trash: Some(refuses),
            ..Programs::default()
        };
        let mut app = start(&home, language, programs);
        let before = everything(&home);
        select(&mut app, MLX);
        ask(&mut app, "gemma-4-26B-A4B-it-QAT-MLX-4bit");
        let html = yes(&mut app);
        assert_shown(
            &html,
            &[
                &(texts.not_deleted)("gemma-4-26B-A4B-it-QAT-MLX-4bit"),
                texts.why_no_trash,
                texts.nothing_changed,
                "no permission",
            ],
        );
        assert_eq!(everything(&home), before);
        assert_eq!(
            app.in_models(|models| models.selected_id()).as_deref(),
            Some(MLX)
        );

        // Files that could not come back are named, and then not everything is as before.
        let html = app.change_removal(|mut removal| {
            let failure = Failure {
                why: Why::List(SyncError::ChangedMeanwhile),
                stuck: vec![home.path(".Trash/a.gguf")],
            };
            let name = "a".to_owned();
            let failure = Some(failure);
            removal.note.set(Some(Note::NotDeleted { name, failure }));
        });
        assert_shown(&html, &[texts.stuck_in_trash, "~/.Trash/a.gguf"]);
        assert!(!text_of(&html).contains(texts.nothing_changed));
    }
}

#[test]
fn every_failure_has_a_text_in_both_languages() {
    let sync = SyncError::ChangedMeanwhile;
    let failures = [
        Why::Busy,
        Why::SymbolicLink("/models/a".into()),
        Why::Trash("no".to_owned()),
        Why::List(sync.clone()),
        Why::Ollama(llm_core::removal::OllamaProblem::NotStarted(
            "log".to_owned(),
        )),
        Why::Ollama(llm_core::removal::OllamaProblem::Refused("no".to_owned())),
        Why::Ollama(llm_core::removal::OllamaProblem::Silent),
        Why::Ollama(llm_core::removal::OllamaProblem::StillThere),
        Why::System("error".to_owned()),
    ];
    let undo = [
        UndoError::Busy,
        UndoError::Gone,
        UndoError::Taken("/models/a".into()),
        UndoError::KeyTaken("qwen".to_owned()),
        UndoError::List(sync),
        UndoError::Files {
            message: "error".to_owned(),
            stuck: vec!["/trash/a".into()],
        },
    ];
    let home = home_with_entries();
    let mut app = open(&home, Language::German);
    let mut shown = std::collections::BTreeSet::new();
    for (language, _) in LANGUAGES {
        app.change(|state| state.set_language(language));
        for why in &failures {
            let failure = Some(Failure::from(why.clone()));
            let name = "a".to_owned();
            let note = Note::NotDeleted { name, failure };
            let html = app.change_removal(|mut removal| removal.note.set(Some(note)));
            shown.insert(text_of(&html));
        }
        for error in &undo {
            let (name, error) = ("a".to_owned(), error.clone());
            let note = Note::NotBack { name, error };
            let html = app.change_removal(|mut removal| removal.note.set(Some(note)));
            shown.insert(text_of(&html));
        }
    }
    assert_eq!(shown.len(), 2 * (failures.len() + undo.len()));
}

#[test]
fn an_undo_that_is_not_possible() {
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        let mut app = open(&home, language);
        select(&mut app, TIGHT);
        ask(&mut app, "Qwen3.8-27B Q4_K_XL");
        yes(&mut app);
        // Something is at the old place. The way back stays open.
        let old = home.path(".lmstudio/models/unsloth/Qwen3.8-27B-GGUF");
        fs::create_dir_all(&old).unwrap();
        app.click(texts.take_back);
        let html = wait_for_note(&mut app);
        // The folder for temporary files is behind a link, so the path is another one here.
        let text = (texts.why_place_taken)("|");
        let text = text.split('|').next().unwrap().trim().to_owned();
        assert_shown(&html, &[&(texts.not_back)("Qwen3.8-27B Q4_K_XL"), &text]);
        fs::remove_dir(&old).unwrap();

        // Also after the message is closed
        let html = app.click(texts.close);
        assert_shown(&html, &[&(texts.last_deleted)("Qwen3.8-27B Q4_K_XL")]);
        // Somebody has emptied the Trash.
        fs::remove_dir_all(home.path(".Trash")).unwrap();
        let before = (everything(&home), lists(&home));
        app.click(texts.take_back);
        let html = wait_for_note(&mut app);
        assert_shown(&html, &[texts.why_not_in_trash]);
        assert!(!html.contains(&format!(">{}<", texts.take_back)));
        assert_eq!((everything(&home), lists(&home)), before);
        let html = app.click(texts.close);
        assert!(!text_of(&html).contains(&(texts.last_deleted)("Qwen3.8-27B Q4_K_XL")));
    }
}

#[test]
fn ollama_deletes_for_good() {
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        let ollama = with_ollama(&home);
        let mut app = open(&home, language);
        select(&mut app, OWN);
        let html = ask(&mut app, "own:x");
        assert_shown(&html, &[texts.gone_for_good, "ollama pull own:x"]);
        assert!(!html.contains(&format!(">{}<", texts.move_to_trash)));
        ollama.world().delete = OnDelete::Refuses("not today");
        app.click(texts.delete_for_good);
        let html = wait_for_note(&mut app);
        assert_shown(
            &html,
            &[
                &(texts.not_deleted)("own:x"),
                texts.why_ollama_refused,
                "not today",
            ],
        );
        ollama.world().delete = OnDelete::Works;
        ask(&mut app, "own:x");
        app.click(texts.delete_for_good);
        let html = wait_for_note(&mut app);
        let Some(Note::Deleted(removed)) = note(&app) else {
            panic!("{:?}", note(&app));
        };
        let llm_core::removal::Space::Freed(freed) = removed.space else {
            panic!("{removed:?}");
        };
        assert_shown(
            &html,
            &[
                &(texts.deleted)("own:x"),
                &(texts.freed)(&language.size(freed)),
            ],
        );
        assert!((2 * GB..2 * GB + 10_000).contains(&freed));
        // There is no way back, and nobody may believe that there is.
        assert!(!html.contains(&format!(">{}<", texts.take_back)));
        assert!(!text_of(&html).contains((texts.in_trash)("").trim()));
        assert!(!ollama.is_running());
        assert_eq!(ollama.world().ends, 2);
    }
}

#[test]
fn what_cannot_be_used_can_be_deleted() {
    let home = full_home();
    let long_ago = |path: &str| {
        let time = std::time::SystemTime::now() - Duration::from_secs(700);
        let file = fs::File::options()
            .write(true)
            .open(home.path(path))
            .unwrap();
        file.set_modified(time).unwrap();
    };
    long_ago(".lmstudio/models/a/Bad-GGUF/Bad-Q8_0.gguf");
    let mut app = open(&home, Language::English);
    select(&mut app, UNREADABLE);
    ask(&mut app, "Bad Q8_0");
    yes(&mut app);
    // Somebody may still be loading it.
    select(&mut app, UNFINISHED);
    let html = ask(&mut app, "Loading Q8_0");
    assert_shown(&html, &[&(EN.obstacle)(&Obstacle::StillLoading, "", "")]);
    let path = ".lmstudio/models/a/Loading-GGUF/downloading_Loading-Q8_0.gguf.part";
    long_ago(path);
    ask(&mut app, "Loading Q8_0");
    yes(&mut app);
    assert!(!home.path(path).exists());

    // Files without a model, one question for a folder. What belongs to Ollama has no button.
    let html = app.click(EN.close);
    assert_shown(&html, &[&(EN.obstacle)(&Obstacle::LeftToOllama, "", "")]);
    let html = ask(&mut app, "weights");
    assert_shown(
        &html,
        &[
            &(EN.delete_question)("weights", "6.0 GB"),
            &(EN.into_trash)(2),
        ],
    );
    let html = yes(&mut app);
    assert_shown(&html, &[&(EN.deleted)("weights")]);
    assert!(!home.path(".lmstudio/models/old").exists());
    assert!(home.path(".ollama/models/blobs/sha256-unused").exists());
    app.click(EN.take_back);
    app.wait_until(|app| matches!(note(app), Some(Note::CameBack { .. })));
    assert!(
        home.path(".lmstudio/models/old/weights/pytorch-2.bin")
            .exists()
    );
}

#[test]
fn entries_without_a_file() {
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        fs::remove_dir_all(home.path(".lmstudio/models/unsloth")).unwrap();
        let mut app = open(&home, language);
        let keys = "qwen3.5, qwen3.8, qwen3.8-mtp, qwen4";
        let html = app.html();
        assert_shown(
            &html,
            &[&(texts.entries_without_file)(keys), texts.why_default_stays],
        );
        assert!(!html.contains(&(texts.remove_key)("qwen3.5")));
        let html = app.click(&(texts.remove_key)("qwen4"));
        assert_shown(&html, &[&(texts.remove_without_file)("qwen4")]);
        app.click(texts.cancel);
        app.click(&(texts.remove_key)("qwen4"));
        app.click(texts.remove_yes);
        let html = wait_for_note(&mut app);
        let left = "qwen3.5, qwen3.8, qwen3.8-mtp";
        assert_shown(
            &html,
            &[
                &(texts.entry_removed)("qwen4"),
                &(texts.entries_without_file)(left),
            ],
        );
        for key in ["qwen3.8", "qwen3.8-mtp"] {
            app.click(&(texts.remove_key)(key));
            app.click(texts.remove_yes);
            wait_for_note(&mut app);
        }
        // Without any other entry, the default can go too.
        app.click(&(texts.remove_key)("qwen3.5"));
        app.click(texts.remove_yes);
        let html = wait_for_note(&mut app);
        assert!(!text_of(&html).contains((texts.entries_without_file)("").trim()));
        let list = Registry::load(&home.paths).unwrap().unwrap();
        assert!(list.entries.is_empty());
    }
}

#[test]
fn a_changed_entry_is_not_removed() {
    let home = home_with_entries();
    fs::remove_dir_all(home.path(".lmstudio/models/unsloth")).unwrap();
    let mut app = open(&home, Language::English);
    app.click(&(EN.remove_key)("qwen4"));
    let list = fs::read_to_string(home.paths.models_file()).unwrap();
    let changed = list.replace("qwen4-35b-a3b", "other");
    fs::write(home.paths.models_file(), &changed).unwrap();
    app.click(EN.remove_yes);
    let html = wait_for_note(&mut app);
    assert_shown(&html, &[&(EN.entry_stays)("qwen4"), EN.why_entry_changed]);
    let now = fs::read_to_string(home.paths.models_file()).unwrap();
    assert_eq!(now, changed);
}

#[test]
fn a_test_result_is_mentioned_and_stays() {
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        let mut app = open(&home, language);
        let reports = vec![
            result(&app, "qwen3.8", 0, 17.4),
            result(&app, "qwen3.5", 0, 45.2),
        ];
        let brief = crate::tests_state::brief(&reports[0], language);
        app.change_tests(|mut tests| {
            tests.results.set(Results {
                reports: reports.clone(),
                ..Results::default()
            });
        });
        // Everything is chosen on the Tests screen.
        app.change(|mut state| state.screen.set(Screen::Tests));
        app.click(texts.choose_all);
        let chosen = |app: &TestApp| app.in_tests(|tests| tests.chosen.peek().len());
        let before = chosen(&app);
        app.change(|mut state| state.screen.set(Screen::Models));

        select(&mut app, TIGHT);
        let html = ask(&mut app, "Qwen3.8-27B Q4_K_XL");
        assert_shown(&html, &[&(texts.was_tested)(&brief)]);
        yes(&mut app);
        // `qwen3.8` with its result, and `qwen3.8-mtp` without one
        assert_eq!(chosen(&app), before - 2);
        let html = app.change(|mut state| state.screen.set(Screen::Tests));
        assert_shown(&html, &[texts.not_on_this_mac]);
        assert_eq!(app.in_tests(|tests| tests.results.peek().reports.len()), 2);
    }
}

#[test]
fn quitting_waits_for_the_end() {
    let home = home_with_entries();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    let moved = Arc::new(AtomicUsize::new(0));
    let trash = {
        let moved = Arc::clone(&moved);
        let folder = home.path("own-trash");
        fs::create_dir_all(&folder).unwrap();
        Trash::new(move |path| {
            wait.lock().unwrap().recv().unwrap();
            let place = folder.join(path.file_name().unwrap());
            fs::rename(path, &place)?;
            moved.fetch_add(1, Ordering::Relaxed);
            Ok(place)
        })
    };
    let programs = Programs {
        trash: Some(trash),
        ..Programs::default()
    };
    let mut app = start(&home, Language::English, programs);
    select(&mut app, TIGHT);
    ask(&mut app, "Qwen3.8-27B Q4_K_XL");
    let html = app.click(EN.move_to_trash);
    assert_shown(&html, &[&(EN.deleting)("Qwen3.8-27B Q4_K_XL")]);
    app.choose(Click::Quit);
    app.pause(Duration::from_millis(100));
    assert_eq!(app.orders(), []);
    // The message about another model says that this one is not finished.
    let html = select(&mut app, MLX);
    assert_shown(&html, &[EN.delete_is_first]);
    go.send(()).unwrap();
    app.wait_until(|app| app.orders() == [Order::Quit]);
    assert_eq!(moved.load(Ordering::Relaxed), 1);
    let entries = Registry::load(&home.paths).unwrap().unwrap().entries;
    assert_eq!(entries.len(), 2);

    // macOS does not ask. Whatever has begun is finished before the app ends.
    ask(&mut app, "gemma-4-26B-A4B-it-QAT-MLX-4bit");
    app.click(EN.move_to_trash);
    go.send(()).unwrap();
    app.in_removal(RemovalState::end);
    let is_whole = |folder: &str| home.path(folder).join("config.json").exists();
    let there = is_whole(".lmstudio/models/community/gemma-4-26B-A4B-it-QAT-MLX-4bit");
    assert_ne!(there, is_whole("own-trash/gemma-4-26B-A4B-it-QAT-MLX-4bit"));
}

#[test]
fn a_download_of_the_app_is_cancelled_where_it_is_shown() {
    let home = full_home();
    let list = format!(
        "version = 1\n[[downloads]]\nid = 1\nrepo = \"a/Loading-GGUF\"\nsha = \"{}\"\n\
         format = \"gguf\"\nname = \"Loading\"\nstage = \"begun\"\nblock_bytes = 1000\n\
         folders = [\"a/Loading-GGUF\"]\n[[downloads.files]]\npath = \"Loading-Q8_0.gguf\"\n\
         size = 5000\nsha256 = \"{}\"\n",
        "a".repeat(40),
        "b".repeat(64),
    );
    fs::write(home.paths.downloads_file(), list).unwrap();
    let mut app = open(&home, Language::English);
    let html = select(&mut app, UNFINISHED);
    let of_app = app.in_downloads(|downloads| downloads.of_model(UNFINISHED).is_some());
    assert!(of_app, "{}", text_of(&html));
    assert_shown(&html, &[&(EN.obstacle)(&Obstacle::Download, "", "")]);
    assert!(!html.contains(&(EN.delete_name)("Loading Q8_0")));
    app.click_on("cancel-own-download");
    let screen = app.in_models(|_| *use_context_screen().peek());
    assert_eq!(screen, Screen::Find);
}

fn use_context_screen() -> Signal<Screen> {
    consume_context::<AppState>().screen
}

/// `LLM_MANAGER_PREVIEW=<folder> cargo test -p llm-manager pages_of_deleting -- --ignored`
#[test]
#[ignore = "writes files for people to look at"]
fn pages_of_deleting() {
    let folder = PathBuf::from(std::env::var_os("LLM_MANAGER_PREVIEW").unwrap());
    fs::create_dir_all(&folder).unwrap();
    for (language, _) in LANGUAGES {
        pages(language, |name, html| {
            // The window scrolls to what gets the keyboard focus. A page has to do it by itself.
            let html = format!(
                "{html}<script>for (const part of document.querySelectorAll(\"summary\"))
                 if (part.closest(\".leftovers\")) part.parentElement.open = true;
                 (document.querySelector(\".details .deletion\")
                 ?? document.querySelector(\".leftovers\"))?.scrollIntoView({{ block: \"end\" }});
                 document.querySelector(\".question\")
                 ?.scrollIntoView({{ block: \"start\" }});</script>"
            );
            write_page(&folder, name, language, &html);
        });
    }
}

const LONG: &str = "DeepSeek-R1-0528-Qwen3-8B-Heretic-Uncensored-Thinking-Abliterated-i1-Instruct";

fn pages(language: Language, write: impl Fn(&str, &str)) {
    let home = full_home();
    let ollama = with_ollama(&home);
    home.gguf(
        &format!("somebody/{LONG}-GGUF/{LONG}-Q4_K_M.gguf"),
        5 * GB,
        &[],
    )
    .gguf(
        &format!("somebody/{LONG}-GGUF/{LONG}-Q8_0.gguf"),
        9 * GB,
        &[],
    )
    .gguf(
        &format!("somebody/{LONG}-GGUF/mmproj-{LONG}-f16.gguf"),
        GB,
        &[],
    );
    let time = std::time::SystemTime::now() - Duration::from_secs(700);
    let bad = home.path(".lmstudio/models/a/Bad-GGUF/Bad-Q8_0.gguf");
    let bad = fs::File::options().write(true).open(bad).unwrap();
    bad.set_modified(time).unwrap();

    let mut app = open(&home, language);
    crate::server::tests::show_stopped(&mut app);
    let texts = app.texts();
    let report = result(&app, "qwen3.8", 0, 17.4);
    write("01-details-with-delete", &select(&mut app, TIGHT));
    let html = ask(&mut app, "Qwen3.8-27B Q4_K_XL");
    write("20-question-two-entries", &html);
    app.click(texts.cancel);
    app.change_tests(|mut tests| tests.results.write().reports.push(report));
    let html = ask(&mut app, "Qwen3.8-27B Q4_K_XL");
    write("21-question-with-a-test", &html);

    let Some(Stage::Asks { plan, .. }) = stage(&app) else {
        panic!("no question");
    };
    let is_changed = true;
    let html = show(
        &mut app,
        Stage::Asks {
            plan: plan.clone(),
            is_changed,
        },
    );
    write("30-changed-plan", &html);
    let file = home.path(".lmstudio/models/unsloth/Qwen3.8-27B-GGUF/mtp-Qwen3.8-27B.gguf");
    let key = || "qwen3.8".to_owned();
    for (name, reason) in [
        ("runs", Obstacle::Runs(Holder::LlamaServer)),
        ("runs-in-lm-studio", Obstacle::Runs(Holder::LmStudio)),
        ("runs-in-ollama", Obstacle::Runs(Holder::Ollama)),
        ("loads", Obstacle::Loads(Holder::LlamaServer)),
        ("loads-in-lm-studio", Obstacle::Loads(Holder::LmStudio)),
        (
            "llama-server-says-nothing",
            Obstacle::Unclear(Holder::LlamaServer),
        ),
        (
            "lm-studio-says-nothing",
            Obstacle::Unclear(Holder::LmStudio),
        ),
        ("ollama-says-nothing", Obstacle::Unclear(Holder::Ollama)),
        ("test", Obstacle::Test),
        ("download", Obstacle::Download),
        ("still-loading", Obstacle::StillLoading),
        (
            "default",
            Obstacle::Default {
                key: key(),
                is_only: false,
            },
        ),
        (
            "only-default",
            Obstacle::Default {
                key: key(),
                is_only: true,
            },
        ),
        (
            "named-by-another",
            Obstacle::NamedBy {
                key: "qwen4".to_owned(),
                file,
            },
        ),
        ("no-list", Obstacle::NoList(String::new())),
        ("busy", Obstacle::Busy),
        ("no-ollama", Obstacle::NoOllama),
        ("unknown-to-ollama", Obstacle::UnknownToOllama),
    ] {
        let mut plan = plan.clone();
        plan.obstacles = vec![reason];
        let html = show(
            &mut app,
            Stage::Refused {
                plan,
                is_changed: false,
            },
        );
        write(&format!("10-not-possible-{name}"), &html);
    }
    write("11-default-model", &select(&mut app, SMALL));

    let ask_for = |app: &mut TestApp, id: &str, name: &str, page: &str| {
        select(app, id);
        write(page, &ask(app, name));
    };
    ask_for(
        &mut app,
        MLX,
        "gemma-4-26B-A4B-it-QAT-MLX-4bit",
        "22-question-mlx-folder",
    );
    ask_for(&mut app, OWN, "own:x", "23-question-ollama");
    app.click(texts.delete_for_good);
    write("44-deleted-in-ollama", &wait_for_note(&mut app));
    drop(ollama);
    app.click(texts.close);
    ask_for(&mut app, UNREADABLE, "Bad Q8_0", "24-question-damaged");
    let unfinished = ".lmstudio/models/a/Loading-GGUF/downloading_Loading-Q8_0.gguf.part";
    let unfinished = fs::File::options()
        .write(true)
        .open(home.path(unfinished))
        .unwrap();
    unfinished.set_modified(time).unwrap();
    ask_for(
        &mut app,
        UNFINISHED,
        "Loading Q8_0",
        "25-question-unfinished",
    );

    let long = format!("lmstudio:somebody/{LONG}-GGUF/{LONG}-Q4_K_M.gguf");
    write("26-long-name", &select(&mut app, &long));
    write(
        "27-question-long-name-and-shared-file",
        &ask(&mut app, &format!("{LONG} Q4_K_M")),
    );
    write("45-deleted-long-name", &yes(&mut app));

    app.click(texts.close);
    app.change_models(|models| models.close_details());
    write("28-files-without-a-model", &app.html());
    write(
        "29-question-files-without-a-model",
        &ask(&mut app, "weights"),
    );
    app.click(texts.cancel);

    select(&mut app, TIGHT);
    ask(&mut app, "Qwen3.8-27B Q4_K_XL");
    app.click(texts.move_to_trash);
    write("40-deleting", &app.html());
    write("41-deleted-with-undo", &wait_for_note(&mut app));
    app.click(texts.close);
    app.change_models(|models| models.close_details());
    write("42-way-back-after-closing-the-message", &app.html());
    app.click(texts.take_back);
    app.wait_until(|app| matches!(note(app), Some(Note::CameBack { .. })));
    write("43-undone", &app.settle());
    let of = |error: UndoError| Note::NotBack {
        name: "Qwen3.8-27B Q4_K_XL".to_owned(),
        error,
    };
    select(&mut app, TIGHT);
    ask(&mut app, "Qwen3.8-27B Q4_K_XL");
    yes(&mut app);
    let taken = home.path(".lmstudio/models/unsloth/Qwen3.8-27B-GGUF");
    for (name, error) in [
        (
            "50-undo-not-possible-old-place-taken",
            UndoError::Taken(taken),
        ),
        (
            "52-undo-only-files",
            UndoError::List(SyncError::ChangedMeanwhile),
        ),
    ] {
        let html = app.change_removal(|mut removal| removal.note.set(Some(of(error))));
        write(name, &html);
    }
    fs::remove_dir_all(home.path(".Trash")).unwrap();
    app.click(texts.take_back);
    write(
        "51-undo-not-possible-trash-emptied",
        &wait_for_note(&mut app),
    );
    let failure = Some(Failure {
        why: Why::Trash("You do not have permission.".to_owned()),
        stuck: Vec::new(),
    });
    let name = "Qwen3.8-27B Q4_K_XL".to_owned();
    let failed = Note::NotDeleted { name, failure };
    let html = app.change_removal(|mut removal| removal.note.set(Some(failed)));
    write("53-not-deleted", &html);

    let home = home_with_entries();
    fs::remove_dir_all(home.path(".lmstudio/models/unsloth")).unwrap();
    let mut app = open(&home, language);
    crate::server::tests::show_stopped(&mut app);
    write("60-entries-without-a-file", &app.html());
    write(
        "61-question-entry-without-a-file",
        &app.click(&(texts.remove_key)("qwen4")),
    );
    app.click(texts.remove_yes);
    write("62-entry-removed", &wait_for_note(&mut app));
}
