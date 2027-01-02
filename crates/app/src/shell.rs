//! Frame around all screens: sidebar, message area, current screen.

use dioxus::prelude::*;
use llm_core::i18n::Language;

use crate::downloads::DownloadStatus;
use crate::find::FindScreen;
use crate::freeing::{FreeMemoryButton, ProgramsToClose};
use crate::login::OpenAtLogin;
use crate::models::ModelsScreen;
use crate::server::ServerStatus;
use crate::state::{AppState, Screen};
use crate::status::{MemoryNotice, MemoryStatus};
use crate::tests::TestsScreen;
use crate::tests_state::TestStatus;
use crate::window::WindowMessage;

#[component]
pub fn Shell() -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let screen = (state.screen)();
    // The others have their own header.
    let is_fixed = screen != Screen::Settings;

    rsx! {
        div { class: "app", lang: state.language().code(),
            div { class: "sidebar",
                Navigation {}
                div { class: "status",
                    DownloadStatus {}
                    TestStatus {}
                    ServerStatus {}
                    MemoryStatus {}
                    FreeMemoryButton {}
                }
            }
            main { class: "content",
                // Scrolls in its own parts, so the filters stay visible.
                class: if is_fixed { "fixed" },
                WindowMessage {}
                ProgramsToClose {}
                NoticeBar {}
                MemoryNotice {}
                if !is_fixed {
                    h1 { {screen.label(texts)} }
                }
                match screen {
                    Screen::Models => rsx! { ModelsScreen {} },
                    Screen::Find => rsx! { FindScreen {} },
                    Screen::Tests => rsx! { TestsScreen {} },
                    Screen::Settings => rsx! { SettingsScreen {} },
                }
            }
        }
    }
}

#[component]
fn Navigation() -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let mut current = state.screen;

    rsx! {
        nav { aria_label: texts.navigation,
            ul {
                for screen in Screen::ALL {
                    li { key: "{screen:?}",
                        button {
                            r#type: "button",
                            // Said explicitly, else WebKit skips buttons with the Tab key unless
                            // a system setting is on.
                            tabindex: "0",
                            aria_current: if current() == screen { "page" },
                            onclick: move |_| current.set(screen),
                            {screen.label(texts)}
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn NoticeBar() -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let mut problem = state.problem;

    rsx! {
        // Always present, so screen readers announce a message that appears later.
        div { role: "status",
            if let Some(current) = problem() {
                div { class: "notice",
                    p { {current.text(texts)} }
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| problem.set(None),
                        {texts.close}
                    }
                }
            }
        }
    }
}

/// The same in both languages
const APP_VERSION: &str = concat!("LlmManager ", env!("CARGO_PKG_VERSION"));

#[component]
fn SettingsScreen() -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let current = state.language();

    rsx! {
        fieldset { aria_describedby: "language-hint",
            legend { {texts.language} }
            div { class: "choices",
                for language in Language::ALL {
                    label { key: "{language.code()}", lang: language.code(),
                        input {
                            r#type: "radio",
                            name: "language",
                            tabindex: "0",
                            value: language.code(),
                            checked: language == current,
                            onchange: move |_| state.set_language(language),
                        }
                        {language.native_name()}
                    }
                }
            }
            p { id: "language-hint", class: "hint", {texts.language_hint} }
        }
        OpenAtLogin {}
        // So the user can say which version has a problem.
        p { class: "hint version", {APP_VERSION} }
    }
}

#[cfg(test)]
mod tests {
    use llm_core::i18n::{DE, EN};

    use super::*;
    use crate::state::SettingsProblem;
    use crate::testing::{TestApp, TestHome, shows};

    #[test]
    fn starts_with_the_saved_language() {
        let home = TestHome::new();
        for (language, texts) in [(Language::German, &DE), (Language::English, &EN)] {
            let app = TestApp::start(&home.paths, language);
            assert!(shows(&app.html(), texts.searching));
        }
    }

    #[test]
    fn switching_the_language_changes_every_screen_and_is_saved() {
        let home = TestHome::new();
        let mut app = TestApp::start(&home.paths, Language::German);
        app.settle();
        for screen in Screen::ALL {
            let german = app.change(|mut state| {
                state.set_language(Language::German);
                state.screen.set(screen);
                state.problem.set(Some(SettingsProblem::Damaged));
            });
            assert_eq!(app.saved_language(), Language::German);
            let english = app.change(|state| state.set_language(Language::English));
            assert_eq!(app.saved_language(), Language::English);

            for (html, own, other) in [(&german, &DE, &EN), (&english, &EN, &DE)] {
                assert!(html.contains(&format!("<h1>{}</h1>", screen.label(own))));
                for (own, other) in [
                    (own.nav_models, other.nav_models),
                    (own.nav_find, other.nav_find),
                    (own.nav_settings, other.nav_settings),
                    (own.settings_damaged, other.settings_damaged),
                    (own.close, other.close),
                ] {
                    assert!(shows(html, own), "{screen:?} does not show {own:?}");
                    assert!(!shows(html, other), "{screen:?} still shows {other:?}");
                }
            }
            let (own, other) = match screen {
                Screen::Models => (EN.no_models, DE.no_models),
                Screen::Find => (EN.find_intro, DE.find_intro),
                Screen::Tests => (EN.tests_about, DE.tests_about),
                Screen::Settings => (EN.language_hint, DE.language_hint),
            };
            assert!(shows(&german, other) && !shows(&german, own));
            assert!(shows(&english, own) && !shows(&english, other));
        }
    }

    #[test]
    fn the_settings_name_the_version() {
        let home = TestHome::new();
        let mut app = TestApp::start(&home.paths, Language::German);
        let html = app.change(|mut state| state.screen.set(Screen::Settings));
        assert!(shows(&html, APP_VERSION));
        assert!(APP_VERSION.starts_with(crate::APP_NAME));
    }

    #[test]
    fn the_empty_tests_screen_leads_to_the_models() {
        let home = TestHome::new();
        let mut app = TestApp::start(&home.paths, Language::German);
        app.settle();
        let html = app.change(|mut state| state.screen.set(Screen::Tests));
        assert!(shows(&html, DE.nothing_to_test));
        let html = app.click(DE.open_models);
        assert!(html.contains(&format!("<h1>{}</h1>", DE.nav_models)));
    }

    #[test]
    fn a_failed_save_is_shown_until_saving_works_again() {
        let home = TestHome::new();
        let mut app = TestApp::start(&home.paths, Language::German);
        // A folder in place of the file makes the save fail.
        let file = app.paths.settings_file();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();

        let html = app.change(|state| state.set_language(Language::English));
        assert!(shows(&html, EN.settings_not_saved));

        std::fs::remove_dir(&file).unwrap();
        let html = app.change(|state| state.set_language(Language::German));
        assert!(!shows(&html, DE.settings_not_saved));
        assert_eq!(app.saved_language(), Language::German);
    }
}
