//! What the window shows about deleting: the end of the details, the message above the list, and what
//! is left over below it.

use std::path::{Path, PathBuf};

use dioxus::prelude::*;
use llm_core::i18n::Texts;
use llm_core::model::Source;
use llm_core::paths::Paths;
use llm_core::registry::Runner;
use llm_core::removal::{
    Failure, Obstacle, OllamaProblem, Plan, Removed, Space, Target, UndoError, Why,
};
use llm_core::zsh_sync::{SyncError, Terminal};
use tokio::task::spawn_blocking;

use super::{Note, RemovalState, Stage, Work, groups};
use crate::downloads::DownloadsState;
use crate::models::actions;
use crate::models::details::succeeded;
use crate::models::state::ModelsState;
use crate::models::sync::{error_text, technical};
use crate::parts::{FileLine, FileList, is_small_file, scroll_to_top};
use crate::server::{Place, focus, focus_on};
use crate::state::{AppState, Screen};
use crate::status::Front;
use crate::tests_state::{TestsState, brief};

/// The last part of the details, far away from "Start". If the model has to stay, it says why.
#[component]
pub fn Delete(id: String) -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let removal = use_context::<RemovalState>();
    let downloads = use_context::<DownloadsState>();
    let mut screen = state.screen;
    // Compares files on the disk, so not again with every look at the server.
    let plan = use_memo(use_reactive!(
        |id| removal.outline(&Target::Model(id.clone()))
    ));
    let plan = plan.read();
    let Some(plan) = plan.as_ref() else {
        return rsx! {};
    };
    let mut obstacles = removal.obstacles_now(&id, downloads);
    let is_own_download = obstacles.contains(&Obstacle::Download);
    obstacles.extend(plan.obstacles.iter().cloned());

    rsx! {
        section { class: "part", aria_labelledby: "delete-title",
            h3 { id: "delete-title", {texts.delete} }
            Deletion {
                // The key makes sure that nothing of one model is left when showing another.
                key: "{id}",
                target: plan.target.clone(),
                name: plan.name.clone(),
                obstacles,
            }
            if is_own_download {
                div { class: "buttons",
                    button {
                        id: "cancel-own-download",
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| screen.set(Screen::Find),
                        {texts.show_download}
                    }
                }
            }
        }
    }
}

/// The button, and after a click the question or the reasons. `obstacles` are known without a click.
#[component]
fn Deletion(target: Target, name: String, obstacles: Vec<Obstacle>) -> Element {
    let texts = use_context::<AppState>().texts();
    let paths = use_context::<Paths>();
    let removal = use_context::<RemovalState>();
    // Belongs to this place, so an old question never comes back with the details.
    let mut number = use_signal(|| None::<u64>);
    let mut comes_back = use_signal(|| false);
    let mut place: Place = use_signal(|| None);
    use_drop(move || {
        if let Some(number) = *number.peek() {
            removal.leave(number);
        }
    });

    let stage = removal.stage(number());
    let work = removal.work.read();
    let is_deleting =
        matches!(&*work, Some(Work::Deleting { target: other, .. }) if *other == target);
    let is_checking = stage == Some(Stage::Checking);
    let reason = |obstacle: &Obstacle| {
        let file = match obstacle {
            Obstacle::NamedBy { file, .. } => paths.short(file),
            _ => String::new(),
        };
        (texts.obstacle)(obstacle, &name, &file)
    };
    let (is_changed, reasons) = match &stage {
        Some(Stage::Refused { plan, is_changed }) => {
            (*is_changed, plan.obstacles.iter().map(reason).collect())
        }
        _ => (false, obstacles.iter().map(reason).collect::<Vec<_>>()),
    };
    // Not `disabled`: the keyboard focus would be lost.
    let is_blocked = work.is_some() || is_checking;
    let asks = match stage {
        Some(Stage::Asks { plan, is_changed }) => Some((plan, is_changed)),
        _ => None,
    };
    let is_asking = asks.is_some();

    rsx! {
        // Gets the keyboard focus when the question disappears.
        div {
            class: "deletion",
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            // Always present, so screen readers announce what appears later.
            div { role: "status", class: "report",
                if is_deleting {
                    p { {(texts.deleting)(&name)} }
                } else if is_checking {
                    p { class: "hint", {texts.delete_checking} }
                } else if !is_asking && !reasons.is_empty() {
                    p { {if is_changed { texts.why_changed } else { texts.cannot_delete }} }
                    ul { class: "reasons",
                        for reason in reasons {
                            li { {reason} }
                        }
                    }
                } else if !is_asking && work.is_some() {
                    p { class: "hint", {texts.delete_is_first} }
                }
            }
            if let Some((plan, is_changed)) = asks {
                Question {
                    plan,
                    is_changed,
                    onanswer: move |is_yes| {
                        if is_yes {
                            focus(place);
                            removal.agree();
                        } else {
                            comes_back.set(true);
                            removal.say_no();
                        }
                    },
                }
            } else if obstacles.is_empty() && !is_deleting {
                div { class: "buttons",
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        aria_label: (texts.delete_name)(&name),
                        aria_disabled: if is_blocked { "true" },
                        onmounted: move |event| {
                            if *comes_back.peek() {
                                comes_back.set(false);
                                focus_on(event.data());
                            }
                        },
                        onclick: move |_| {
                            if !is_blocked {
                                number.set(Some(removal.ask(target.clone(), name.clone())));
                            }
                        },
                        {texts.delete_ask}
                    }
                }
            }
        }
    }
}

