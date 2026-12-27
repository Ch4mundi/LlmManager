use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use llm_core::i18n::{DE, EN, Language};
use llm_core::login::WITHOUT_WINDOW;

use super::*;
use crate::server::tests::lm_studio::Both;
use crate::state::Screen;
use crate::testing::{Programs, TestApp, TestHome, shows, text_of, write_page};
use crate::window::Opening;

const BOTH: [(Language, &Texts); 2] = [(Language::German, &DE), (Language::English, &EN)];

/// Puts an app there. Returns its program.
fn app_in(folder: PathBuf) -> PathBuf {
    let program = folder.join("LlmManager.app/Contents/MacOS/llm-manager");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::write(&program, "").unwrap();
    program.canonicalize().unwrap()
}

fn installed(home: &TestHome) -> PathBuf {
    app_in(home.paths.all_applications.clone())
}

fn login(home: &TestHome, program: &std::path::Path) -> Login {
    Login::new(&home.paths, Some(program), |_| false)
}

fn bundle(program: &std::path::Path) -> &std::path::Path {
    program.ancestors().nth(3).unwrap()
}

/// The settings, as soon as the state is known
fn settings(home: &TestHome, language: Language, programs: Programs) -> TestApp {
    // Looks again often, like after a change outside of the app.
    let pace = Duration::from_millis(20);
    let mut app = TestApp::with_programs(&home.paths, language, programs, pace);
    app.change(|mut state| state.screen.set(Screen::Settings));
    app.wait_for(|html| html.contains("open-at-login"));
    app
}

fn started_by(program: &std::path::Path) -> Programs {
    Programs {
        program: Some(program.to_owned()),
        ..Programs::default()
    }
}

fn is_on(html: &str) -> bool {
    let (before, _) = html.split_once("id=\"open-at-login\"").unwrap();
    let (_, tag) = before.rsplit_once('<').unwrap();
    let (_, after) = html.split_once("id=\"open-at-login\"").unwrap();
    let (rest, _) = after.split_once('>').unwrap();
    tag.contains("checked=true") || rest.contains("checked=true")
}

fn can_click(html: &str) -> bool {
    let (_, after) = html.split_once("id=\"open-at-login\"").unwrap();
    !after.split_once('>').unwrap().0.contains("disabled=true")
}

#[test]
fn the_switch_shows_what_the_file_says() {
    for (language, texts) in BOTH {
        let home = TestHome::new();
        let program = installed(&home);
        let file = home.paths.login_agent();
        let mut app = settings(&home, language, started_by(&program));
        let html = app.html();
        assert!(shows(&html, texts.open_at_login) && shows(&html, texts.open_at_login_hint));
        assert!(!is_on(&html) && can_click(&html));
        assert!(!shows(&html, texts.login_where));
        assert!(!file.exists());

        app.click_on("open-at-login");
        let html = app.wait_for(is_on);
        assert!(shows(&html, texts.login_where) && can_click(&html));
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains(WITHOUT_WINDOW));
        // There is no button that would correct what is right.
        assert!(!shows(&html, texts.login_correct));

        // Somebody removes the file while the settings are open.
        fs::remove_file(&file).unwrap();
        app.wait_for(|html| !is_on(html));

        app.click_on("open-at-login");
        app.wait_for(is_on);
        app.click_on("open-at-login");
        app.wait_for(|html| !is_on(html));
        assert!(!file.exists());
    }
}

/// Like behind a locked screen
#[test]
fn a_window_that_nobody_sees_has_the_switch_too() {
    let home = TestHome::new();
    let program = installed(&home);
    let programs = Programs {
        opening: Opening::MenuBar,
        ..started_by(&program)
    };
    let mut app = settings(&home, Language::English, programs);
    assert!(app.in_window(|window| !window.is_seen()));
    // But then nobody asks the disk again and again.
    login(&home, &program).switch_on().unwrap();
    for _ in 0..5 {
        app.pause(Duration::from_millis(30));
    }
    assert!(!is_on(&app.html()));
    app.change_window(|mut window| {
        window.open();
        // What the page says as soon as macOS shows it
        window.is_shown.set(true);
    });
    app.wait_for(is_on);
}

