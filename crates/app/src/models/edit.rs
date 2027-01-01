//! The form for the settings of a model, and everything else that changes its entry in the list.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::draft::{Checked, Draft, Input, Wrong};
use llm_core::flags::{FlagError, FlagWarning, KnownFlags, Server, WhyRefused, WhyUnusual};
use llm_core::i18n::{Language, Texts};
use llm_core::memory::{Setup, default_context};
use llm_core::model::{Format, Model, Source, Status};
use llm_core::overview::Configured;
use llm_core::paths::Paths;
use llm_core::registry::{Edit, Entry, Runner};
use llm_core::zsh_sync::{Saved, SyncError, Terminal};
use tokio::task::spawn_blocking;

use super::state::{ListState, ModelsState};
use super::sync::{error_text, technical};
use crate::parts::Answer;
use crate::server::{Place, ServerState, focus_on};
use crate::state::{AppState, signal};

/// An open form
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// Another one for every form that is opened, so it never shows the fields of the one before
    pub number: u64,
    /// Id of the model that the entry starts
    pub model: String,
    /// `false`: the entry is not in the list yet.
    is_known: bool,
    /// The entry as it was when the form was opened, or the suggestion for a new one
    former: Entry,
    first: Draft,
    pub draft: Draft,
    /// Gets the keyboard focus when the form appears, later the field that was changed last
    focus: Input,
    /// After a click on "Save", the fields that nobody has touched show their errors too.
    is_attempted: bool,
    pub step: Step,
    pub error: Option<SyncError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Editing,
    /// Whether the changes may be thrown away
    Asking(Leave),
    Saving,
}

/// Where the user wants to go
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leave {
    Form,
    Details,
    Select(String),
}

impl Form {
    pub fn is_changed(&self) -> bool {
        self.draft != self.first
    }

    /// A field that nobody has touched yet does not complain.
    fn shows_errors(&self, input: Input) -> bool {
        let value = |draft: &Draft| match input {
            Input::Key => draft.key.clone(),
            Input::Alias => draft.alias.clone(),
            Input::Context => draft.context.clone(),
            Input::Flags => draft.flags.clone(),
            Input::Description => draft.description.clone(),
            Input::Notes => draft.notes.clone(),
        };
        self.is_attempted || value(&self.draft) != value(&self.first)
    }

    fn check(
        &self,
        list: &ListState,
        model: &Model,
        known: Option<&KnownFlags>,
        home: &Path,
    ) -> Checked {
        let entries = list.entries();
        let others = entries
            .iter()
            .map(|entry| entry.key.as_str())
            .filter(|key| !self.is_known || *key != self.former.key);
        let taken: Vec<&str> = others.collect();
        let max = model.max_context.filter(|&max| max > 0);
        self.draft.check(&self.former, &taken, max, known, home)
    }
}

/// The form and what became of the last change. Belongs to the app, so a visit to another screen
/// loses nothing.
#[derive(Clone, Copy)]
pub struct Editing {
    pub form: Signal<Option<Form>>,
    /// What the last change of the list did, until something else happens
    pub report: Signal<Option<Result<Terminal, SyncError>>>,
    /// How many forms were opened
    count: Signal<u64>,
    /// Another change than one of the form is going on.
    is_changing: Signal<bool>,
    /// Key of the entry that gets the keyboard focus as soon as it is drawn. Empty for the button
    /// that adds one
    pub focus: Signal<Option<String>>,
}

impl Editing {
    pub(super) fn new() -> Self {
        Self {
            form: signal(None),
            report: signal(None),
            count: signal(0),
            is_changing: signal(false),
            focus: signal(None),
        }
    }

    pub fn is_open(self) -> bool {
        self.form.read().is_some()
    }

    /// Whether something would be lost without the form.
    pub fn is_unsaved(self) -> bool {
        self.form.read().as_ref().is_some_and(Form::is_changed)
    }

    /// Whether a change of the list is being written right now.
    pub fn is_busy(self) -> bool {
        let form = self.form.read();
        let is_saving = form.as_ref().is_some_and(|form| form.step == Step::Saving);
        is_saving || *self.is_changing.read()
    }

