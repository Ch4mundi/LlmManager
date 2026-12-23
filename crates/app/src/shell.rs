//! Frame around all screens: sidebar, message area, current screen.

use dioxus::prelude::*;
use llm_core::i18n::Language;

use crate::state::{AppState, Screen};

#[component]
pub fn Shell() -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let screen = (state.screen)();

    rsx! {
        div { class: "app", lang: state.language().code(),
            Sidebar {}
            main { class: "content",
                NoticeBar {}
                h1 { {screen.label(texts)} }
                match screen {
                    Screen::Models => rsx! { Later { about: texts.models_about } },
                    Screen::Find => rsx! { Later { about: texts.find_about } },
                    Screen::Tests => rsx! { Later { about: texts.tests_about } },
                    Screen::Settings => rsx! { SettingsScreen {} },
                }
            }
        }
    }
}

#[component]
fn Sidebar() -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let mut current = state.screen;

    rsx! {
        nav { class: "sidebar", aria_label: texts.navigation,
            ul {
                for screen in Screen::ALL {
                    li { key: "{screen:?}",
                        button {
                            r#type: "button",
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
                    button { r#type: "button", onclick: move |_| problem.set(None), {texts.close} }
                }
            }
        }
    }
}

/// Stands in for a screen that a later plan adds.
#[component]
fn Later(about: &'static str) -> Element {
    let texts = use_context::<AppState>().texts();

    rsx! {
        p { {about} }
        p { class: "hint", {texts.later_phase} }
    }
}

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
    }
}

#[cfg(test)]
mod tests {
    use dioxus::core::{NoOpMutations, ScopeId};
    use llm_core::i18n::{DE, EN};
    use llm_core::paths::Paths;
    use llm_core::settings::Settings;

    use super::*;
    use crate::App;
    use crate::state::SettingsProblem;

    /// The app without a window, with a temporary folder in place of the home folder.
    struct TestApp {
        dom: VirtualDom,
        paths: Paths,
        _root: tempfile::TempDir,
    }

    impl TestApp {
        fn start(language: Language) -> Self {
            let root = tempfile::tempdir().unwrap();
            let paths = Paths::under(root.path());
            Settings { language }.save(&paths).unwrap();
            let mut dom = VirtualDom::new(App).with_root_context(paths.clone());
            dom.rebuild_in_place();
            Self {
                dom,
                paths,
                _root: root,
            }
        }

        fn change(&mut self, action: impl FnOnce(AppState)) -> String {
            self.dom
                .in_scope(ScopeId::APP, || action(consume_context::<AppState>()));
            self.dom.render_immediate(&mut NoOpMutations);
            self.html()
        }

        fn html(&self) -> String {
            dioxus_ssr::render(&self.dom)
        }

        fn saved_language(&self) -> Language {
            Settings::load(&self.paths, || panic!("no language saved"))
                .unwrap()
                .settings
                .language
        }
    }

    /// Compares whole text nodes, because "Find" is also part of "Finden".
    fn shows(html: &str, text: &str) -> bool {
        html.contains(&format!(">{text}<"))
    }

    #[test]
    fn starts_with_the_saved_language() {
        assert!(shows(
            &TestApp::start(Language::German).html(),
            DE.models_about
        ));
        assert!(shows(
            &TestApp::start(Language::English).html(),
            EN.models_about
        ));
    }

    #[test]
    fn switching_the_language_changes_every_screen_and_is_saved() {
        let mut app = TestApp::start(Language::German);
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
                Screen::Models => (EN.models_about, DE.models_about),
                Screen::Find => (EN.find_about, DE.find_about),
                Screen::Tests => (EN.tests_about, DE.tests_about),
                Screen::Settings => (EN.language_hint, DE.language_hint),
            };
            assert!(shows(&german, other) && !shows(&german, own));
            assert!(shows(&english, own) && !shows(&english, other));
        }
    }

    #[test]
    fn a_failed_save_is_shown_until_saving_works_again() {
        let mut app = TestApp::start(Language::German);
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
