//! Menus as plain data, which tests can read, and the one place that turns them into real ones.

use dioxus::desktop::muda::accelerator::Accelerator;
use dioxus::desktop::muda::{
    self, AboutMetadata, CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu,
};
use dioxus::prelude::*;

/// What a click does. The same in the menu bar icon and in the menu of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Takes the key of an entry in the model list.
    Start(String),
    /// Stops what runs, or cancels what is starting.
    End,
    Open,
    /// Opens the list of models, which has the question or the message above it.
    Show,
    /// Opens the list of downloads.
    Downloads,
    /// Opens the details of the model that is tested, or that was.
    Test,
    Settings,
    Close,
    Quit,
    StopAndQuit,
}

impl Action {
    /// All but [`Self::Start`]
    const FIXED: [(&str, Self); 9] = [
        ("end", Self::End),
        ("open", Self::Open),
        ("show", Self::Show),
        ("downloads", Self::Downloads),
        ("test", Self::Test),
        ("settings", Self::Settings),
        ("close", Self::Close),
        ("quit", Self::Quit),
        ("stop-and-quit", Self::StopAndQuit),
    ];
    const START: &str = "start ";

    /// macOS only gives back the id of the item that was clicked.
    fn id(&self) -> String {
        if let Self::Start(key) = self {
            return format!("{}{key}", Self::START);
        }
        let mut fixed = Self::FIXED.iter();
        let id = fixed.find(|(_, action)| action == self);
        id.map_or_else(String::new, |(id, _)| (*id).to_owned())
    }

    pub fn from_id(id: &str) -> Option<Self> {
        if let Some(key) = id.strip_prefix(Self::START) {
            return Some(Self::Start(key.to_owned()));
        }
        let mut fixed = Self::FIXED.into_iter();
        fixed.find(|(own, _)| *own == id).map(|(_, action)| action)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Only says something
    Line(String),
    Item(Item),
    Separator,
    /// macOS does it, in the text field that has the focus or with the window.
    System(System, &'static str),
    Menu(&'static str, Vec<Row>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub action: Action,
    pub is_enabled: bool,
    /// `None` for an item that never has a check mark
    pub is_checked: Option<bool>,
    pub keys: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    About,
    Hide,
    HideOthers,
    ShowAll,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    FullScreen,
    Minimize,
    Zoom,
    BringAllToFront,
}

impl Row {
    pub fn item(label: impl Into<String>, action: Action) -> Self {
        Self::Item(Item {
            label: label.into(),
            action,
            is_enabled: true,
            is_checked: None,
            keys: None,
        })
    }

    pub fn with_keys(label: &str, action: Action, keys: &'static str) -> Self {
        match Self::item(label, action) {
            Self::Item(item) => Self::Item(Item {
                keys: Some(keys),
                ..item
            }),
            row => row,
        }
    }

    pub fn enabled(self, is_enabled: bool) -> Self {
        match self {
            Self::Item(item) => Self::Item(Item { is_enabled, ..item }),
            row => row,
        }
    }

    /// For the log: the words, and whether it can be clicked and has a check mark
    pub fn describe(&self) -> String {
        match self {
            Self::Line(text) => format!("line {text:?}"),
            Self::Separator => "separator".to_owned(),
            Self::System(system, _) => format!("{system:?}"),
            Self::Menu(label, _) => format!("menu {label:?}"),
            Self::Item(item) => {
                let gray = if item.is_enabled { "" } else { ", gray" };
                let mark = match item.is_checked {
                    Some(true) => ", with mark",
                    Some(false) => ", without mark",
                    None => "",
                };
                format!("item {:?}{gray}{mark}", item.label)
            }
        }
    }

    /// Whether the real item can stay and only needs other words.
    fn is_same_item(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Item(own), Self::Item(other)) => {
                own.action == other.action
                    && own.keys == other.keys
                    && own.is_checked.is_some() == other.is_checked.is_some()
            }
            (Self::System(own, _), Self::System(other, _)) => own == other,
            (Self::Line(_), Self::Line(_)) | (Self::Separator, Self::Separator) => true,
            (Self::Menu(..), Self::Menu(..)) => true,
            _ => false,
        }
    }
}

/// `&` would mark the next letter as a shortcut and disappear.
fn escaped(label: &str) -> String {
    label.replace('&', "&&")
}

enum Handle {
    Item(MenuItem),
    Check(CheckMenuItem),
    System(PredefinedMenuItem),
    Menu(Submenu, Shown),
}

impl Handle {
    fn new(row: &Row) -> Result<Self, muda::Error> {
        Ok(match row {
            Row::Line(text) => Self::Item(MenuItem::new(escaped(text), false, None)),
            Row::Separator => Self::System(PredefinedMenuItem::separator()),
            Row::System(system, label) => Self::System(system.item(label)),
            Row::Item(item) => {
                let id = item.action.id();
                let keys = item.keys.map(str::parse::<Accelerator>).transpose();
                let keys = keys.unwrap_or_else(|error| {
                    error!("shortcut of {id}: {error}");
                    None
                });
                match item.is_checked {
                    Some(is_checked) => Self::Check(CheckMenuItem::with_id(
                        id,
                        &item.label,
                        item.is_enabled,
                        is_checked,
                        keys,
                    )),
                    None => Self::Item(MenuItem::with_id(
                        id,
                        escaped(&item.label),
                        item.is_enabled,
                        keys,
                    )),
                }
            }
            Row::Menu(label, rows) => {
                let menu = Submenu::new(escaped(label), true);
                let mut shown = Shown::default();
                shown.show(&menu, rows)?;
                Self::Menu(menu, shown)
            }
        })
    }

