//! The icon in the menu bar: what is running at a glance, and a menu that starts and stops models
//! without the window. It has no state of its own.

use dioxus::desktop::muda::Menu;
use dioxus::desktop::trayicon::{Icon, TrayIcon, TrayIconBuilder};
use dioxus::prelude::{ReadableExt, debug};
use llm_core::i18n::Texts;

use crate::downloads::DownloadsState;
use crate::menu::{Action, Item, Row, Shown};
use crate::models::{ListState, ModelsState};
use crate::server::{Activity, End, Host, ServerState, View, Views};
use crate::state::AppState;
use crate::status::MemoryState;
use crate::tests_state::TestsState;

/// Next to the icon if something needs the user
const ATTENTION: &str = "!";

/// Width and height of a picture in pixels, for 18 points on a Retina screen
const SIZE: usize = 36;

/// The picture. The three are different without any color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Stopped,
    /// Something is starting or stopping.
    Working,
    Running,
}

impl Form {
    /// Red, green, blue and opacity of each pixel, drawn by `assets/menu-bar.py`. Part of the
    /// program like the CSS, so it is always there.
    fn pixels(self) -> &'static [u8; SIZE * SIZE * 4] {
        match self {
            Self::Stopped => include_bytes!("../assets/menu-bar-stopped.rgba"),
            Self::Working => include_bytes!("../assets/menu-bar-loading.rgba"),
            Self::Running => include_bytes!("../assets/menu-bar-running.rgba"),
        }
    }

    fn of(activity: Activity) -> Self {
        match activity {
            Activity::Running | Activity::Released | Activity::Silent => Self::Running,
            Activity::OpeningLmStudio
            | Activity::Loading
            | Activity::WarmingUp
            | Activity::Switching
            | Activity::Waiting
            | Activity::LateLoad
            | Activity::Stopping
            | Activity::Cancelling
            // launchd is about to start it again.
            | Activity::Crashed
            | Activity::Recovering => Self::Working,
            Activity::Checking
            | Activity::Unknown
            | Activity::Stopped
            | Activity::Failed
            | Activity::Ended
            | Activity::Other => Self::Stopped,
        }
    }
}

/// Everything about the icon
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    pub form: Form,
    /// Text next to the icon, mostly empty
    pub title: &'static str,
    pub tooltip: String,
    pub rows: Vec<Row>,
}

/// Whoever calls it while drawing or in a memo is called again when something changes.
pub fn describe(
    app: AppState,
    server: ServerState,
    models: ModelsState,
    memory: MemoryState,
    downloads: DownloadsState,
    tests: TestsState,
) -> Description {
    let texts = app.texts();
    let list = models.list.read();
    let views = server.views(&list.entries());
    let status = status_line(&views.main, texts, server.llama_port());

    let mut rows = vec![Row::Line(status.clone())];
    // What the sidebar of the window says too.
    rows.extend(views.rest.iter().filter_map(|view| {
        let name = view.name.as_deref().unwrap_or(texts.unknown);
        let program = view.program()?.name();
        Some(Row::Line((texts.also_loaded)(name, program)))
    }));
    let unclear = views.unclear.iter();
    rows.extend(unclear.map(|program| Row::Line((texts.maybe_loaded)(program.name()))));

    let is_full = memory.is_alarming() && matches!(views.main.end(), Some(End::Stop(_)));
    let calls = [
        (is_full, texts.show_full_memory),
        (server.consent.read().is_some(), texts.show_question),
        (server.problem.read().is_some(), texts.show_message),
    ];
    let calls = calls.into_iter().filter(|(is_there, _)| *is_there);
    // One item is enough: all of it is at the same place in the window, the most urgent first.
    let call = calls.map(|(_, label)| label).next();
    rows.extend(call.map(|label| Row::item(label, Action::Show)));
    let download = downloads.in_menu.read();
    let download = download.as_ref().map(|line| line.text(texts));
    rows.extend(download.map(|text| Row::item(text, Action::Downloads)));
    let test = tests.outside.read();
    let test = test.as_ref().map(|line| line.text(texts));
    rows.extend(test.map(|text| Row::item(text, Action::Test)));

    rows.push(Row::Separator);
    rows.extend(entries(
        &list,
        &views,
        texts,
        models.overview.read().is_some(),
    ));
    rows.push(Row::Separator);
    let (label, can_end) = match (views.main.end(), &views.main.name) {
        (Some(End::Stop(_)), Some(name)) => ((texts.stop_key)(name), true),
        (Some(End::Cancel), _) => (texts.cancel_start.to_owned(), true),
        (end, _) => (texts.stop.to_owned(), end.is_some()),
    };
    rows.push(Row::item(label, Action::End).enabled(can_end));
    rows.push(Row::Separator);
    rows.push(Row::item(texts.open_app, Action::Open));
    if views.stays().is_some() {
        rows.push(Row::item(texts.stop_and_quit, Action::StopAndQuit));
    }
    rows.push(Row::item(texts.menu_quit, Action::Quit));

    let mut tooltip = format!("{}\n{status}", crate::APP_NAME);
    if is_full {
        tooltip = format!(
            "{tooltip}\n{}",
            (texts.pressure_is)(texts.pressure_critical)
        );
    }
    Description {
        form: Form::of(views.main.activity),
        title: call.map_or("", |_| ATTENTION),
        tooltip,
        rows,
    }
}

