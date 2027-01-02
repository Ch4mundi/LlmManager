use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use llm_core::i18n::{DE, EN, Language, Texts};
use llm_core::open_programs::{OpenApp, Process, Request, Snapshot, Timing};
use llm_core::settings::Settings;

use super::*;
use crate::server::{Consent, Wish};
use crate::state::Screen;
use crate::testing::{
    GB, Programs, TestApp, TestHome, home_with_entries, shows, text_of, write_page,
};

const LANGUAGES: [(Language, &Texts); 2] = [(Language::German, &DE), (Language::English, &EN)];

/// A Mac with an editor and a terminal in the Dock, and an agent in the background. The editor does
/// not want to end if it is `stubborn`.
#[derive(Clone)]
pub struct Mac {
    snapshot: Arc<Mutex<Snapshot>>,
    asked: Arc<Mutex<Vec<Request>>>,
    stubborn: bool,
}

impl Mac {
    fn new() -> Self {
        let mut snapshot = Snapshot {
            own: 10,
            ..Snapshot::default()
        };
        for (pid, path, footprint) in [
            (20, "/Applications/Editor.app/Contents/MacOS/editor", 4 * GB),
            (
                21,
                "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
                GB,
            ),
            (22, "/opt/tools/agent", GB / 2),
        ] {
            snapshot.parents.insert(pid, 1);
            snapshot.processes.push(Process {
                pid,
                started: 1,
                responsible: None,
                path: path.into(),
                footprint,
            });
        }
        let app = |pid, id: &str, name: &str, bundle: &str| OpenApp {
            pid,
            bundle: Some(Path::new(bundle).to_owned()),
            id: Some(id.to_owned()),
            name: Some(name.to_owned()),
            is_in_dock: true,
        };
        let terminal = "/System/Applications/Utilities/Terminal.app";
        snapshot.apps = vec![
            app(20, "test.editor", "Editor", "/Applications/Editor.app"),
            app(21, "com.apple.Terminal", "Terminal", terminal),
        ];
        Self {
            snapshot: Arc::new(Mutex::new(snapshot)),
            asked: Arc::default(),
            stubborn: false,
        }
    }

    fn programs(&self) -> Programs {
        let (looked, asked) = (self.clone(), self.clone());
        let ask = move |request| {
            asked.asked.lock().unwrap().push(request);
            let (Request::Quit(pid) | Request::Terminate(pid)) = request;
            if !(asked.stubborn && pid == 20) {
                let mut snapshot = asked.snapshot.lock().unwrap();
                snapshot.processes.retain(|process| process.pid != pid);
            }
            true
        };
        Programs {
            open: OpenPrograms::new(
                move || looked.snapshot.lock().unwrap().clone(),
                ask,
                Timing {
                    poll: Duration::from_millis(5),
                    patience: Duration::from_millis(50),
                    settle: Duration::ZERO,
                },
            ),
            ..Programs::default()
        }
    }

    fn start(&self, home: &TestHome, language: Language) -> TestApp {
        let hour = Duration::from_secs(3600);
        let mut app = TestApp::with_programs(&home.paths, language, self.programs(), hour);
        app.settle();
        app
    }

    fn asked(&self) -> Vec<Request> {
        self.asked.lock().unwrap().clone()
    }
}

fn open_list(app: &mut TestApp) -> String {
    let texts = app.texts();
    let html = app.click(texts.free_memory);
    assert!(shows(&html, texts.looking_for_programs) || shows(&html, texts.which_programs));
    app.wait_for(|html| shows(html, texts.which_programs) || shows(html, texts.nothing_to_close))
}

/// What the line below the list says about the choice
fn chosen(app: &TestApp, number: usize, bytes: u64) -> bool {
    let (language, texts) = (Language::English, app.texts());
    shows(
        &app.html(),
        &(texts.chosen_programs)(number, &language.size(bytes)),
    )
}

#[test]
fn nothing_is_closed_before_the_user_agrees() {
    let home = TestHome::new();
    for (language, texts) in LANGUAGES {
        let mac = Mac::new();
        let mut app = mac.start(&home, language);
        for screen in Screen::ALL {
            app.change(|mut state| state.screen.set(screen));
            let html = open_list(&mut app);
            let text = text_of(&html);
            for expected in [
                texts.which_programs_hint,
                texts.programs_in_dock,
                texts.programs_in_background,
                texts.programs_in_background_hint,
                "Editor",
                "Terminal",
                "agent /opt/tools/agent",
                &language.size(4 * GB),
                &(texts.chosen_programs)(1, &language.size(4 * GB)),
            ] {
                assert!(text.contains(expected), "{screen:?}: {expected} in {text}");
            }
            let html = app.click(texts.cancel);
            assert!(!shows(&html, texts.which_programs));
        }
        assert_eq!(mac.asked(), []);
    }
}