    /// Takes back the question of the form, because another one takes its place.
    pub fn stop_asking(self) {
        let is_asking = |form: &Form| matches!(form.step, Step::Asking(_));
        if self.form.peek().as_ref().is_some_and(is_asking) {
            self.update(|form| form.step = Step::Editing);
        }
    }

    /// Whether the form is out of the way. If something would be lost, it asks the user instead.
    pub(super) fn may_leave(mut self, leave: Leave) -> bool {
        self.report.set(None);
        if leave != Leave::Form {
            // The button would take the focus much later, when somebody comes back to this model.
            self.focus.set(None);
        }
        let (is_changed, is_saving) = match self.form.peek().as_ref() {
            None => return true,
            Some(form) => (form.is_changed(), form.step == Step::Saving),
        };
        if is_saving {
            return false;
        }
        if is_changed {
            self.update(|form| form.step = Step::Asking(leave));
            return false;
        }
        self.close(leave == Leave::Form);
        true
    }

    /// The model is gone, so nobody could see the form any more.
    pub(super) fn forget(mut self) {
        if self.form.peek().is_some() {
            warn!("the model of the open form is gone");
            self.form.set(None);
        }
    }

    /// `stays`: the details stay open, so the button that opened the form gets the focus again.
    fn close(mut self, stays: bool) {
        let form = self.form.write().take().filter(|_| stays);
        self.focus.set(form.map(|form| match form.is_known {
            true => form.former.key,
            false => String::new(),
        }));
    }

    fn update(mut self, change: impl FnOnce(&mut Form)) {
        if let Some(form) = self.form.write().as_mut() {
            change(form);
        }
    }
}

/// The entry that a model without one could get. `None` if nothing could start it.
fn suggestion(list: &ListState, model: &Model) -> Option<Entry> {
    let ListState::Open(start_list) = list else {
        return None;
    };
    if model.status != Status::Ready || model.source == Source::Ollama {
        return None;
    }
    let context = default_context(model);
    match model.format {
        Format::Mlx => {
            let key = model.lms_key.as_deref()?;
            Some(start_list.lm_studio_entry(key, context))
        }
        Format::Gguf => {
            let file = &model.files.first()?.path;
            let entries = list.entries();
            let taken: Vec<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
            Some(Entry::for_llama_cpp(file, &model.name, context, &taken))
        }
    }
}

impl ModelsState {
    /// Opens the form for the entry `key` of the model, or for a new one. `focus` is the field to
    /// start with. Does nothing if another form has changes.
    pub fn edit(self, model: &str, key: Option<&str>, focus: Input) {
        self.select(model);
        let mut editing = self.editing;
        let is_shown = |id: String| id == model;
        if !self.selected_id().is_some_and(is_shown) || !editing.may_leave(Leave::Form) {
            return;
        }
        let list = self.list.peek();
        let overview = self.overview.peek();
        let Some(found) = overview.as_ref().and_then(|overview| overview.model(model)) else {
            return;
        };
        let ListState::Open(start_list) = &*list else {
            return;
        };
        let (former, is_default) = match key {
            Some(key) => {
                let mut entries = start_list.entries_for(found);
                let Some(configured) = entries.find(|c| c.entry.key == key) else {
                    return;
                };
                (configured.entry.clone(), configured.is_default)
            }
            None => match suggestion(&list, found) {
                // The only model is always the default.
                Some(entry) => (entry, start_list.entries.is_empty()),
                None => return,
            },
        };
        let first = Draft::new(&former, is_default);
        editing.focus.set(None);
        *editing.count.write() += 1;
        editing.form.set(Some(Form {
            number: *editing.count.peek(),
            model: model.to_owned(),
            is_known: key.is_some(),
            former,
            draft: first.clone(),
            first,
            focus,
            is_attempted: false,
            step: Step::Editing,
            error: None,
        }));
    }

    /// Back to the details. Asks first if something would be lost.
    pub fn leave_form(self) {
        let step = self.editing.form.peek().as_ref().map(|f| f.step.clone());
        if let Some(Step::Asking(_)) = step {
            return self.editing.update(|form| form.step = Step::Editing);
        }
        self.editing.may_leave(Leave::Form);
    }

