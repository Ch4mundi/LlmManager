//! What follows a finished download: the entry in the model list, and the start.

use std::fs;

use llm_core::download::Downloads;
use llm_core::draft::Input;
use llm_core::hugging_face::{HuggingFace, Timing};
use llm_core::registry::{Edit, Registry, Runner};
use llm_core::zsh_sync;

use super::hub::{MLX, PARTS};
use super::*;
use crate::models::ModelsState;
use crate::server::tests::fake_launchd::Run;
use crate::server::tests::fake_lm_studio::FakeModel;
use crate::server::tests::lm_studio::{Both, question};
use crate::server::tests::{Mac, ask_something};

fn list(home: &TestHome) -> Registry {
    Registry::load(&home.paths).unwrap().unwrap()
}

fn keys(home: &TestHome) -> Vec<String> {
    let entries = list(home).entries.into_iter();
    entries.map(|entry| entry.key).collect()
}

const BEFORE: [&str; 4] = ["qwen3.5", "qwen3.8", "qwen3.8-mtp", "qwen4"];

fn with(new: &[&str]) -> Vec<String> {
    let all = BEFORE.iter().chain(new);
    all.map(|&key| key.to_owned()).collect()
}

#[test]
fn one_file_and_several_parts() {
    for (language, texts) in BOTH {
        let mut desk = Desk::new(language);
        desk.load(TINY, Q8);
        desk.load(PARTS, "Parts-Q8_0");
        desk.wait_for(&[Kind::Done, Kind::Done]);
        let html = desk.wait_for_end();
        // At the end, and the default stays.
        assert_eq!(keys(&desk.home), with(&["tiny", "parts"]));
        let registry = list(&desk.home);
        assert_eq!(registry.default_key.as_deref(), Some("qwen3.5"));
        let entry = registry.get("tiny").unwrap();
        assert_eq!((entry.alias.as_str(), entry.context), ("tiny", 65_536));
        assert!(
            entry.description.starts_with("Q8_0, 64K "),
            "{}",
            entry.description
        );
        assert_eq!(entry.notes, "");
        let Runner::LlamaCpp { file } = &registry.get("parts").unwrap().runner else {
            panic!("another runner");
        };
        assert!(file.ends_with("Parts-Q8_0-00001-of-00002.gguf"), "{file:?}");
        assert!(file.exists());

        // Everything else has them too: the terminal commands and the menu bar.
        let zsh = fs::read_to_string(desk.home.paths.zsh_list()).unwrap();
        assert!(zsh.contains("tiny") && zsh.contains("parts"), "{zsh}");
        let look = zsh_sync::look(&desk.home.paths).unwrap();
        assert_eq!(look.state, zsh_sync::State::Same);
        let menu = desk.app.menu_bar();
        let starts = |key: &str| {
            let action = Action::Start(key.to_owned());
            let mut rows = menu.rows.iter();
            rows.any(|row| matches!(row, Row::Item(item) if item.action == action))
        };
        assert!(starts("tiny") && starts("parts"));
        assert!(cards(&html)[1].contains(&(texts.is_in_list)("parts")));
    }
}

#[test]
fn two_versions_of_the_same_model_and_a_name_that_exists() {
    let mut desk = Desk::new(Language::English);
    desk.load(TINY, Q8);
    desk.load(TINY, Q4);
    desk.wait_for(&[Kind::Done, Kind::Done]);
    let html = desk.wait_for_end();
    assert_eq!(keys(&desk.home), with(&["tiny", "tiny-2"]));
    let cards = cards(&html);
    assert!(cards[0].contains(&(EN.is_in_list)("tiny")), "{cards:?}");
    assert!(cards[1].contains(&(EN.is_in_list)("tiny-2")), "{cards:?}");
}

/// Exactly once, however often the app starts. If the user removes the entry, it stays away.
#[test]
fn an_entry_that_was_removed_does_not_come_back() {
    let mut desk = Desk::new(Language::English);
    desk.load(TINY, Q8);
    desk.wait_for(&[Kind::Done]);
    desk.wait_for_end();
    let mut desk = desk.restart();
    desk.wait_for_end();
    assert_eq!(keys(&desk.home), with(&["tiny"]));

    let entry = list(&desk.home).get("tiny").unwrap().clone();
    let control = desk.app.in_server(|server| server.control());
    control.edit(&Edit::Remove(entry)).unwrap();
    let mut desk = desk.restart();
    let html = desk.wait_for_end();
    desk.app.pause(Duration::from_millis(200));
    assert_eq!(keys(&desk.home), BEFORE);
    assert!(cards(&html)[0].contains(EN.has_no_entry));

    // Only the user can bring it back.
    desk.app.click(&(EN.add_now_version)(Q8));
    desk.app
        .wait_for(|html| cards(html)[0].contains(&(EN.is_in_list)("tiny")));
    assert_eq!(keys(&desk.home), with(&["tiny"]));
}

