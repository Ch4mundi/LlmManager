//! The two model lists: the one of the app and `llm-models.zsh` of the terminal commands. Shows
//! where they differ and asks before the zsh file is replaced.

use std::path::PathBuf;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::i18n::{Language, Texts};
use llm_core::import_zsh::Notice;
use llm_core::paths::Paths;
use llm_core::registry::EditError;
use llm_core::zsh_sync::{self, Difference, Field, Fingerprint, Look, State, SyncError};
use tokio::task::spawn_blocking;

use super::state::ModelsState;
use crate::server::{Place, focus, focus_on};
use crate::state::AppState;
use crate::status::Front;

/// Which of the two lists wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// The list of the app
    Write,
    /// The zsh file
    Adopt,
}

#[derive(Clone, Copy)]
pub struct SyncState {
    /// `None` as long as nobody has looked
    pub look: Signal<Option<Look>>,
    /// Of the files that were read for `look`
    pub(super) fingerprint: Signal<Option<Fingerprint>>,
    /// Needs a yes.
    pub question: Signal<Option<Choice>>,
    is_working: Signal<bool>,
    /// Path of the backup, if there is one, or why nothing was written
    pub outcome: Signal<Option<Result<Option<PathBuf>, SyncError>>>,
    /// The user does not want to decide this now.
    later: Signal<Option<Look>>,
}

impl SyncState {
    pub(super) fn new() -> Self {
        Self {
            look: Signal::new(None),
            fingerprint: Signal::new(None),
            question: Signal::new(None),
            is_working: Signal::new(false),
            outcome: Signal::new(None),
            later: Signal::new(None),
        }
    }

    pub(super) fn show(mut self, look: Result<Look, SyncError>) {
        let look = match look {
            Ok(look) => {
                info!("llm-models.zsh: {look}");
                Some(look)
            }
            // Mostly a problem with the list of the app, and that has a message of its own.
            Err(error) => {
                error!("llm-models.zsh: {error}");
                None
            }
        };
        if *self.look.peek() == look {
            return;
        }
        // The question was about another state, and maybe the message too.
        self.question.set(None);
        let is_same = look.as_ref().is_some_and(|look| look.state == State::Same);
        let is_old = |outcome: &Result<_, _>| outcome.is_ok() != is_same;
        if self.outcome.peek().as_ref().is_some_and(is_old) {
            self.outcome.set(None);
        }
        self.look.set(look);
    }
}

/// The user has said yes, or there is nothing that could be lost.
fn carry_out(models: ModelsState, paths: Paths, choice: Choice) {
    let mut sync = models.sync;
    let look = sync.look.peek().clone();
    let Some(look) = look.filter(|_| !*sync.is_working.peek()) else {
        return;
    };
    sync.is_working.set(true);
    sync.outcome.set(None);
    // Not `spawn`: the task would end together with the notice.
    spawn_forever(async move {
        info!("llm-models.zsh: {choice:?}");
        let work = paths.clone();
        let done = spawn_blocking(move || match choice {
            Choice::Write => zsh_sync::write(&work, &look),
            Choice::Adopt => zsh_sync::adopt(&work, &look),
        });
        let done = done
            .await
            .unwrap_or_else(|error| Err(SyncError::List(error.to_string())));
        match &done {
            Ok(backup) => info!("llm-models.zsh written, backup: {}", backup.is_some()),
            Err(error) => error!("llm-models.zsh not written: {error}"),
        }
        models.reload_list(paths).await;
        sync.question.set(None);
        sync.outcome.set(Some(done));
        sync.is_working.set(false);
    });
}