    /// The user does not need the changes any more.
    fn discard(self) {
        let step = self.editing.form.peek().as_ref().map(|f| f.step.clone());
        let Some(Step::Asking(leave)) = step else {
            return;
        };
        self.editing.close(leave == Leave::Form);
        match leave {
            Leave::Form => {}
            Leave::Details => self.close_details(),
            Leave::Select(id) => {
                self.select(&id);
                self.focus_list();
            }
        }
    }

    /// Saves the form and closes it. If that fails, it stays open with the reason.
    fn save(self, server: ServerState, checked: Checked) {
        let mut editing = self.editing;
        let Some(form) = editing.form.peek().clone() else {
            return;
        };
        if form.step == Step::Saving {
            return;
        }
        if form.is_known && !form.is_changed() {
            return editing.close(true);
        }
        editing.update(|form| {
            form.step = Step::Saving;
            form.error = None;
        });
        let after = checked.entry;
        let is_default = form.draft.is_default;
        let edit = if form.is_known {
            Edit::Change {
                before: form.former.clone(),
                after: after.clone(),
                is_default,
            }
        } else {
            Edit::Add {
                entry: after.clone(),
                is_default,
            }
        };
        let pid = server.pid_of(&form.former);
        // Not `spawn`: the task would end together with the form.
        spawn_forever(async move {
            match carry_out(server, edit).await {
                Ok(saved) => {
                    server.entry_changed(pid, &form.former, &after);
                    self.follow(&form.former.key, &after);
                    self.reload_list(server.paths()).await;
                    editing.form.set(None);
                    editing.focus.set(Some(after.key));
                    editing.report.set(Some(Ok(saved.terminal)));
                }
                Err(error) => {
                    // The reason may be that the list is another one now.
                    self.reload_list(server.paths()).await;
                    editing.update(|form| {
                        form.step = Step::Editing;
                        form.error = Some(error);
                    });
                }
            }
        });
    }

    /// The details go on with the changed entry.
    fn follow(self, former_key: &str, after: &Entry) {
        self.change_selection(|selection| {
            if selection.key.as_deref() == Some(former_key) {
                selection.key = Some(after.key.clone());
            }
            // A start in LM Studio takes the context that is chosen in the details.
            if let Runner::LmStudio { .. } = after.runner {
                selection.context = after.context;
            }
        });
    }

    /// A change that needs no form. Does nothing while another one is going on.
    pub fn change_list(self, server: ServerState, edit: Edit) {
        let mut editing = self.editing;
        if *editing.is_changing.peek() {
            return;
        }
        editing.is_changing.set(true);
        editing.report.set(None);
        spawn_forever(async move {
            let result = carry_out(server, edit).await;
            if result.is_ok() {
                self.reload_list(server.paths()).await;
            } else {
                editing.focus.set(None);
            }
            editing.report.set(Some(result.map(|saved| saved.terminal)));
            editing.is_changing.set(false);
        });
    }
}

/// Changes the list and logs what has become of it.
pub async fn carry_out(server: ServerState, edit: Edit) -> Result<Saved, SyncError> {
    let what = match &edit {
        Edit::Add { entry, .. } => format!("add {}", entry.key),
        Edit::AddDownloaded(entry) => format!("add the downloaded {}", entry.key),
        Edit::Change { before, after, .. } => format!("change {} ({})", before.key, after.key),
        Edit::Remove(entry) => format!("remove {}", entry.key),
        Edit::RemoveAll(entries) => format!("remove {} entries", entries.len()),
        Edit::Restore { places, .. } => format!("bring back {} entries", places.len()),
        Edit::MoveUp(key) => format!("move {key} up"),
        Edit::MoveDown(key) => format!("move {key} down"),
        Edit::MakeDefault(key) => format!("make {key} the default"),
    };
    let control = server.control();
    let result = spawn_blocking(move || control.edit(&edit)).await;
    let result = result.unwrap_or_else(|error| Err(SyncError::List(error.to_string())));
    match &result {
        Ok(saved) => match &saved.terminal {
            Terminal::Failed(error) => error!("{what}: only in the app, {error}"),
            terminal => info!("{what}: saved, terminal commands: {terminal:?}"),
        },
        Err(error) => error!("{what}: {error}"),
    }
    result
}