#[test]
fn the_chosen_programs_are_closed_and_the_choice_is_kept() {
    let home = TestHome::new();
    let mac = Mac::new();
    let mut app = mac.start(&home, Language::English);
    open_list(&mut app);
    assert!(chosen(&app, 1, 4 * GB));
    app.tick_named("agent, 500.0 MB");
    assert!(chosen(&app, 2, 9 * GB / 2));
    app.tick_named("Editor, 4.0 GB");
    assert!(chosen(&app, 1, GB / 2));

    app.click(EN.close_programs);
    let html = app.wait_for(|html| text_of(html).contains(&(EN.programs_closed)(1)));
    assert_eq!(mac.asked(), [Request::Terminate(22)]);
    let size = Language::English.size(13 * GB / 2);
    assert!(text_of(&html).contains(&(EN.memory_in_use)(&size, &size)));
    let html = app.click(EN.close);
    assert!(!text_of(&html).contains(&(EN.programs_closed)(1)));

    // Only what differs from the proposal is kept.
    let saved = Settings::load(&app.paths, || panic!()).unwrap().settings;
    let saved: Vec<(&str, bool)> = saved
        .closes_programs
        .iter()
        .map(|(id, closes)| (id.as_str(), *closes))
        .collect();
    assert_eq!(saved, [("/opt/tools/agent", true), ("test.editor", false)]);

    // The editor is not chosen any more.
    open_list(&mut app);
    assert!(text_of(&app.html()).contains((EN.chosen_programs)(0, "").as_str()));
    app.tick_named("Editor, 4.0 GB");
    app.click(EN.close_programs);
    app.wait_for(|html| text_of(html).contains(&(EN.programs_closed)(1)));
    let saved = Settings::load(&app.paths, || panic!()).unwrap().settings;
    let ids: Vec<&String> = saved.closes_programs.keys().collect();
    assert_eq!(ids, ["/opt/tools/agent"]);
}

#[test]
fn a_program_that_stays_open_is_named() {
    let home = TestHome::new();
    for (language, texts) in LANGUAGES {
        let mac = Mac {
            stubborn: true,
            ..Mac::new()
        };
        let mut app = mac.start(&home, language);
        open_list(&mut app);
        let html = app.click(texts.close_programs);
        assert!(text_of(&html).contains(&(texts.waiting_for_programs)("Editor")));
        let still_open = (texts.programs_still_open)("Editor");
        let html = app.wait_for(|html| text_of(html).contains(&still_open));
        // Nothing was closed, so there is no success to report.
        assert!(!text_of(&html).contains(&(texts.programs_closed)(0)));
        assert_eq!(mac.asked(), [Request::Quit(20)]);
    }
}

#[test]
fn an_empty_list_says_so() {
    let home = TestHome::new();
    for (language, texts) in LANGUAGES {
        let mac = Mac::new();
        mac.snapshot.lock().unwrap().processes.clear();
        let mut app = mac.start(&home, language);
        let html = open_list(&mut app);
        assert!(shows(&html, texts.nothing_to_close));
        let html = app.click(texts.close);
        assert!(!shows(&html, texts.nothing_to_close));
    }
}

#[test]
fn the_question_of_a_start_comes_back_after_the_list() {
    let home = home_with_entries();
    let mut app = Mac::new().start(&home, Language::English);
    let wish = Wish::from(app.entry("qwen3.5"));
    let question = (EN.start_anyway_question)("qwen3.5");
    let html = app.change_server(|mut server| {
        server.consent.set(Some(Consent::Start(wish, Vec::new())));
    });
    assert!(text_of(&html).contains(&question));
    let html = open_list(&mut app);
    assert!(!text_of(&html).contains(&question));
    let html = app.click(EN.cancel);
    assert!(text_of(&html).contains(&question));
}

/// Writes the pages of the list: `LLM_MANAGER_PREVIEW=<folder> cargo test -p llm-manager
/// pages_of_the_list -- --ignored`
#[test]
#[ignore = "writes files for people to look at"]
fn pages_of_the_list() {
    let folder = PathBuf::from(std::env::var_os("LLM_MANAGER_PREVIEW").unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    for (language, texts) in LANGUAGES {
        let home = home_with_entries();
        let mac = Mac {
            stubborn: true,
            ..Mac::new()
        };
        let mut app = mac.start(&home, language);
        let html = open_list(&mut app);
        write_page(&folder, "programs", language, &html);
        app.change(|mut state| state.screen.set(Screen::Settings));
        write_page(&folder, "programs-settings", language, &app.html());
        let agent = format!("agent, {}", language.size(GB / 2));
        app.tick_named(&agent);
        app.click(texts.close_programs);
        let still_open = (texts.programs_still_open)("Editor");
        let html = app.wait_for(|html| text_of(html).contains(&still_open));
        write_page(&folder, "programs-closed", language, &html);
    }
}