impl Description {
    /// Which parts of this one are old, for the log
    pub fn differences(&self, new: &Self) -> Vec<String> {
        let mut parts = Vec::new();
        if self.form != new.form {
            parts.push(format!(
                "picture: {:?} instead of {:?}",
                self.form, new.form
            ));
        }
        if self.title != new.title {
            parts.push(format!(
                "title: {:?} instead of {:?}",
                self.title, new.title
            ));
        }
        if self.tooltip != new.tooltip {
            let (old, new) = (&self.tooltip, &new.tooltip);
            parts.push(format!("tooltip: {old:?} instead of {new:?}"));
        }
        for index in 0..self.rows.len().max(new.rows.len()) {
            let (old, new) = (self.rows.get(index), new.rows.get(index));
            if old != new {
                let row = |row: Option<&Row>| row.map_or("nothing".to_owned(), Row::describe);
                parts.push(format!("row {index}: {} instead of {}", row(old), row(new)));
            }
        }
        parts
    }
}

/// `Läuft: gemma in LM Studio`
fn status_line(view: &View, texts: &Texts, port: u16) -> String {
    let mut line = view.word(texts, port);
    if let Some((done, steps)) = view.steps {
        line = format!("{line} ({})", (texts.steps)(done, steps));
    }
    if let Some(name) = &view.name {
        line = format!("{line}: {name}");
        if let Some(program) = view.program() {
            line = format!("{line} {}", (texts.in_program)(program.name()));
        }
    }
    line
}

/// The models in the order of the list. `is_judged`: the app knows whether they are too big.
fn entries(list: &ListState, views: &Views, texts: &Texts, is_judged: bool) -> Vec<Row> {
    let ListState::Open(start_list) = list else {
        let is_reading = matches!(list, ListState::Reading);
        let text = if is_reading {
            texts.reading_list
        } else {
            texts.empty_list
        };
        return vec![Row::Line(text.to_owned())];
    };
    if start_list.entries.is_empty() {
        return vec![Row::Line(texts.empty_list.to_owned())];
    }
    let row = |configured: &llm_core::overview::Configured| {
        let entry = &configured.entry;
        let is_it = |view: &&View| view.entry.as_ref().is_some_and(|own| own.key == entry.key);
        let mut all = std::iter::once(&views.main).chain(&views.rest);
        // Not while the app starts or stops it: the line above says so, and the mark means "runs".
        let runs = all.find(is_it).is_some_and(|view| {
            !view.is_own && view.runs() && !matches!(view.host, Host::Ollama(_))
        });
        // Two entries of the same model only differ in the program.
        let name = match start_list.program_of(entry) {
            Some(program) => (texts.key_in_program)(&entry.key, program),
            None => entry.key.clone(),
        };
        let label = if configured.is_file_missing {
            format!("{name} ({})", texts.file_missing)
        } else {
            name
        };
        let can_start = is_judged && !configured.is_file_missing && views.can_start(entry);
        Row::Item(Item {
            label,
            action: Action::Start(entry.key.clone()),
            // A click on the one that runs does nothing, but gray would look as if it were off.
            is_enabled: can_start || runs,
            is_checked: Some(runs),
            keys: None,
        })
    };
    start_list.entries.iter().map(row).collect()
}

/// The real icon. Only on the main thread
pub struct MenuBarIcon {
    icon: TrayIcon,
    menu: Menu,
    shown: Shown,
    description: Description,
}

impl MenuBarIcon {
    pub fn new(description: Description) -> Result<Self, String> {
        let menu = Menu::new();
        let mut shown = Shown::default();
        shown
            .show(&menu, &description.rows)
            .map_err(|error| error.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_icon(picture(description.form)?)
            // macOS colors it itself, for a light and a dark menu bar.
            .with_icon_as_template(true)
            .with_title(description.title)
            .with_tooltip(&description.tooltip)
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(true)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            icon,
            menu,
            shown,
            description,
        })
    }

    /// What macOS has not got yet. Empty if everything is up to date
    pub fn missing(&self, description: &Description) -> Vec<String> {
        self.description.differences(description)
    }

    pub fn show(&mut self, description: Description) -> Result<(), String> {
        debug!("menu bar: {:?}", description.form);
        let text = |error: &dyn std::error::Error| error.to_string();
        if description.form != self.description.form {
            // Not `set_icon`, which forgets that it is a template.
            self.icon
                .set_icon_with_as_template(Some(picture(description.form)?), true)
                .map_err(|error| text(&error))?;
        }
        if description.title != self.description.title {
            // `None` would change nothing.
            self.icon.set_title(Some(description.title));
        }
        if description.tooltip != self.description.tooltip {
            self.icon
                .set_tooltip(Some(&description.tooltip))
                .map_err(|error| text(&error))?;
        }
        self.shown
            .show(&self.menu, &description.rows)
            .map_err(|error| text(&error))?;
        self.description = description;
        Ok(())
    }
}

fn picture(form: Form) -> Result<Icon, String> {
    let size = SIZE as u32;
    Icon::from_rgba(form.pixels().to_vec(), size, size).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_differ_without_color() {
        let forms = [Form::Stopped, Form::Working, Form::Running];
        for form in forms {
            assert!(picture(form).is_ok());
            // macOS ignores the colors of a template, so they must not carry any meaning.
            let (pixels, _) = form.pixels().as_chunks::<4>();
            assert!(pixels.iter().all(|pixel| pixel[..3] == [0, 0, 0]));
        }
        for (one, other) in [(0, 1), (0, 2), (1, 2)] {
            let both = forms[one].pixels().iter().zip(forms[other].pixels());
            let different = both.filter(|(a, b)| a.abs_diff(**b) > 128).count();
            // Of 24 x 24 pixels inside the chip
            assert!(different > 100, "{one} and {other}: {different}");
        }
    }
}