/// Takes the place of everything else in the details.
#[component]
pub fn EditForm(id: String) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let server = use_context::<ServerState>();
    let editing = models.editing;
    let form = editing.form;
    let mut elements = use_hook(|| CopyValue::new(HashMap::<Input, Rc<MountedData>>::new()));
    // The fields keep what is typed. Writing it back into them could lose a letter of somebody who
    // types fast, because the window and the app take turns.
    let first = use_hook(|| form.peek().as_ref().map(|form| form.draft.clone()));

    // Asked for every form, because an update can bring other flags.
    // The program of an entry never changes.
    let runner = use_hook(|| form.peek().as_ref().map(|form| form.former.runner.clone()));
    let (program, kind) = match &runner {
        Some(Runner::Splash { .. }) => (paths.splash.clone(), Server::Splash),
        _ => (paths.llama_server.clone(), Server::Llama),
    };
    let known = use_resource(move || {
        let program = program.clone();
        async move {
            match spawn_blocking(move || KnownFlags::read(&program, kind)).await {
                Ok(Ok(known)) => Some(known),
                Ok(Err(error)) => {
                    warn!("the flags of {kind:?} are not known: {error}");
                    None
                }
                Err(error) => {
                    error!("reading the flags of {kind:?} crashed: {error}");
                    None
                }
            }
        }
    });
    let flags = use_memo(move || {
        let form = form.read();
        form.as_ref().map_or_else(Vec::new, |form| {
            let flags = form.draft.flags.split_whitespace();
            flags.map(str::to_owned).collect::<Vec<_>>()
        })
    });
    // Reads the files that the flags name.
    let setup = use_resource(move || {
        let (flags, runner) = (flags(), runner.clone());
        async move {
            let read = spawn_blocking(move || match runner {
                Some(runner) => Setup::of(&runner, &flags),
                None => Setup::from_flags(&flags),
            });
            read.await.ok()
        }
    });

    let overview = models.overview.read();
    let list = models.list.read();
    let opened = form.read();
    let (Some(form), Some(first)) = (opened.as_ref(), first) else {
        return rsx! {};
    };
    let Some((overview, model)) = overview
        .as_ref()
        .and_then(|overview| Some((overview, overview.model(&id)?)))
    else {
        return rsx! {};
    };
    let known = known.read();
    let known = known.as_ref().and_then(Option::as_ref);
    let checked = form.check(&list, model, known, &paths.home);
    let judgement = setup.read().as_ref().and_then(|setup| {
        let setup = setup.as_ref()?;
        Some(setup.judge(model, checked.context?, overview.limit()))
    });

    let is_llama_cpp = matches!(form.former.runner, Runner::LlamaCpp { .. });
    let flags_hint = match form.former.runner {
        Runner::LlamaCpp { .. } => Some(texts.flags_hint),
        Runner::Splash { .. } => Some(texts.flags_hint_splash),
        Runner::LmStudio { .. } => None,
    };
    let is_running = form.is_known && server.runs(&form.former);
    let is_saving = form.step == Step::Saving;
    let asks = matches!(form.step, Step::Asking(_));
    let start_with = form.focus;

    let field = |input: Input, label: &'static str, first: &str, hints: Vec<String>, warnings| {
        let problems = checked.errors.iter().filter(|(other, _)| *other == input);
        let problems = problems.map(|(_, wrong)| wrong_text(wrong, language));
        rsx! {
            Field {
                input,
                label,
                first: first.to_owned(),
                hints,
                problems: if form.shows_errors(input) { problems.collect() } else { Vec::new() },
                warnings,
                onmounted: move |event: MountedEvent| {
                    if input == start_with {
                        focus_on(event.data());
                    }
                    elements.write().insert(input, event.data());
                },
                oninput: move |text: String| editing.update(|form| {
                    form.focus = input;
                    let draft = &mut form.draft;
                    *match input {
                        Input::Key => &mut draft.key,
                        Input::Alias => &mut draft.alias,
                        Input::Context => &mut draft.context,
                        Input::Flags => &mut draft.flags,
                        Input::Description => &mut draft.description,
                        Input::Notes => &mut draft.notes,
                    } = text;
                }),
            }
        }
    };

    let key_hint = if is_llama_cpp {
        texts.key_hint
    } else {
        texts.key_hint_lm_studio
    };
    let alias_hint = match form.former.runner {
        Runner::LlamaCpp { .. } | Runner::Splash { .. } => texts.alias_hint.to_owned(),
        Runner::LmStudio { .. } => (texts.alias_in_lm_studio)(&checked.entry.model_name()),
    };
    let context_hints = vec![match model.max_context {
        Some(max) => (texts.context_hint_max)(&language.number(max)),
        None => texts.context_hint.to_owned(),
    }];
    let mut context_warnings = Vec::new();
    if let Some(max) = checked.above_max {
        context_warnings.push((texts.context_above_max)(&language.number(max)));
    }
    if checked.is_too_small_for_hermes() {
        context_warnings.push(texts.hermes_hint.to_owned());
    }
    let flag_warnings: Vec<String> = checked
        .warnings
        .iter()
        .map(|warning| warning_text(warning, texts))
        .collect();
    let to_save = checked.clone();
    let keep_editing = move || {
        models.leave_form();
        let element = elements.read().get(&start_with).cloned();
        if let Some(element) = element {
            focus_on(element);
        }
    };

    rsx! {
        form {
            class: "edit",
            aria_labelledby: "edit-title",
            // The messages next to the fields are in the language of the app.
            novalidate: true,
            onsubmit: move |event| {
                // Else the window would load a new page.
                event.prevent_default();
                if let Some(input) = to_save.first_error() {
                    editing.update(|form| form.is_attempted = true);
                    let element = elements.read().get(&input).cloned();
                    if let Some(element) = element {
                        focus_on(element);
                    }
                } else {
                    models.save(server, to_save.clone());
                }
            },
            div { class: "details-body",
                h3 { id: "edit-title",
                    if form.is_known { {texts.editing} } else { {texts.adding} }
                }
                if is_running {
                    p { class: "hint", {texts.changes_after_restart} }
                }
                {field(Input::Key, texts.key, &first.key, vec![key_hint.to_owned()], Vec::new())}
                {field(Input::Alias, texts.alias, &first.alias, vec![alias_hint], Vec::new())}
                {field(Input::Context, texts.context, &first.context, context_hints, context_warnings)}
                if let Some(judgement) = judgement {
                    Answer { judgement }
                }
                if let Some(hint) = flags_hint {
                    {field(
                        Input::Flags,
                        texts.extra_flags,
                        &first.flags,
                        vec![hint.to_owned()],
                        flag_warnings,
                    )}
                }
                {field(
                    Input::Description,
                    texts.description,
                    &first.description,
                    if is_llama_cpp {
                        vec![texts.description_hint.to_owned()]
                    } else {
                        Vec::new()
                    },
                    Vec::new(),
                )}
                {field(Input::Notes, texts.notes, &first.notes, vec![texts.notes_hint.to_owned()], Vec::new())}
                if form.first.is_default {
                    p { class: "hint", {texts.is_default_hint} }
                } else {
                    label { class: "check",
                        input {
                            r#type: "checkbox",
                            tabindex: "0",
                            initial_checked: first.is_default,
                            onchange: move |event| {
                                let is_default = event.checked();
                                editing.update(|form| form.draft.is_default = is_default);
                            },
                        }
                        {texts.use_as_default}
                    }
                }
            }
            div { class: "details-foot",
                div { role: "status",
                    if let Some(error) = &form.error {
                        p { class: "wrong",
                            strong { {texts.not_saved} }
                            " "
                            {error_text(error, texts, &paths)}
                        }
                        if let Some(detail) = technical(error) {
                            p { class: "technical", lang: "en", {detail} }
                        }
                    }
                }
                if asks {
                    div {
                        class: "question",
                        role: "group",
                        aria_labelledby: "unsaved",
                        tabindex: "-1",
                        onkeydown: move |event| {
                            if event.key() == Key::Escape {
                                event.stop_propagation();
                                keep_editing();
                            }
                        },
                        // VoiceOver reads the question when it gets the focus.
                        onmounted: move |event| focus_on(event.data()),
                        p { id: "unsaved", {texts.unsaved_question} }
                        div { class: "buttons",
                            button {
                                r#type: "button",
                                class: "button",
                                tabindex: "0",
                                onclick: move |_| keep_editing(),
                                {texts.keep_editing}
                            }
                            button {
                                r#type: "button",
                                class: "button",
                                tabindex: "0",
                                onclick: move |_| models.discard(),
                                {texts.discard}
                            }
                        }
                    }
                } else {
                    div { class: "buttons",
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            disabled: is_saving,
                            onclick: move |_| models.leave_form(),
                            {texts.cancel}
                        }
                        button {
                            r#type: "submit",
                            class: "button primary",
                            tabindex: "0",
                            disabled: is_saving,
                            if is_saving { {texts.saving} } else { {texts.save} }
                        }
                    }
                }
            }
        }
    }
}