    fn change(&mut self, row: &Row) -> Result<(), muda::Error> {
        match (self, row) {
            (Self::Item(own), Row::Line(text)) => own.set_text(escaped(text)),
            (Self::Item(own), Row::Item(item)) => {
                own.set_text(escaped(&item.label));
                own.set_enabled(item.is_enabled);
            }
            (Self::Check(own), Row::Item(item)) => {
                own.set_text(&item.label);
                own.set_enabled(item.is_enabled);
            }
            (Self::System(own), Row::System(_, label)) => own.set_text(label),
            (Self::Menu(menu, shown), Row::Menu(label, rows)) => {
                menu.set_text(escaped(label));
                shown.show(menu, rows)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn item(&self) -> &dyn IsMenuItem {
        match self {
            Self::Item(item) => item,
            Self::Check(item) => item,
            Self::System(item) => item,
            Self::Menu(menu, _) => menu,
        }
    }
}

impl System {
    fn item(self, label: &str) -> PredefinedMenuItem {
        let text = Some(label);
        match self {
            Self::About => PredefinedMenuItem::about(
                text,
                Some(AboutMetadata {
                    name: Some(crate::APP_NAME.to_owned()),
                    version: Some(env!("CARGO_PKG_VERSION").to_owned()),
                    ..AboutMetadata::default()
                }),
            ),
            Self::Hide => PredefinedMenuItem::hide(text),
            Self::HideOthers => PredefinedMenuItem::hide_others(text),
            Self::ShowAll => PredefinedMenuItem::show_all(text),
            Self::Undo => PredefinedMenuItem::undo(text),
            Self::Redo => PredefinedMenuItem::redo(text),
            Self::Cut => PredefinedMenuItem::cut(text),
            Self::Copy => PredefinedMenuItem::copy(text),
            Self::Paste => PredefinedMenuItem::paste(text),
            Self::SelectAll => PredefinedMenuItem::select_all(text),
            Self::FullScreen => PredefinedMenuItem::fullscreen(text),
            Self::Minimize => PredefinedMenuItem::minimize(text),
            Self::Zoom => PredefinedMenuItem::maximize(text),
            Self::BringAllToFront => PredefinedMenuItem::bring_all_to_front(text),
        }
    }
}

/// A menu that can get and lose items while it is open
pub trait Container {
    fn insert(&self, item: &dyn IsMenuItem, position: usize) -> Result<(), muda::Error>;
    fn remove(&self, item: &dyn IsMenuItem) -> Result<(), muda::Error>;
}

impl Container for Menu {
    fn insert(&self, item: &dyn IsMenuItem, position: usize) -> Result<(), muda::Error> {
        self.insert(item, position)
    }

    fn remove(&self, item: &dyn IsMenuItem) -> Result<(), muda::Error> {
        self.remove(item)
    }
}

impl Container for Submenu {
    fn insert(&self, item: &dyn IsMenuItem, position: usize) -> Result<(), muda::Error> {
        self.insert(item, position)
    }

    fn remove(&self, item: &dyn IsMenuItem) -> Result<(), muda::Error> {
        self.remove(item)
    }
}

/// What macOS shows at the moment
#[derive(Default)]
pub struct Shown {
    rows: Vec<(Row, Handle)>,
}

impl Shown {
    /// Only touches what is different, so an open menu neither closes nor flickers.
    pub fn show(&mut self, menu: &impl Container, rows: &[Row]) -> Result<(), muda::Error> {
        let (first, last) = different_part(&self.rows, rows);
        for (_, handle) in self.rows.drain(first..self.rows.len() - last) {
            menu.remove(handle.item())?;
        }
        for (index, row) in rows.iter().enumerate().take(rows.len() - last).skip(first) {
            let handle = Handle::new(row)?;
            menu.insert(handle.item(), index)?;
            self.rows.insert(index, (row.clone(), handle));
        }
        for ((shown, handle), row) in self.rows.iter_mut().zip(rows) {
            if shown != row {
                handle.change(row)?;
                *shown = row.clone();
            }
            // Always, because macOS has changed the mark of an item that was clicked.
            if let (Handle::Check(own), Row::Item(item)) = (&*handle, row) {
                own.set_checked(item.is_checked == Some(true));
            }
        }
        Ok(())
    }

    /// The menu with this place in the menu of the app
    pub fn submenu(&self, index: usize) -> Option<&Submenu> {
        match self.rows.get(index) {
            Some((_, Handle::Menu(menu, _))) => Some(menu),
            _ => None,
        }
    }
}

/// How many items can stay at the beginning and at the end
fn different_part<T>(shown: &[(Row, T)], rows: &[Row]) -> (usize, usize) {
    let is_same = |((own, _), other): &(&(Row, T), &Row)| own.is_same_item(other);
    let first = shown.iter().zip(rows).take_while(is_same).count();
    let rest = shown[first..].iter().rev().zip(rows[first..].iter().rev());
    (first, rest.take_while(is_same).count())
}

/// Gives the value to a real menu now and after each change. The value is an argument, so nobody can
/// forget to read it: until 03-04, only a `debug!` line did that. The finished app skips such lines,
/// so the menu of the icon stood still there until the next click in it (ISS-016).
pub fn use_shown<T: Clone + PartialEq + 'static>(
    value: Memo<T>,
    mut show: impl FnMut(T) + 'static,
) {
    use_effect(move || show(value()));
}

#[cfg(test)]
pub mod tests {
    use std::cell::RefCell;
    use std::time::Duration;

    use super::*;

    /// One line for each row, as people would describe the menu.
    pub fn lines(rows: &[Row]) -> Vec<String> {
        let line = |row: &Row| match row {
            Row::Line(text) => format!("({text})"),
            Row::Separator => "-".to_owned(),
            Row::System(_, label) => (*label).to_owned(),
            Row::Item(item) => {
                let mark = if item.is_checked == Some(true) {
                    "✓ "
                } else {
                    ""
                };
                match item.is_enabled {
                    true => format!("{mark}{}", item.label),
                    false => format!("({mark}{})", item.label),
                }
            }
            Row::Menu(label, rows) => format!("{label}: {}", lines(rows).join(", ")),
        };
        rows.iter().map(line).collect()
    }

    #[test]
    fn every_action_is_found_by_its_id() {
        let start = Action::Start("qwen3.5".to_owned());
        assert_eq!(start.id(), "start qwen3.5");
        let fixed = Action::FIXED.into_iter().map(|(_, action)| action);
        for action in fixed.chain([start]) {
            assert_eq!(Action::from_id(&action.id()), Some(action));
        }
        // An item without an action, such as the ones of macOS
        assert_eq!(Action::from_id("17"), None);
        assert_eq!(Action::from_id(""), None);
    }

    #[test]
    fn only_the_part_that_differs_is_replaced() {
        let line = |text: &str| Row::Line(text.to_owned());
        let start = |key: &str| Row::item(key, Action::Start(key.to_owned()));
        let quit = Row::item("Quit", Action::Quit);
        let shown =
            |rows: &[Row]| -> Vec<(Row, ())> { rows.iter().map(|row| (row.clone(), ())).collect() };
        let before = shown(&[line("a"), Row::Separator, start("x"), quit.clone()]);
        let part = |rows: &[Row]| different_part(&before, rows);

        // Another text, or whether it can be clicked, changes no item.
        let other_text = [
            line("b"),
            Row::Separator,
            start("x").enabled(false),
            Row::item("Beenden", Action::Quit),
        ];
        assert_eq!(part(&other_text), (4, 0));
        // An item for another model is another one: a click must never mean something new.
        assert_eq!(
            part(&[line("a"), Row::Separator, start("y"), quit.clone()]),
            (2, 1)
        );
        assert_eq!(
            part(&[line("a"), line("b"), Row::Separator, start("x"), quit]),
            (1, 3)
        );
        assert_eq!(part(&[]), (0, 0));
    }

    thread_local! {
        static SHOWN: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    }

    /// Nothing is logged here, so it is the same as in the finished app.
    #[test]
    fn every_change_reaches_the_menu() {
        #[component]
        fn Page() -> Element {
            let mut number = use_signal(|| 1);
            let double = use_memo(move || number() * 2);
            use_shown(double, |value| {
                SHOWN.with_borrow_mut(|shown| shown.push(value));
            });
            use_future(move || async move {
                for next in [2, 3] {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    number.set(next);
                }
            });
            rsx! {}
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let mut dom = VirtualDom::new(Page);
        dom.rebuild_in_place();
        runtime.block_on(async {
            for _ in 0..40 {
                let _ = tokio::time::timeout(Duration::from_millis(5), dom.wait_for_work()).await;
                dom.render_immediate(&mut dioxus::core::NoOpMutations);
            }
        });
        assert_eq!(SHOWN.take(), [2, 4, 6]);
    }
}