/// Everything that the user agrees to. The safe answer has the keyboard focus.
#[component]
fn Question(plan: Plan, is_changed: bool, onanswer: EventHandler<bool>) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let tests = use_context::<TestsState>();

    let size = language.size(plan.size_bytes());
    let keys: Vec<String> = plan.entries.iter().map(|entry| entry.key.clone()).collect();
    // The terminal commands only know the models of llama-server.
    let started = plan.entries.iter();
    let started = started.filter(|entry| matches!(entry.runner, Runner::LlamaCpp { .. }));
    let commands: Vec<String> = started
        .map(|entry| format!("llm-start {}", entry.key))
        .collect();
    let mut needed_by: Vec<String> = Vec::new();
    for name in plan.stays.iter().flat_map(|file| &file.needed_by) {
        if !needed_by.contains(name) {
            needed_by.push(name.clone());
        }
    }
    let staying = plan.stays.iter().map(|file| file.size_bytes).sum();
    let tested = {
        let overview = models.overview.read();
        let model = match &plan.target {
            Target::Model(id) => overview.as_ref().and_then(|overview| overview.model(id)),
            Target::Files(_) => None,
        };
        let results = tests.results.read();
        model.and_then(|model| Some(brief(results.of(model).next()?, language)))
    };
    let line = |path: &Path, size_bytes: u64| FileLine {
        name: path.file_name().map_or_else(
            || paths.short(path),
            |name| name.to_string_lossy().into_owned(),
        ),
        path: paths.short(path),
        size: language.size(size_bytes),
        notes: Vec::new(),
    };
    let is_small = |bytes| is_small_file(bytes, plan.size_bytes());
    let (small, big): (Vec<_>, Vec<_>) = plan.files.iter().partition(|f| is_small(f.size_bytes));
    let small_bytes = small.iter().map(|file| file.size_bytes).sum();
    let lines = |files: &[&llm_core::removal::PlannedFile]| {
        let files = files.iter();
        files
            .map(|file| line(&file.path, file.size_bytes))
            .collect::<Vec<_>>()
    };

    rsx! {
        div {
            class: "question",
            role: "group",
            aria_labelledby: "delete-question",
            aria_describedby: "delete-about",
            onkeydown: move |event| {
                if event.key() == Key::Escape {
                    // Would also close the details.
                    event.stop_propagation();
                    onanswer.call(false);
                }
            },
            onmounted: move |event| scroll_to_top(event.data()),
            if is_changed {
                p { {texts.changed_since} }
            }
            p { id: "delete-question",
                strong { {(texts.delete_question)(&plan.name, &size)} }
            }
            div { id: "delete-about", class: "about-deletion",
                if plan.is_final() {
                    p { class: "warning", {texts.gone_for_good} }
                    p { {texts.load_again} " " code { "ollama pull {plan.name}" } }
                } else {
                    p { {(texts.into_trash)(plan.files.len())} }
                }
                if !keys.is_empty() {
                    p {
                        {(texts.entries_go)(&keys)}
                        if !commands.is_empty() {
                            " "
                            {(texts.commands_stop)(&commands)}
                        }
                    }
                }
                if !plan.stays.is_empty() {
                    p { {(texts.files_stay)(plan.stays.len(), &language.size(staying), &needed_by)} }
                }
                if let Some(tested) = tested {
                    p { {(texts.was_tested)(&tested)} }
                }
            }
            details {
                summary { tabindex: "0", {(texts.files_that_go)(plan.files.len(), &size)} }
                FileList { big: lines(&big), small: lines(&small), small_bytes }
            }
            div { class: "buttons",
                button {
                    id: "keep",
                    r#type: "button",
                    class: "button primary",
                    tabindex: "0",
                    aria_describedby: "delete-question delete-about",
                    onmounted: move |event| focus_on(event.data()),
                    onclick: move |_| onanswer.call(false),
                    {texts.cancel}
                }
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    onclick: move |_| onanswer.call(true),
                    {if plan.is_final() { texts.delete_for_good } else { texts.move_to_trash }}
                }
            }
        }
    }
}