/// A label, its field, what is wrong with it and what helps
#[component]
fn Field(
    input: Input,
    label: &'static str,
    first: String,
    hints: Vec<String>,
    problems: Vec<String>,
    warnings: Vec<String>,
    onmounted: EventHandler<MountedEvent>,
    oninput: EventHandler<String>,
) -> Element {
    let name = match input {
        Input::Key => "key",
        Input::Alias => "alias",
        Input::Context => "context",
        Input::Flags => "flags",
        Input::Description => "description",
        Input::Notes => "notes",
    };
    let is_required = matches!(input, Input::Key | Input::Alias | Input::Context);
    // Nothing for a dictionary
    let is_technical = !matches!(input, Input::Description | Input::Notes);
    let described_by = format!("edit-{name}-problems edit-{name}-hints");
    let spellcheck = if is_technical { "false" } else { "true" };

    rsx! {
        div { class: "field",
            label { r#for: "edit-{name}", {label} }
            if matches!(input, Input::Flags | Input::Notes) {
                textarea {
                    id: "edit-{name}",
                    class: if is_technical { "code" },
                    tabindex: "0",
                    rows: "3",
                    spellcheck,
                    autocapitalize: "off",
                    "autocorrect": "off",
                    aria_describedby: described_by,
                    aria_invalid: if problems.is_empty() { "false" } else { "true" },
                    initial_value: first,
                    onmounted: move |event| onmounted.call(event),
                    oninput: move |event| oninput.call(event.value()),
                }
            } else {
                input {
                    id: "edit-{name}",
                    class: if is_technical { "code" },
                    r#type: "text",
                    tabindex: "0",
                    spellcheck,
                    autocomplete: "off",
                    autocapitalize: "off",
                    "autocorrect": "off",
                    aria_required: if is_required { "true" },
                    aria_describedby: described_by,
                    aria_invalid: if problems.is_empty() { "false" } else { "true" },
                    initial_value: first,
                    onmounted: move |event| onmounted.call(event),
                    oninput: move |event| oninput.call(event.value()),
                }
            }
            // Always present, so screen readers announce a message that appears later.
            div { id: "edit-{name}-problems", role: "status",
                for problem in problems {
                    p { class: "wrong", {problem} }
                }
                for warning in warnings {
                    p { class: "warning", {warning} }
                }
            }
            div { id: "edit-{name}-hints",
                for hint in hints {
                    p { class: "hint", {hint} }
                }
            }
        }
    }
}

fn wrong_text(wrong: &Wrong, language: Language) -> String {
    let texts = language.texts();
    match wrong {
        Wrong::KeyMissing => texts.key_missing,
        Wrong::KeyInvalid => texts.key_invalid,
        Wrong::KeyTaken(key) => return (texts.key_taken)(key),
        Wrong::AliasMissing => texts.alias_missing,
        Wrong::AliasInvalid => texts.alias_invalid,
        Wrong::ContextInvalid => texts.context_invalid,
        Wrong::ContextTooLarge => texts.context_too_large,
        Wrong::ContextAboveMax(max) => {
            return (texts.context_above_max)(&language.number(*max));
        }
        Wrong::TextInvalid => texts.text_invalid,
        Wrong::Flag(FlagError::Space(word)) => return (texts.flag_has_space)(word),
        Wrong::Flag(FlagError::Quotes(word)) => return (texts.flag_has_quotes)(word),
        Wrong::Flag(FlagError::Home(path)) => return (texts.flag_has_home)(path),
        Wrong::Flag(FlagError::Refused { flag, why }) => {
            let text = match why {
                WhyRefused::File => texts.flag_is_file,
                WhyRefused::Context => texts.flag_is_context,
                WhyRefused::Alias => texts.flag_is_alias,
                WhyRefused::Address => texts.flag_is_address,
                WhyRefused::Network => texts.flag_opens_network,
                WhyRefused::Tools => texts.flag_runs_tools,
                WhyRefused::Folder => texts.flag_opens_folder,
                WhyRefused::OtherModel => texts.flag_loads_other_model,
                WhyRefused::Ends => texts.flag_only_prints,
                WhyRefused::Variable => texts.flag_is_variable,
                WhyRefused::Secret => texts.flag_is_secret,
            };
            return text(flag);
        }
    }
    .to_owned()
}

fn warning_text(warning: &FlagWarning, texts: &Texts) -> String {
    match warning {
        FlagWarning::Unknown(flag) => (texts.flag_unknown)(flag),
        FlagWarning::Removed(flag) => (texts.flag_removed)(flag),
        FlagWarning::NoValue(flag) => (texts.flag_without_value)(flag),
        FlagWarning::Stray(word) => (texts.flag_missing)(word),
        FlagWarning::EqualsSign(flag) => (texts.flag_with_equals_sign)(flag),
        FlagWarning::Unusual { flag, why } => {
            let text = match why {
                WhyUnusual::SetTwice => texts.flag_set_twice,
                WhyUnusual::Secret => texts.flag_is_secret,
                WhyUnusual::WritesFiles => texts.flag_writes_files,
                WhyUnusual::HidesLog => texts.flag_hides_log,
                WhyUnusual::NotCounted => texts.flag_not_counted,
                WhyUnusual::RunsProgram => texts.flag_runs_program,
            };
            text(flag)
        }
    }
}

/// What the last change did, above the entries
#[component]
pub fn Report() -> Element {
    let texts = use_context::<AppState>().texts();
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let report = models.editing.report.read();

    let (text, error) = match report.as_ref() {
        None => ("", None),
        Some(Ok(Terminal::Written | Terminal::NotConcerned)) => (texts.saved, None),
        Some(Ok(Terminal::NotOurs)) => (texts.saved_in_app_only, None),
        Some(Ok(Terminal::Failed(error))) => (texts.saved_not_written, Some(error)),
        Some(Err(error)) => (texts.not_changed, Some(error)),
    };
    let is_calm = matches!(
        report.as_ref(),
        None | Some(Ok(Terminal::Written | Terminal::NotConcerned))
    );

    rsx! {
        // Always present, so screen readers announce a message that appears later.
        div { role: "status", class: "report",
            if !text.is_empty() {
                p { class: if is_calm { "hint" } else { "warning" },
                    {text}
                    if let Some(error) = error {
                        " "
                        {error_text(error, texts, &paths)}
                    }
                }
            }
            if let Some(detail) = error.and_then(technical) {
                p { class: "technical", lang: "en", {detail} }
            }
        }
    }
}

/// Opens the form for a model that has no entry yet.
#[component]
pub fn AddEntry(id: String) -> Element {
    let texts = use_context::<AppState>().texts();
    let models = use_context::<ModelsState>();
    let mut focus = models.editing.focus;
    let is_possible = {
        let overview = models.overview.read();
        let model = overview.as_ref().and_then(|overview| overview.model(&id));
        model.is_some_and(|model| suggestion(&models.list.read(), model).is_some())
    };
    if !is_possible {
        return rsx! {};
    }

    rsx! {
        div { class: "buttons",
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                onmounted: move |event| {
                    if focus.peek().as_deref() == Some("") {
                        focus.set(None);
                        focus_on(event.data());
                    }
                },
                onclick: move |_| models.edit(&id, None, Input::Key),
                {texts.add_entry}
            }
        }
    }
}