#[test]
fn a_foreign_file_is_left_alone() {
    for (language, texts) in BOTH {
        let home = TestHome::new();
        let program = installed(&home);
        login(&home, &program).switch_on().unwrap();
        let file = home.paths.login_agent();
        let text = fs::read_to_string(&file)
            .unwrap()
            .replace("<true/>", "<false/>");
        fs::write(&file, &text).unwrap();

        let mut app = settings(&home, language, started_by(&program));
        let html = app.html();
        let short = home.paths.short(&file);
        assert!(shows(&html, &(texts.login_foreign)(&short)));
        assert!(!is_on(&html) && !can_click(&html));
        // Even if a click came through
        app.click_on("open-at-login");
        app.pause(Duration::from_millis(100));
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
}

#[test]
fn an_unreadable_file_says_why() {
    let home = TestHome::new();
    let program = installed(&home);
    login(&home, &program).switch_on().unwrap();
    let file = home.paths.login_agent();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    let app = settings(&home, Language::German, started_by(&program));
    let html = app.html();
    let short = home.paths.short(&file);
    assert!(shows(&html, &(DE.login_unreadable)(&short)));
    assert!(html.contains("class=\"technical\"") && !can_click(&html));
}

#[test]
fn an_entry_that_leads_elsewhere_can_be_corrected() {
    for (language, texts) in BOTH {
        for is_gone in [false, true] {
            let home = TestHome::new();
            let old = app_in(home.paths.all_applications.join("Tools"));
            login(&home, &old).switch_on().unwrap();
            if is_gone {
                fs::remove_dir_all(bundle(&old)).unwrap();
            }
            let new = app_in(home.path("Applications"));
            let mut app = settings(&home, language, started_by(&new));
            let html = app.html();
            let short = home.paths.short(bundle(&old));
            let text = if is_gone {
                (texts.login_app_gone)(&short)
            } else {
                (texts.login_other_copy)(&short)
            };
            assert!(shows(&html, &text), "{}", text_of(&html));
            assert!(is_on(&html) && can_click(&html));

            app.click(texts.login_correct);
            let html = app.wait_for(|html| shows(html, texts.login_where));
            assert!(!shows(&html, texts.login_correct));
            let look = login(&home, &new).look();
            let leads_here = matches!(
                look.entry,
                Entry::Own {
                    opens: Opens::ThisCopy,
                    ..
                }
            );
            assert!(leads_here, "{look:?}");
        }
    }
}

#[test]
fn an_entry_that_is_off_in_system_settings_says_so() {
    for (language, texts) in BOTH {
        let home = TestHome::new();
        let program = installed(&home);
        login(&home, &program).switch_on().unwrap();
        let programs = Programs {
            is_switched_off: true,
            ..started_by(&program)
        };
        let app = settings(&home, language, programs);
        let html = app.html();
        assert!(shows(&html, texts.login_switched_off) && is_on(&html));
    }
}

#[test]
fn a_file_that_cannot_be_written_says_why() {
    for (language, texts) in BOTH {
        let home = TestHome::new();
        let program = installed(&home);
        fs::create_dir_all(&home.paths.launch_agents).unwrap();
        let rights = |mode| {
            let folder = &home.paths.launch_agents;
            fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
        };
        rights(0o555);
        let mut app = settings(&home, language, started_by(&program));
        let short = home.paths.short(&home.paths.login_agent());
        let problem = (texts.login_not_changed)(&short);
        app.click_on("open-at-login");
        let html = app.wait_for(|html| shows(html, &problem));
        assert!(!is_on(&html) && can_click(&html));
        assert!(html.contains("class=\"technical\""));

        // The next click tries again.
        rights(0o755);
        app.click_on("open-at-login");
        let html = app.wait_for(is_on);
        assert!(!shows(&html, &problem));
    }
}

#[test]
fn only_an_installed_app_can_be_opened_at_login() {
    for (language, texts) in BOTH {
        let home = TestHome::new();
        let app = settings(&home, language, Programs::default());
        let html = app.html();
        assert!(shows(&html, texts.login_needs_app));
        assert!(!is_on(&html) && !can_click(&html));

        let built = app_in(home.path("dist.noindex"));
        let app = settings(&home, language, started_by(&built));
        let html = app.html();
        let short = home.paths.short(bundle(&built));
        assert!(shows(&html, &(texts.login_wrong_folder)(&short)));
        assert!(!is_on(&html) && !can_click(&html));
        assert!(!home.paths.launch_agents.exists());
    }
}

#[test]
fn after_the_login_there_is_no_window_and_no_model_starts() {
    let home = crate::testing::home_with_entries();
    let programs = Programs {
        opening: Opening::MenuBar,
        ..Programs::default()
    };
    let hour = Duration::from_secs(3600);
    let mut app = TestApp::with_programs(&home.paths, Language::German, programs, hour);
    app.settle();
    assert_eq!(app.orders(), []);
    assert!(app.in_window(|window| !*window.is_open.peek() && !window.is_seen()));
    // The menu works like after closing the window.
    let menu = format!("{:?}", app.menu_bar());
    assert!(menu.contains("qwen3.5"), "{menu}");
    // The programs that start a model do not exist here. Trying one would be a message.
    let html = app.pause(Duration::from_millis(100));
    assert!(!html.contains("role=\"alert\""), "{}", text_of(&html));

    app.change_window(|window| window.open());
    assert_eq!(app.orders(), [crate::window::Order::Show]);
    assert!(app.in_window(|window| *window.is_open.peek()));
}

/// Both programs are there, and the model that ran last could start again.
#[test]
fn after_the_login_nobody_is_asked_to_start_a_model() {
    let both = Both::new(Language::German);
    let selected = both.home.paths.selected_file();
    fs::create_dir_all(selected.parent().unwrap()).unwrap();
    fs::write(selected, "qwen3.5\n").unwrap();
    let programs = Programs {
        opening: Opening::MenuBar,
        launchctl: both.mac.launchctl.clone(),
        llama_port: both.mac.port,
        lms: both.studio.lms.clone(),
        lm_studio_port: both.studio.port,
        ollama_port: both.studio.ollama_port,
        ..Programs::default()
    };
    let often = Duration::from_millis(20);
    let mut app = TestApp::with_programs(&both.home.paths, Language::German, programs, often);
    for _ in 0..20 {
        app.pause(Duration::from_millis(30));
    }
    let menu = format!("{:?}", app.menu_bar());
    assert!(
        menu.contains(DE.server_stopped) && menu.contains("qwen3.5"),
        "{menu}"
    );
    assert_eq!(both.journal(), [""; 0]);
    assert_eq!(app.orders(), []);
}

#[test]
#[ignore = "writes files for people to look at"]
fn pages_of_the_settings() {
    let folder = PathBuf::from(std::env::var_os("LLM_MANAGER_PREVIEW").unwrap());
    for (language, _) in BOTH {
        let page = |name: &str, home: &TestHome, programs: Programs, after: Option<&str>| {
            let mut app = settings(home, language, programs);
            app.settle();
            if let Some(after) = after {
                app.click_on("open-at-login");
                app.wait_for(|html| shows(html, after));
            }
            // As on a real Mac
            let root = home.paths.home.canonicalize().unwrap();
            let html = app.html();
            let html = html.replace(&format!("{}/all-users/", root.display()), "/");
            let html = html.replace(root.to_str().unwrap(), "~");
            write_page(&folder, name, language, &html);
        };
        let texts = language.texts();
        let home = TestHome::new();
        let program = installed(&home);
        page("login-1-off", &home, started_by(&program), None);
        let on = Some(texts.login_where);
        page("login-2-on", &home, started_by(&program), on);
        page(
            "login-3-off-in-system-settings",
            &home,
            Programs {
                is_switched_off: true,
                ..started_by(&program)
            },
            None,
        );
        let other = app_in(home.path("Applications"));
        page("login-4-other-copy", &home, started_by(&other), None);
        fs::remove_dir_all(bundle(&program)).unwrap();
        page("login-5-app-gone", &home, started_by(&other), None);
        let file = home.paths.login_agent();
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("<true/>", "<false/>")).unwrap();
        page("login-6-foreign", &home, started_by(&other), None);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        page("login-7-unreadable", &home, started_by(&other), None);

        let home = TestHome::new();
        let program = installed(&home);
        fs::create_dir_all(&home.paths.launch_agents).unwrap();
        fs::set_permissions(&home.paths.launch_agents, fs::Permissions::from_mode(0o555)).unwrap();
        let short = home.paths.short(&home.paths.login_agent());
        let problem = (texts.login_not_changed)(&short);
        let problem = Some(problem.as_str());
        page("login-8-not-written", &home, started_by(&program), problem);
        page("login-9-no-app", &home, Programs::default(), None);
        let built = app_in(home.path("dist.noindex"));
        page("login-10-wrong-folder", &home, started_by(&built), None);
    }
}