/// The app has ended between the last file and the entry.
#[test]
fn an_entry_that_is_missing_comes_with_the_next_start() {
    let (home, hub) = (home_with_entries(), Hub::start());
    let hugging_face = HuggingFace::new(&hub.address(), Timing::default());
    let engine = Downloads::open(&home.paths, hugging_face, at_once().options).unwrap();
    engine.add(hub.order(TINY, Q8)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while engine.watch().borrow().downloads[0].phase != Phase::Done {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(engine);
    assert_eq!(keys(&home), BEFORE);

    let app = start(&home, Language::English, &hub, at_once());
    let mut desk = Desk { app, hub, home };
    desk.wait_for_end();
    assert_eq!(keys(&desk.home), with(&["tiny"]));
    let mut desk = desk.restart();
    desk.wait_for_end();
    assert_eq!(keys(&desk.home), with(&["tiny"]));
}

/// Somebody has changed the list of the terminal commands by hand. Nothing overwrites that.
#[test]
fn a_conflict_with_the_terminal_commands() {
    for (language, texts) in BOTH {
        let mut desk = Desk::new(language);
        let zsh = desk.home.paths.zsh_list();
        let own = fs::read_to_string(&zsh).unwrap().replace("65536", "32768");
        fs::write(&zsh, &own).unwrap();
        desk.load(TINY, Q8);
        desk.wait_for(&[Kind::Done]);
        let html = desk.wait_for_end();
        assert_eq!(fs::read_to_string(&zsh).unwrap(), own);
        assert_eq!(keys(&desk.home), with(&["tiny"]));
        let card = cards(&html).remove(0);
        assert!(card.contains(&(texts.is_in_app_list)("tiny")), "{card}");
        // The message that it speaks of is there.
        let html = desk
            .app
            .change(|mut state| state.screen.set(Screen::Models));
        assert!(html.contains("class=\"notice"), "{}", text_of(&html));
    }
}

/// The list of the app itself is not readable.
#[test]
fn a_damaged_model_list() {
    for (language, texts) in BOTH {
        let mut desk = Desk::new(language);
        desk.hub.world().pace = SLOW;
        desk.load(TINY, Q8);
        let good = fs::read_to_string(desk.home.paths.models_file()).unwrap();
        fs::write(desk.home.paths.models_file(), "damaged").unwrap();
        desk.hub.world().pace = None;
        desk.wait_for(&[Kind::Done]);
        let html = desk.wait_for_end();
        let card = cards(&html).remove(0);
        assert!(card.contains(texts.not_added), "{card}");
        let file = fs::read_to_string(desk.home.paths.models_file()).unwrap();
        assert_eq!(file, "damaged");

        // Later, with a click
        fs::write(desk.home.paths.models_file(), good).unwrap();
        desk.app.change_models(|models| models.refresh());
        desk.app.settle();
        desk.app.click(&(texts.add_now_version)(Q8));
        desk.app
            .wait_for(|html| cards(html)[0].contains(&(texts.is_in_list)("tiny")));
        assert_eq!(keys(&desk.home), with(&["tiny"]));
    }
}

/// Somebody is editing another entry.
#[test]
fn an_open_form_keeps_its_changes() {
    const SMALL: &str = "lmstudio:unsloth/Qwen3.5-9B-GGUF/Qwen3.5-9B-Q4_K_M.gguf";
    let mut desk = Desk::new(Language::English);
    desk.app
        .change(|mut state| state.screen.set(Screen::Models));
    desk.app
        .change_models(|models| models.edit(SMALL, Some("qwen3.5"), Input::Key));
    desk.app.type_into("edit-notes", "new");
    desk.load(TINY, Q8);
    desk.wait_for(&[Kind::Done]);
    let html = desk.wait_for_end();
    assert!(html.contains("<form class=\"edit\""));
    assert_eq!(keys(&desk.home), with(&["tiny"]));
    desk.app.click(EN.save);
    desk.app
        .wait_until(|app| app.in_models(|models| models.editing.form.peek().is_none()));
    assert_eq!(keys(&desk.home), with(&["tiny"]));
    assert_eq!(list(&desk.home).get("qwen3.5").unwrap().notes, "new");
}

/// A model that is loading belongs to the one who started it. The entry waits.
#[test]
fn a_download_that_ends_while_a_model_loads() {
    let hub = Hub::start();
    let mut mac = Mac::with_hugging_face(Language::English, hub.address());
    mac.wait_for_sidebar("Stopped");
    mac.fake.world().run = Run::Never;
    mac.start("qwen3.5");
    mac.app.wait_for(|_| mac.fake.world().pid.is_some());
    mac.app.change(|mut state| state.screen.set(Screen::Find));
    let order = hub.order(TINY, Q8);
    mac.app.change_downloads(|state| state.start(order));
    let html = mac.app.wait_for(|html| {
        cards(html)
            .iter()
            .any(|card| card.contains(EN.is_added_later))
    });
    // Hiding it now would lose the entry.
    assert!(!html.contains(&(EN.clear_download)(Q8)));
    assert_eq!(keys(&mac.home), BEFORE);
    mac.fake.world().run = Run::Loads(0);
    mac.app
        .wait_for(|html| cards(html)[0].contains(&(EN.is_in_list)("tiny")));
    assert_eq!(keys(&mac.home), with(&["tiny"]));
    mac.wait_for_sidebar("qwen3.5");
}

/// The same way as everywhere else, down to the running model
#[test]
fn start_the_downloaded_model() {
    let hub = Hub::start();
    let mut mac = Mac::with_hugging_face(Language::English, hub.address());
    mac.wait_for_sidebar("Stopped");
    mac.app.change(|mut state| state.screen.set(Screen::Find));
    let order = hub.order(TINY, Q8);
    mac.app.change_downloads(|state| state.start(order));
    mac.app
        .wait_for(|html| html.contains(&format!("aria-label=\"{}\"", (EN.start_version)(Q8))));
    let Runner::LlamaCpp { file } = mac.app.entry("tiny").runner else {
        panic!("another runner");
    };
    {
        let mut world = mac.fake.world();
        world.aliases.insert("tiny".into(), "tiny".into());
        world.files.insert("tiny".into(), file);
    }
    mac.app.click(&(EN.start_version)(Q8));
    let html = mac.wait_for_sidebar("tiny Stop");
    // It leads to the model.
    assert!(html.contains("class=\"details\""));
    mac.app
        .wait_for(|html| text_of(html).contains(&format!("{} tiny", EN.server_running)));
    mac.app.change(|mut state| state.screen.set(Screen::Find));
    // It runs already.
    let label = format!("aria-label=\"{}\"", (EN.start_version)(Q8));
    assert!(!mac.app.html().contains(&label));
}

fn mlx(language: Language, hub: &Hub) -> Both {
    let programs = Programs {
        hugging_face: hub.address(),
        ..Programs::default()
    };
    let mut both = Both::with_programs(language, programs);
    both.app.change(|mut state| state.screen.set(Screen::Find));
    both
}

/// The name comes from LM Studio, and it must not be opened for that.
#[test]
fn an_mlx_model_gets_its_name_as_soon_as_lm_studio_runs() {
    let hub = Hub::start();
    let mut both = mlx(Language::English, &hub);
    both.studio.outside(|world| world.runs = false);
    both.wait_for_sidebar("Stopped");
    let before = keys(&both.home);
    let order = hub.order(MLX, "Tiny-MLX-4bit");
    both.app.change_downloads(|state| state.start(order));
    let html = both.app.wait_for(|html| {
        cards(html)
            .iter()
            .any(|card| card.contains(EN.name_comes_later))
    });
    let start = (EN.start_version)("Tiny-MLX-4bit");
    assert!(!html.contains(&format!("aria-label=\"{start}\"")));
    assert_eq!(both.studio.world().calls, Vec::<String>::new());

    both.studio.outside(|world| {
        world.runs = true;
        world.models.push(FakeModel::new("tiny-mlx", "mlx", MLX));
    });
    let html = both
        .app
        .wait_for(|html| html.contains(&format!("aria-label=\"{start}\"")));
    assert!(cards(&html)[0].contains(EN.ready_in_lm_studio));
    // The entry comes with the first start, like for every other MLX model.
    assert_eq!(keys(&both.home), before);
    both.app.click(&start);
    both.wait_for_sidebar("tiny-mlx");
    both.app
        .wait_until(|_| keys(&both.home).len() == before.len() + 1);
}

#[test]
fn two_mlx_models_with_the_same_name() {
    let hub = Hub::start();
    let mut both = mlx(Language::English, &hub);
    both.studio.outside(|world| {
        let model = |path| FakeModel::new("tiny-mlx", "mlx", path);
        world.models.push(model(MLX));
        world.models.push(model("other/Tiny-MLX-4bit"));
    });
    both.home.mlx("other/Tiny-MLX-4bit", 5 * GB);
    let order = hub.order(MLX, "Tiny-MLX-4bit");
    both.app.change_downloads(|state| state.start(order));
    let html = both.app.wait_for(|html| {
        cards(html)
            .iter()
            .any(|card| card.contains(EN.mlx_without_key))
    });
    let start = (EN.start_version)("Tiny-MLX-4bit");
    assert!(!html.contains(&format!("aria-label=\"{start}\"")));
}

/// Nobody has to answer first.
#[test]
fn a_download_that_ends_while_a_question_is_open() {
    let mut desk = Desk::new(Language::English);
    desk.app.change_server(ask_something);
    desk.load(TINY, Q8);
    desk.wait_for(&[Kind::Done]);
    desk.wait_for_end();
    assert_eq!(keys(&desk.home), with(&["tiny"]));
    let html = desk
        .app
        .change(|mut state| state.screen.set(Screen::Models));
    assert!(question(&html).is_some());
}

#[test]
fn files_that_disappear() {
    let mut desk = Desk::new(Language::English);
    desk.load(TINY, Q8);
    desk.wait_for(&[Kind::Done]);
    desk.wait_for_end();
    fs::remove_dir_all(desk.home.path(".lmstudio/models/maker")).unwrap();
    desk.app.change_models(ModelsState::refresh);
    desk.app.settle();
    let html = desk.app.html();
    assert!(cards(&html)[0].contains(EN.files_are_gone));
    desk.app.click(&(EN.clear_download)(Q8));
    desk.wait_for(&[]);
}