/// The buttons below an entry
#[component]
pub fn EntryActions(
    id: String,
    entry: Entry,
    is_default: bool,
    /// Whether the model has no other entry
    is_only: bool,
    /// Stays when the entry is gone
    near: Place,
) -> Element {
    let texts = use_context::<AppState>().texts();
    let models = use_context::<ModelsState>();
    let server = use_context::<ServerState>();
    let mut focus = models.editing.focus;
    let mut asks = use_signal(|| false);
    let mut more = use_signal(|| None::<Rc<MountedData>>);
    let back = move || {
        if let Some(element) = more.peek().clone() {
            focus_on(element);
        }
    };

    let list = models.list.read();
    let ListState::Open(start_list) = &*list else {
        return rsx! {};
    };
    let entries = &start_list.entries;
    let count = entries.len();
    let has_key = |configured: &Configured| configured.entry.key == entry.key;
    let index = entries.iter().position(has_key).unwrap_or_default();
    let why_stays = if is_default && count > 1 {
        Some(texts.why_default_stays)
    } else if server.runs(&entry) {
        Some(texts.why_running_stays)
    } else {
        None
    };
    let key = entry.key.clone();
    // Not `disabled`: the keyboard focus would be lost at the end of the list.
    let action = |label: &'static str, is_possible: bool, edit: Edit| {
        rsx! {
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                aria_disabled: if !is_possible { "true" },
                onclick: move |_| {
                    if is_possible {
                        models.change_list(server, edit.clone());
                    }
                },
                {label}
            }
        }
    };

    rsx! {
        div { class: "buttons",
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                aria_label: (texts.edit_key)(&key),
                onmounted: {
                    let key = key.clone();
                    move |event: MountedEvent| {
                        if focus.peek().as_ref() == Some(&key) {
                            focus.set(None);
                            focus_on(event.data());
                        }
                    }
                },
                onclick: {
                    let key = key.clone();
                    move |_| models.edit(&id, Some(&key), Input::Key)
                },
                {texts.edit}
            }
        }
        details { class: "more",
            summary {
                tabindex: "0",
                onmounted: move |event| more.set(Some(event.data())),
                {texts.more}
            }
            p { class: "hint", role: "status", {(texts.place_in_list)(index + 1, count)} }
            div { class: "buttons",
                {action(texts.move_up, index > 0, Edit::MoveUp(key.clone()))}
                {action(texts.move_down, index + 1 < count, Edit::MoveDown(key.clone()))}
                {action(texts.make_default, !is_default, Edit::MakeDefault(key.clone()))}
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    aria_disabled: if why_stays.is_some() { "true" },
                    aria_label: (texts.remove_key)(&key),
                    onclick: move |_| {
                        if why_stays.is_none() {
                            asks.set(true);
                        }
                    },
                    {texts.remove}
                }
            }
            if let Some(why) = why_stays {
                p { class: "hint", {why} }
            } else if asks() {
                div {
                    class: "question",
                    role: "group",
                    aria_labelledby: "remove-{key}",
                    tabindex: "-1",
                    onkeydown: move |event| {
                        if event.key() == Key::Escape {
                            // Would also close the details.
                            event.stop_propagation();
                            back();
                            asks.set(false);
                        }
                    },
                    // VoiceOver reads the question when it gets the focus.
                    onmounted: move |event| focus_on(event.data()),
                    p { id: "remove-{key}", {(texts.remove_question)(&key)} }
                    div { class: "buttons",
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                back();
                                asks.set(false);
                            },
                            {texts.cancel}
                        }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                asks.set(false);
                                crate::server::focus(near);
                                if is_only {
                                    // The button that adds an entry takes its place.
                                    focus.set(Some(String::new()));
                                }
                                models.change_list(server, Edit::Remove(entry.clone()));
                            },
                            {texts.remove_yes}
                        }
                    }
                }
            }
        }
    }
}