/// What has become of the last deletion, above the list of models
#[component]
pub fn RemovalNotice() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let removal = use_context::<RemovalState>();
    let mut place = removal.place;
    let mut shown = removal.note;
    let work = removal.work.read();
    let note = shown.read();
    let note = note
        .as_ref()
        .filter(|_| Front::now() == Some(Front::Removal))
        .map(|note| Message::new(note, language, &paths));
    let has_undo = removal.last.read().is_some();
    let first_place = {
        let last = removal.last.read();
        last.as_ref()
            .and_then(|last| last.undo.places().next().map(Path::to_owned))
    };

    rsx! {
        // Gets the keyboard focus when a button in it disappears. Always present, so screen readers
        // announce a message that appears later.
        div {
            role: "status",
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            if let Some(Work::BringingBack(name)) = &*work {
                div { class: "notice info", p { {(texts.coming_back)(name)} } }
            }
            if let Some(message) = note {
                div { class: if message.is_good { "notice info sync" } else { "notice sync" },
                    div { class: "problem",
                        p {
                            strong { {message.title} }
                            for line in message.lines {
                                " "
                                {line}
                            }
                        }
                        if !message.stuck.is_empty() {
                            p { {texts.stuck_in_trash} }
                            ul {
                                for path in message.stuck {
                                    li { {path} }
                                }
                            }
                        }
                        if let Some(detail) = message.technical {
                            details {
                                summary { tabindex: "0", {texts.technical_details} }
                                p { class: "technical", lang: "en", {detail} }
                            }
                        }
                    }
                    div { class: "buttons",
                        if message.offers_undo && has_undo {
                            TakeBack {}
                            if let Some(path) = first_place.filter(|_| message.is_in_trash) {
                                ShowTrash { path }
                            }
                        }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                focus(place);
                                shown.set(None);
                            },
                            {texts.close}
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn TakeBack() -> Element {
    let texts = use_context::<AppState>().texts();
    let removal = use_context::<RemovalState>();
    let is_blocked = removal.is_busy();
    rsx! {
        button {
            r#type: "button",
            class: "button",
            tabindex: "0",
            aria_disabled: if is_blocked { "true" },
            onclick: move |_| {
                if !is_blocked {
                    focus(removal.place);
                    removal.undo();
                }
            },
            {texts.take_back}
        }
    }
}

/// Opens the Finder with the first deleted file.
#[component]
fn ShowTrash(path: PathBuf) -> Element {
    let texts = use_context::<AppState>().texts();
    let mut has_failed = use_signal(|| false);
    rsx! {
        button {
            r#type: "button",
            class: "button",
            tabindex: "0",
            onclick: move |_| {
                let path = path.clone();
                async move {
                    has_failed.set(false);
                    let shown = spawn_blocking(move || actions::show_in_finder(&path)).await;
                    has_failed.set(!succeeded("show the Trash", shown));
                }
            },
            {texts.show_trash}
        }
        if has_failed() {
            p { {texts.trash_not_shown} }
        }
    }
}

/// A [`Note`] in words
struct Message {
    is_good: bool,
    title: String,
    lines: Vec<String>,
    /// Files that are still in the Trash, although they should be back
    stuck: Vec<String>,
    /// What a program or macOS has said
    technical: Option<String>,
    offers_undo: bool,
    is_in_trash: bool,
}

impl Message {
    fn new(note: &Note, language: llm_core::i18n::Language, paths: &Paths) -> Self {
        let texts = language.texts();
        let good = |title: String, lines: Vec<String>| Self {
            is_good: true,
            title,
            lines,
            stuck: Vec::new(),
            technical: None,
            offers_undo: false,
            is_in_trash: true,
        };
        match note {
            Note::Deleted(removed) => {
                let title = (texts.deleted)(&removed.plan.name);
                let lines = vec![match removed.space {
                    Space::InTrash(bytes) => (texts.in_trash)(&language.size(bytes)),
                    Space::Freed(bytes) => (texts.freed)(&language.size(bytes)),
                }];
                Self {
                    offers_undo: true,
                    ..good(title, lines)
                }
                .with_list(removed, texts, paths)
            }
            Note::NotDeleted { name, failure } => {
                let title = (texts.not_deleted)(name);
                match failure {
                    None => Self {
                        is_good: false,
                        ..good(title, vec![texts.why_changed.to_owned()])
                    },
                    Some(failure) => Self::of_failure(title, failure, texts, paths),
                }
            }
            Note::NothingLeft(name) => good((texts.nothing_left)(name), Vec::new()),
            Note::CameBack { name, terminal } => good((texts.came_back)(name), Vec::new())
                .with_terminal(terminal.as_ref(), texts, paths),
            Note::NotBack { name, error } => {
                let mut message = Self {
                    is_good: false,
                    offers_undo: true,
                    ..good((texts.not_back)(name), Vec::new())
                };
                let reason = match error {
                    UndoError::Busy => texts.why_busy.to_owned(),
                    UndoError::Gone => texts.why_not_in_trash.to_owned(),
                    UndoError::Taken(path) => (texts.why_place_taken)(&paths.short(path)),
                    UndoError::KeyTaken(key) => (texts.why_key_taken)(key),
                    UndoError::List(error) => {
                        message.title = (texts.entries_not_back)(name);
                        message.technical = technical(error);
                        message.is_in_trash = false;
                        error_text(error, texts, paths)
                    }
                    UndoError::Files {
                        message: text,
                        stuck,
                    } => {
                        message.technical = Some(text.clone());
                        message.stuck = stuck.iter().map(|path| paths.short(path)).collect();
                        texts.why_system.to_owned()
                    }
                };
                message.lines.push(reason);
                message
            }
            Note::EntryRemoved { key, terminal } => good((texts.entry_removed)(key), Vec::new())
                .with_terminal(Some(terminal), texts, paths),
            Note::EntryStays { key, error } => Self {
                is_good: false,
                technical: technical(error),
                ..good(
                    (texts.entry_stays)(key),
                    vec![error_text(error, texts, paths)],
                )
            },
        }
    }

    fn of_failure(title: String, failure: &Failure, texts: &Texts, paths: &Paths) -> Self {
        let (reason, technical) = failure_text(&failure.why, texts, paths);
        let stuck: Vec<String> = failure.stuck.iter().map(|path| paths.short(path)).collect();
        let mut lines = vec![reason];
        if stuck.is_empty() {
            lines.push(texts.nothing_changed.to_owned());
        }
        Self {
            is_good: false,
            title,
            lines,
            stuck,
            technical,
            offers_undo: false,
            is_in_trash: true,
        }
    }

    /// What has become of the entries
    fn with_list(self, removed: &Removed, texts: &Texts, paths: &Paths) -> Self {
        match &removed.list_problem {
            None => self.with_terminal(removed.terminal.as_ref(), texts, paths),
            Some(error) => self.with_problem(texts.entries_left, error, texts, paths),
        }
    }

    fn with_terminal(mut self, terminal: Option<&Terminal>, texts: &Texts, paths: &Paths) -> Self {
        match terminal {
            None | Some(Terminal::Written | Terminal::NotConcerned) => self,
            Some(Terminal::NotOurs) => {
                self.lines.push(texts.saved_in_app_only.to_owned());
                self
            }
            Some(Terminal::Failed(error)) => {
                self.with_problem(texts.saved_not_written, error, texts, paths)
            }
        }
    }

    fn with_problem(mut self, text: &str, error: &SyncError, texts: &Texts, paths: &Paths) -> Self {
        self.is_good = false;
        self.lines.push(text.to_owned());
        self.lines.push(error_text(error, texts, paths));
        self.technical = technical(error);
        self
    }
}

/// Why nothing was deleted, and what a program has said about it
fn failure_text(why: &Why, texts: &Texts, paths: &Paths) -> (String, Option<String>) {
    let (text, detail) = match why {
        Why::Busy => (texts.why_busy, None),
        Why::SymbolicLink(path) => {
            return ((texts.why_not_followed)(&paths.short(path)), None);
        }
        Why::Trash(message) => (texts.why_no_trash, Some(message.clone())),
        Why::List(error) => return (error_text(error, texts, paths), technical(error)),
        Why::Ollama(problem) => match problem {
            OllamaProblem::NotStarted(log) => (texts.why_ollama_not_started, Some(log.clone())),
            OllamaProblem::Refused(message) => (texts.why_ollama_refused, Some(message.clone())),
            OllamaProblem::Silent => (texts.why_ollama_silent, None),
            OllamaProblem::StillThere => (texts.why_ollama_still_there, None),
        },
        Why::System(message) => (texts.why_system, Some(message.clone())),
    };
    let detail = detail.filter(|detail| !detail.trim().is_empty());
    (text.to_owned(), detail)
}

/// The way back after the message was closed. It only ends with the next deletion.
#[component]
pub fn LastDeleted() -> Element {
    let texts = use_context::<AppState>().texts();
    let removal = use_context::<RemovalState>();
    let last = removal.last.read();
    let Some(last) = last.as_ref().filter(|_| !removal.has_note()) else {
        return rsx! {};
    };
    rsx! {
        div { class: "leftover",
            p { {(texts.last_deleted)(&last.name)} }
            div { class: "buttons",
                TakeBack {}
                if let Some(path) = last.undo.places().next() {
                    ShowTrash { path: path.to_owned() }
                }
            }
        }
    }
}

/// The files that belong to no model, by their folders
#[component]
pub fn Unassigned() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let overview = models.overview.read();
    let Some(overview) = overview.as_ref() else {
        return rsx! {};
    };
    let files = overview.scan.unassigned.iter();
    let (of_ollama, others): (Vec<_>, Vec<_>) = files
        .map(|file| (file.path.clone(), file.size_bytes))
        .partition(|(path, _)| path.starts_with(&paths.ollama_models));
    let lines = |files: &[(PathBuf, u64)]| {
        rsx! {
            ul {
                for (path, size_bytes) in files.iter() {
                    li { {paths.short(path)} " · " {language.size(*size_bytes)} }
                }
            }
        }
    };

    rsx! {
        for group in groups(&others, &paths.lmstudio_models) {
            div { key: "{group[0].0.display()}", class: "leftover",
                {lines(&group)}
                Deletion {
                    target: Target::Files(group.iter().map(|(path, _)| path.clone()).collect()),
                    name: name_of(&group),
                    obstacles: Vec::new(),
                }
            }
        }
        if !of_ollama.is_empty() {
            div { class: "leftover",
                {lines(&of_ollama)}
                p { {(texts.obstacle)(&Obstacle::LeftToOllama, Source::Ollama.name(), "")} }
            }
        }
    }
}

/// The same as in the plan: the file, or the folder of several ones
fn name_of(group: &[(PathBuf, u64)]) -> String {
    let path = match group {
        [(only, _)] => Some(only.as_path()),
        _ => group.first().and_then(|(path, _)| path.parent()),
    };
    let name = path.and_then(Path::file_name).unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Entries of the model list whose file is gone. Without a model, there are no details to remove them.
#[component]
pub fn EntriesWithoutFile() -> Element {
    let texts = use_context::<AppState>().texts();
    let removal = use_context::<RemovalState>();
    let mut asked = use_signal(|| None::<String>);
    let mut returns_to = use_signal(|| None::<String>);
    let entries = removal.without_file();
    if entries.is_empty() {
        return rsx! {};
    }
    let keys: Vec<&str> = entries
        .iter()
        .map(|(entry, _)| entry.key.as_str())
        .collect();
    let mut no = move |key: &str| {
        returns_to.set(Some(key.to_owned()));
        asked.set(None);
    };
    let is_blocked = removal.is_busy();

    rsx! {
        p { {(texts.entries_without_file)(&keys.join(", "))} }
        for (entry, stays) in entries {
            div { key: "{entry.key}", class: "leftover",
                if stays {
                    p { code { {entry.key.clone()} } " · " {texts.why_default_stays} }
                } else if asked().as_ref() == Some(&entry.key) {
                    div {
                        class: "question",
                        role: "group",
                        aria_labelledby: "remove-entry",
                        onkeydown: {
                            let key = entry.key.clone();
                            move |event: KeyboardEvent| {
                                if event.key() == Key::Escape {
                                    event.stop_propagation();
                                    no(&key);
                                }
                            }
                        },
                        p { id: "remove-entry", {(texts.remove_without_file)(&entry.key)} }
                        div { class: "buttons",
                            button {
                                r#type: "button",
                                class: "button primary",
                                tabindex: "0",
                                aria_describedby: "remove-entry",
                                onmounted: move |event| focus_on(event.data()),
                                onclick: {
                                    let key = entry.key.clone();
                                    move |_| no(&key)
                                },
                                {texts.cancel}
                            }
                            button {
                                r#type: "button",
                                class: "button",
                                tabindex: "0",
                                onclick: move |_| {
                                    asked.set(None);
                                    // The entry disappears, and the message about it appears there.
                                    focus(removal.place);
                                    removal.remove_entry(entry.clone());
                                },
                                {texts.remove_yes}
                            }
                        }
                    }
                } else {
                    div { class: "buttons",
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            aria_label: (texts.remove_key)(&entry.key),
                            aria_disabled: if is_blocked { "true" },
                            onmounted: {
                                let key = entry.key.clone();
                                move |event: MountedEvent| {
                                    if returns_to.peek().as_ref() == Some(&key) {
                                        returns_to.set(None);
                                        focus_on(event.data());
                                    }
                                }
                            },
                            onclick: {
                                let key = entry.key.clone();
                                move |_| {
                                    if !is_blocked {
                                        asked.set(Some(key.clone()));
                                    }
                                }
                            },
                            {texts.remove}
                        }
                        code { {entry.key.clone()} }
                    }
                }
            }
        }
    }
}