/// Above the list of models. Out of the way while an entry is edited.
#[component]
pub fn SyncNotice() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let sync = models.sync;
    let mut question = sync.question;
    let mut later = sync.later;
    let mut outcome = sync.outcome;
    let mut place: Place = use_signal(|| None);

    let asked = question();
    // One message at a time, but never in the middle of the own question.
    let has_to_wait = asked.is_none() && Front::now().is_some();
    let is_away = models.editing.is_open() || has_to_wait;
    let look = sync.look.read();
    let is_later = later.read().as_ref() == look.as_ref();
    let look = look
        .as_ref()
        .filter(|look| look.state != State::Same && !is_later && !is_away);

    rsx! {
        // Gets the keyboard focus when a button disappears.
        div { tabindex: "-1", onmounted: move |event| place.set(Some(event.data())),
            div { role: "status",
                match outcome.read().as_ref().filter(|_| !is_away) {
                    Some(Ok(backup)) => rsx! {
                        div { class: "notice info",
                            div {
                                p { {texts.zsh_written} }
                                if let Some(backup) = backup {
                                    p { class: "hint", {(texts.backup_is_at)(&paths.short(backup))} }
                                }
                            }
                            button {
                                r#type: "button",
                                class: "button",
                                tabindex: "0",
                                onclick: move |_| {
                                    focus(place);
                                    outcome.set(None);
                                },
                                {texts.close}
                            }
                        }
                    },
                    Some(Err(error)) => rsx! {
                        div { class: "notice",
                            div { class: "problem",
                                p {
                                    strong { {texts.zsh_not_written} }
                                    " "
                                    {error_text(error, texts, &paths)}
                                }
                                if let Some(detail) = technical(error) {
                                    details {
                                        summary { tabindex: "0", {texts.technical_details} }
                                        p { class: "technical", lang: "en", {detail} }
                                    }
                                }
                            }
                            button {
                                r#type: "button",
                                class: "button",
                                tabindex: "0",
                                onclick: move |_| {
                                    focus(place);
                                    outcome.set(None);
                                },
                                {texts.close}
                            }
                        }
                    },
                    None => rsx! {},
                }
                if let Some(look) = look.filter(|_| asked.is_none()) {
                    Situation { look: look.clone(), place }
                }
            }
            if let (Some(look), Some(choice)) = (look, asked) {
                div {
                    class: "notice question",
                    role: "group",
                    aria_labelledby: "sync-question",
                    tabindex: "-1",
                    onkeydown: move |event| {
                        if event.key() == Key::Escape {
                            focus(place);
                            question.set(None);
                        }
                    },
                    // VoiceOver reads the question when it gets the focus.
                    onmounted: move |event| focus_on(event.data()),
                    div { id: "sync-question",
                        for line in explanation(look, choice, texts) {
                            p { {line} }
                        }
                    }
                    if !look.lost.is_empty() {
                        details {
                            summary { tabindex: "0", {(texts.lost_lines)(look.lost.len())} }
                            pre { class: "technical log", tabindex: "0", {look.lost.join("\n")} }
                        }
                    }
                    if !look.differences.is_empty() {
                        Differences { differences: look.differences.clone(), language }
                    }
                    div { class: "buttons",
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                focus(place);
                                question.set(None);
                            },
                            {texts.cancel}
                        }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            disabled: (sync.is_working)(),
                            onclick: {
                                let paths = paths.clone();
                                move |_| {
                                    focus(place);
                                    later.set(None);
                                    carry_out(models, paths.clone(), choice);
                                }
                            },
                            match (choice, &look.state) {
                                (Choice::Adopt, _) => texts.adopt,
                                (Choice::Write, State::Missing) => texts.create,
                                (Choice::Write, _) => texts.replace,
                            }
                        }
                    }
                }
            }
        }
    }
}

/// What is the matter, and what the user can do about it.
#[component]
fn Situation(look: Look, place: Place) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let sync = models.sync;
    let mut question = sync.question;
    let mut later = sync.later;
    let mut outcome = sync.outcome;

    let is_same = look.differences.is_empty();
    let text = match (&look.state, is_same) {
        (State::Same, _) => return rsx! {},
        (State::NotTakenOver, true) => texts.zsh_not_taken_over_same,
        (State::NotTakenOver, false) => texts.zsh_not_taken_over,
        (State::ChangedOutside, true) => texts.zsh_changed_outside_same,
        (State::ChangedOutside, false) => texts.zsh_changed_outside,
        (State::Behind, _) => texts.zsh_behind,
        (State::Missing, _) => texts.zsh_missing,
        (State::Unreadable(_), _) => texts.zsh_unreadable,
    };
    let write = match look.state {
        State::Missing => texts.create_zsh_list,
        State::Behind => texts.try_again,
        State::NotTakenOver if is_same => texts.take_over,
        _ => texts.use_app_list,
    };
    // It is the app's own file, and the user has already agreed to that.
    let needs_question = look.state != State::Behind;
    let can_adopt = look.can_adopt() && !is_same && needs_question;
    // Nothing is wrong as long as the values are the same.
    let is_calm = is_same && matches!(look.state, State::NotTakenOver | State::ChangedOutside);
    let mut ask = move |choice| {
        outcome.set(None);
        question.set(Some(choice));
    };

    rsx! {
        div { class: if is_calm { "notice info sync" } else { "notice sync" },
            div { class: "problem",
                p { {text} }
                if let State::Unreadable(reason) = &look.state {
                    details {
                        summary { tabindex: "0", {texts.technical_details} }
                        p { class: "technical", lang: "en", {reason.clone()} }
                    }
                }
                if !is_same {
                    Differences { differences: look.differences.clone(), language }
                }
            }
            div { class: "buttons",
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    disabled: (sync.is_working)(),
                    onclick: move |_| {
                        if needs_question {
                            ask(Choice::Write);
                        } else {
                            focus(place);
                            carry_out(models, paths.clone(), Choice::Write);
                        }
                    },
                    {write}
                }
                if can_adopt {
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| ask(Choice::Adopt),
                        {texts.use_zsh_list}
                    }
                }
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    onclick: move |_| {
                        focus(place);
                        later.set(sync.look.peek().clone());
                    },
                    {texts.later}
                }
            }
        }
    }
}

