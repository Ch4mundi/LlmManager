//! The menu of the app at the left end of the menu bar, in the order that macOS apps have.

use dioxus::desktop::muda::{self, Menu};
use llm_core::i18n::Texts;

use crate::menu::{Action, Row, Shown, System};

/// Place of the menu "Window", which macOS fills with the open windows
const WINDOW_MENU: usize = 3;

/// `is_open`: the window is there, so it can be closed.
pub fn describe(texts: &Texts, is_open: bool) -> Vec<Row> {
    vec![
        Row::Menu(
            crate::APP_NAME,
            vec![
                Row::System(System::About, texts.menu_about),
                Row::Separator,
                Row::with_keys(texts.menu_settings, Action::Settings, "Cmd+,"),
                Row::Separator,
                Row::System(System::Hide, texts.menu_hide),
                Row::System(System::HideOthers, texts.menu_hide_others),
                Row::System(System::ShowAll, texts.menu_show_all),
                Row::Separator,
                // Not the one of macOS, which ends the app without a question.
                Row::with_keys(texts.menu_quit, Action::Quit, "Cmd+Q"),
            ],
        ),
        Row::Menu(
            texts.menu_edit,
            vec![
                Row::System(System::Undo, texts.undo),
                Row::System(System::Redo, texts.redo),
                Row::Separator,
                Row::System(System::Cut, texts.cut),
                Row::System(System::Copy, texts.copy),
                Row::System(System::Paste, texts.paste),
                Row::System(System::SelectAll, texts.select_all),
            ],
        ),
        Row::Menu(
            texts.menu_view,
            vec![Row::System(System::FullScreen, texts.full_screen)],
        ),
        Row::Menu(
            texts.menu_window,
            vec![
                Row::with_keys(texts.close, Action::Close, "Cmd+W").enabled(is_open),
                Row::System(System::Minimize, texts.minimize),
                Row::System(System::Zoom, texts.zoom),
                Row::Separator,
                // macOS adds the name of the window below, as soon as there is one.
                Row::with_keys(texts.open_app, Action::Open, "Cmd+0"),
                Row::Separator,
                Row::System(System::BringAllToFront, texts.bring_all_to_front),
            ],
        ),
    ]
}

/// The real menu. Only on the main thread
pub struct AppMenu {
    menu: Menu,
    shown: Shown,
}

impl AppMenu {
    /// Takes the place of the English menu that Dioxus has made.
    pub fn new(rows: &[Row]) -> Result<Self, muda::Error> {
        let mut new = Self {
            menu: Menu::new(),
            shown: Shown::default(),
        };
        new.show(rows)?;
        new.menu.init_for_nsapp();
        if let Some(menu) = new.shown.submenu(WINDOW_MENU) {
            menu.set_as_windows_menu_for_nsapp();
        }
        Ok(new)
    }

    pub fn show(&mut self, rows: &[Row]) -> Result<(), muda::Error> {
        self.shown.show(&self.menu, rows)
    }
}

#[cfg(test)]
mod tests {
    use dioxus::desktop::muda::accelerator::Accelerator;
    use llm_core::i18n::{DE, EN};

    use super::*;
    use crate::menu::tests::lines;

    #[test]
    fn the_usual_order_in_both_languages() {
        assert_eq!(
            lines(&describe(&DE, true)),
            [
                "LlmManager: Über LlmManager, -, Einstellungen …, -, LlmManager ausblenden, \
                 Andere ausblenden, Alle einblenden, -, LlmManager beenden",
                "Bearbeiten: Widerrufen, Wiederholen, -, Ausschneiden, Kopieren, Einsetzen, \
                 Alles auswählen",
                "Darstellung: Vollbildmodus ein/aus",
                "Fenster: Schließen, Im Dock ablegen, Zoomen, -, LlmManager öffnen, -, \
                 Alle nach vorne bringen",
            ]
        );
        assert_eq!(
            lines(&describe(&EN, false)),
            [
                "LlmManager: About LlmManager, -, Settings…, -, Hide LlmManager, Hide Others, \
                 Show All, -, Quit LlmManager",
                "Edit: Undo, Redo, -, Cut, Copy, Paste, Select All",
                "View: Toggle Full Screen",
                "Window: (Close), Minimize, Zoom, -, Open LlmManager, -, Bring All to Front",
            ]
        );
    }

    #[test]
    fn the_window_menu_has_its_place() {
        let rows = describe(&EN, true);
        assert!(matches!(&rows[WINDOW_MENU], Row::Menu(label, _) if *label == EN.menu_window));
    }

    /// Without them, copy and paste would not work in the text fields.
    #[test]
    fn macos_handles_everything_in_text_fields() {
        let Row::Menu(_, edit) = &describe(&DE, true)[1] else {
            panic!();
        };
        for system in [
            System::Undo,
            System::Redo,
            System::Cut,
            System::Copy,
            System::Paste,
            System::SelectAll,
        ] {
            let is_it = |row: &&Row| matches!(row, Row::System(own, _) if *own == system);
            assert_eq!(edit.iter().filter(is_it).count(), 1, "{system:?}");
        }
    }

    #[test]
    fn shortcuts_are_valid_and_unique() {
        let mut all = Vec::new();
        for row in describe(&EN, true) {
            let Row::Menu(_, rows) = row else {
                panic!();
            };
            for row in rows {
                if let Row::Item(item) = row {
                    let keys = item.keys.unwrap();
                    keys.parse::<Accelerator>().unwrap();
                    all.push(keys);
                }
            }
        }
        assert_eq!(all, ["Cmd+,", "Cmd+Q", "Cmd+W", "Cmd+0"]);
    }
}