#[component]
fn Differences(differences: Vec<Difference>, language: Language) -> Element {
    let texts = language.texts();
    let paths = use_context::<Paths>();

    rsx! {
        details {
            summary { tabindex: "0", {(texts.differences)(differences.len())} }
            ul { class: "differences",
                for difference in &differences {
                    li { {difference_text(difference, language, &paths)} }
                }
            }
        }
    }
}

/// What a yes means, before the user gives it
fn explanation(look: &Look, choice: Choice, texts: &Texts) -> Vec<String> {
    let mut lines = Vec::new();
    match (choice, &look.state) {
        (Choice::Adopt, _) => {
            lines.push(texts.adopt_question.to_owned());
            let only_in_app = look.differences.iter().filter_map(|difference| {
                let Difference::OnlyInApp(key) = difference else {
                    return None;
                };
                Some(key.as_str())
            });
            let gone: Vec<&str> = only_in_app.collect();
            if !gone.is_empty() {
                lines.push((texts.adopt_removes)(&gone.join(", ")));
            }
        }
        (Choice::Write, State::Missing) => lines.push(texts.create_question.to_owned()),
        (Choice::Write, _) => lines.push(texts.replace_question.to_owned()),
    }
    let mut effect = texts.app_writes_from_now_on.to_owned();
    if look.state != State::Missing {
        let backup = match choice {
            Choice::Adopt => texts.backup_if_changed,
            Choice::Write => texts.backup_hint,
        };
        effect = format!("{backup} {effect}");
    }
    lines.push(effect);
    lines
}

fn difference_text(difference: &Difference, language: Language, paths: &Paths) -> String {
    let texts = language.texts();
    let or_empty = |value: &str| match value {
        "" => texts.empty.to_owned(),
        value => value.to_owned(),
    };
    match difference {
        Difference::OnlyInApp(key) => (texts.only_in_app)(key),
        Difference::OnlyInTerminal(key) => (texts.only_in_zsh)(key),
        Difference::Value {
            key,
            field,
            app,
            terminal,
        } => {
            let name = match field {
                Field::File => texts.model_file,
                Field::Alias => texts.alias,
                Field::Context => texts.context,
                Field::Flags => texts.extra_flags,
                Field::Description => texts.description,
            };
            (texts.value_differs)(key, name, &or_empty(app), &or_empty(terminal))
        }
        Difference::Order { app, terminal } => {
            (texts.order_differs)(&app.join(", "), &terminal.join(", "))
        }
        Difference::Default { app, terminal } => {
            let name = |key: &Option<String>| or_empty(key.as_deref().unwrap_or_default());
            (texts.default_differs)(&name(app), &name(terminal))
        }
        Difference::Notice(Notice::NoEntry(key)) => (texts.in_order_without_entry)(key),
        Difference::Notice(Notice::NotInOrder(key)) => (texts.entry_not_in_order)(key),
        Difference::Notice(Notice::UnknownDefault(key)) => (texts.default_differs)(texts.none, key),
        Difference::Notice(Notice::OtherStateFile(path)) => {
            (texts.notice_state_file)(&paths.short(path))
        }
    }
}

/// Why a list was not changed, and what helps
pub fn error_text(error: &SyncError, texts: &Texts, paths: &Paths) -> String {
    match error {
        SyncError::List(_) => texts.why_list_problem,
        SyncError::Edit(EditError::ChangedMeanwhile) => texts.why_entry_changed,
        SyncError::Edit(EditError::KeyTaken(key)) => return (texts.key_taken)(key),
        SyncError::Edit(EditError::IsDefault(_)) => texts.why_default_stays,
        SyncError::ChangedMeanwhile => texts.why_changed_meanwhile,
        SyncError::Busy => texts.why_busy,
        SyncError::Runs(_) => texts.why_running_stays,
        SyncError::SymbolicLink(path) => return (texts.why_symbolic_link)(&paths.short(path)),
        SyncError::Write { path, .. } => return (texts.why_not_writable)(&paths.short(path)),
        SyncError::Check(_) => texts.why_check_failed,
        SyncError::Unreadable(_) => texts.why_list_unreadable,
        SyncError::Selected { .. } => texts.why_not_selected,
        SyncError::OnlyApp(error) => {
            let reason = error_text(error, texts, paths);
            return format!("{reason} {}", texts.only_app_changed);
        }
    }
    .to_owned()
}

/// What a program has said, always in English
pub fn technical(error: &SyncError) -> Option<String> {
    match error {
        SyncError::List(message)
        | SyncError::Write { message, .. }
        | SyncError::Check(message)
        | SyncError::Unreadable(message)
        | SyncError::Selected { message, .. } => Some(message.clone()),
        SyncError::OnlyApp(error) => technical(error),
        _ => None,
    }
}
