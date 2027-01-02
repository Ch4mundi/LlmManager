//! The buttons that start, switch and stop a model, at the top of its details.

use std::collections::HashSet;

use dioxus::prelude::*;
use llm_core::memory::{Estimate, Judgement, Setup, Verdict, default_context};
use llm_core::model::{Format, Model, Source, Status};
use llm_core::overview::{Overview, StartList, judge};
use llm_core::registry::{Entry, Runner};
use llm_core::trial::{Program, Subject};
use llm_core::zsh_sync;

use super::connection::CopyText;
use super::state::{ListState, ModelsState};
use crate::server::{Activity, Elapsed, EndButton, Host, Place, ServerState, View, Wish, focus};
use crate::state::AppState;
use crate::tests_state::{TestNote, TestPanel, TestsState};

#[component]
pub fn Controls(id: String) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let server = use_context::<ServerState>();
    let models = use_context::<ModelsState>();
    let tests = use_context::<TestsState>();
    let mut place: Place = use_signal(|| None);
    // Not the whole test, which changes with every step
    let tested = use_memo(move || {
        let test = server.test.read();
        let test = test.as_ref()?;
        Some((test.model_id.clone(), test.key.clone()))
    });

    let overview = models.overview.read();
    let list = models.list.read();
    let Some((overview, model)) = overview
        .as_ref()
        .and_then(|overview| Some((overview, overview.model(&id)?)))
    else {
        return rsx! {};
    };
    let ListState::Open(start_list) = &*list else {
        return rsx! {};
    };
    if model.status != Status::Ready {
        return rsx! {};
    }
    let views = server.views(&list.entries());
    let mine = views.of(model);
    if model.source == Source::Ollama {
        return match &mine[..] {
            [] => rsx! {},
            [view, ..] => rsx! {
                div { class: "control",
                    div { class: "running",
                        span { class: "running-word", {view.word(texts, 0)} }
                    }
                    p { class: "hint", {(texts.ollama_hint)(&model.name)} }
                }
            },
        };
    }

    let chosen_context = models.selection.read().as_ref().map(|s| s.context);
    let mut candidates = candidates(start_list, model, chosen_context);
    let has_entry = !candidates.is_empty();
    // The first start in Splash saves it.
    let in_splash = start_list.new_splash_entry(model);
    let has_new = in_splash.is_some();
    candidates.extend(in_splash.map(|entry| Candidate { entry }));
    let entries = candidates.len();
    let has_programs = {
        let programs = candidates.iter().map(|c| c.entry.runner.program());
        programs.collect::<HashSet<_>>().len() > 1
    };
    let in_program = |candidate: &Candidate| {
        let program = candidate.entry.runner.program();
        let same = candidates
            .iter()
            .filter(|other| other.entry.runner.program() == program);
        (program, same.count())
    };
    // It runs, but with the settings from before a change.
    let is_outdated = |candidate: &Candidate| {
        let mut views = mine.iter();
        views.any(|view| view.is_outdated && candidate.is_running(view))
    };
    let has_outdated = candidates.iter().any(is_outdated);
    // llama-serve reads the list of the terminal commands, so without the change there, a restart
    // would be refused. The message above the list of models says what to do.
    let can_restart = {
        let look = models.sync.look.read();
        let state = look.as_ref().map(|look| &look.state);
        state == Some(&zsh_sync::State::Same)
    };
    let tested = tested();
    let is_tested = tested.as_ref().is_some_and(|(model, _)| *model == id);
    // The test starts it, or has started it.
    let is_test_of = |candidate: &&Candidate| {
        let mut key = tested.iter().map(|(_, key)| key);
        key.any(|key| *key == candidate.entry.key)
    };
    let others: Vec<_> = candidates
        .iter()
        .filter(|candidate| !is_test_of(candidate))
        .filter(|candidate| {
            !mine.iter().any(|view| candidate.is_running(view))
                || (can_restart || candidate.is_splash()) && is_outdated(candidate)
        })
        .collect();
    let can_start_now = |candidate: &Candidate| views.can_start(&candidate.entry);
    let judged = |entry: &Entry| judged(entry, model, start_list, overview);

    // What the context above the calculation means: nothing for llama-server, whose entry decides.
    let is_saved = |c: &&&Candidate| !(has_new && c.is_splash());
    let mut startable = others.iter().filter(|c| can_start_now(c));
    let first_in_splash = startable.clone().find(|c| !is_saved(c));
    let first_in_splash =
        first_in_splash.map(|c| (texts.first_start_in_splash)(&language.context(c.entry.context)));
    let context_hint = startable.by_ref().filter(is_saved).find_map(|c| {
        let context = language.context(c.entry.context);
        if c.is_lm_studio() {
            Some((texts.starts_with_chosen)(&context))
        } else {
            (Some(c.entry.context) != chosen_context).then(|| (texts.starts_with_context)(&context))
        }
    });
    let is_tight = |view: &View| {
        let loads = view.is_own && matches!(view.activity, Activity::Loading | Activity::WarmingUp);
        let entry = view.entry.as_ref().filter(|_| loads);
        entry.is_some_and(|entry| judged(entry).verdict == Verdict::Tight)
    };
    let in_lm_studio = |view: &&View| matches!(view.host, Host::LmStudio(Some(_)));
    let is_in_lm_studio = mine.iter().any(in_lm_studio);
    let cannot_start = match model.format {
        _ if has_entry => None,
        Format::Gguf if has_new => Some(texts.no_entry_for_llama_cpp),
        Format::Gguf => Some(texts.gguf_without_entry),
        Format::Mlx if server.is_lm_studio_running() => Some(texts.mlx_without_key),
        Format::Mlx => Some(texts.name_comes_later),
    };
    let needs_port = others
        .iter()
        .any(|candidate| matches!(candidate.entry.runner, Runner::LlamaCpp { .. }));
    let lacks = others.iter().find_map(|c| views.lacks(&c.entry));

    let can_test_now = |candidate: &Candidate| {
        // Whoever has started it waits for it, and so does the test.
        let mut own = mine.iter().filter(|view| candidate.is_running(view));
        let is_loading =
            own.any(|view| matches!(view.activity, Activity::Loading | Activity::WarmingUp));
        tested.is_none() && can_start_now(candidate) && !is_loading
    };
    // Only what is in the list, so the result belongs to an entry that is still there afterwards.
    let testable = || candidates.iter().filter(|c| !(has_new && c.is_splash()));
    let minutes = {
        // One sentence for all buttons, so the slowest program decides.
        let results = tests.results.read();
        let programs = testable().map(|c| Program::of(&c.entry.runner));
        let seconds = programs.filter_map(|program| results.usual_seconds(model, program));
        seconds.max_by(f64::total_cmp)
    };
    let minutes = minutes.map(|seconds| (seconds / 60.0).round().max(1.0) as u64);
    let runs_as_tested =
        |view: &&View| view.runs() && testable().any(|candidate| candidate.is_running(view));
    let about_test = if mine.iter().any(runs_as_tested) {
        texts.test_takes_turns
    } else {
        texts.test_starts_model
    };

    rsx! {
        div {
            class: "control",
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            for view in mine.iter() {
                div { class: "running",
                    span { class: "running-word", {view.word(texts, server.llama_port())} }
                    if let Some(entry) = view.entry.as_ref().filter(|_| entries > 1) {
                        code { {entry.key.clone()} }
                    }
                    if let Some(since) = view.since {
                        Elapsed { since }
                    }
                    if let Some((done, steps)) = view.steps {
                        span { class: "elapsed", {(texts.steps)(done, steps)} }
                    }
                    // On the other side than Start, so a double click there never ends it again.
                    if let Some(end) = view.end() {
                        EndButton { end, name: view.name.clone(), near: place }
                    }
                }
                if let (Host::Splash(_), Activity::Loading) = (&view.host, view.activity) {
                    p { class: "hint", {texts.long_first_start} }
                }
                if view.activity == Activity::Released {
                    p { class: "hint", {texts.released_hint} }
                }
                if let Some(other) = view.foreign_splash() {
                    p { class: "hint", {(texts.splash_from_terminal)(other.port)} }
                }
                if view.activity == Activity::Waiting {
                    p { class: "hint", {texts.waiting_hint} }
                }
                if view.activity == Activity::LateLoad {
                    p { class: "hint", {texts.late_load_hint} }
                }
                if let Host::LmStudio(Some(instance)) = &view.host && !instance.is_own() {
                    p { class: "hint",
                        {texts.not_from_app}
                        if instance.identifier.is_none() {
                            " "
                            {texts.unload_it_there}
                        }
                    }
                }
                if is_tight(view) {
                    p { class: "hint", {texts.tight_hint} }
                }
            }
            if has_outdated {
                p { class: "hint", role: "status", {texts.changes_after_restart} }
            }
            if let Some(why) = cannot_start {
                p { class: "hint", {why} }
            }
            if is_tested {
                TestPanel { near: place }
            }
            TestNote { id: id.clone(), near: place }
            if !others.is_empty() || !is_tested && !candidates.is_empty() {
                div { class: "buttons",
                    for candidate in &others {
                        button {
                            key: "{candidate.entry.key}",
                            r#type: "button",
                            class: "button",
                            class: if mine.is_empty() { "primary" },
                            tabindex: "0",
                            disabled: !can_start_now(candidate),
                            onclick: {
                                let wish = Wish::new(
                                    candidate.entry.clone(),
                                    judged(&candidate.entry),
                                );
                                move |_| {
                                    focus(place);
                                    server.start(wish.clone());
                                }
                            },
                            match (views.runs(), entries > 1) {
                                _ if is_outdated(candidate) => texts.restart.to_owned(),
                                _ if is_in_lm_studio && candidate.is_lm_studio() => {
                                    let context = language.context(candidate.entry.context);
                                    (texts.restart_with_context)(&context)
                                }
                                (_, false) if is_in_lm_studio || candidate.is_splash() => {
                                    (texts.start_with)(candidate.entry.runner.program())
                                }
                                (runs, true) if has_programs => {
                                    let key = &candidate.entry.key;
                                    match in_program(candidate) {
                                        (program, 1) => (texts.start_with)(program),
                                        (program, _) => {
                                            let key = (texts.key_in_program)(key, program);
                                            if runs { (texts.switch_key)(&key) } else { (texts.start_key)(&key) }
                                        }
                                    }
                                }
                                (false, false) => texts.start.to_owned(),
                                (false, true) => (texts.start_key)(&candidate.entry.key),
                                (true, false) => texts.switch.to_owned(),
                                (true, true) => (texts.switch_key)(&candidate.entry.key),
                            }
                        }
                    }
                    for candidate in testable().filter(|_| !is_tested) {
                        button {
                            key: "test {candidate.entry.key}",
                            r#type: "button",
                            class: "button test-button",
                            tabindex: "0",
                            disabled: !can_test_now(candidate),
                            onclick: {
                                let wish = Wish::new(
                                    candidate.entry.clone(),
                                    judged(&candidate.entry),
                                );
                                let model = model.clone();
                                move |_| {
                                    focus(place);
                                    tests.start(tests.wish(wish.clone(), model.clone()));
                                }
                            },
                            if testable().count() > 1 {
                                {(texts.test_key)(&candidate.entry.key)}
                            } else {
                                {texts.test}
                            }
                        }
                    }
                }
                if let Some((_, key)) = tested.as_ref().filter(|_| !is_tested) {
                    p { class: "hint about-test", {(texts.test_is_first)(key)} }
                } else if testable().any(can_test_now) {
                    p { class: "hint about-test", {(texts.test_takes)(minutes)} " " {about_test} }
                }
                if let Some(hint) = context_hint.filter(|_| !is_in_lm_studio) {
                    p { class: "hint", {hint} }
                }
                if let Some(hint) = first_in_splash {
                    p { class: "hint", {hint} }
                }
                if let Some(problem) = lacks {
                    p { class: "hint", {(texts.why_splash)(problem)} }
                    if let Some(command) = problem.remedy() {
                        CopyText {
                            text: command,
                            copy: texts.copy_command,
                            copied: texts.command_copied,
                        }
                    }
                }
                if views.llama == Activity::Other && needs_port {
                    p { class: "hint", {(texts.why_port_in_use)(server.llama_port())} }
                } else if let (true, [], Some(name)) = (views.main.is_own, &mine[..], &views.main.name) {
                    p { class: "hint", {(texts.other_is_busy)(name)} }
                }
            }
        }
    }
}

fn judged(entry: &Entry, model: &Model, list: &StartList, overview: &Overview) -> Judgement {
    let known = list.entries_for(model).find(|c| c.entry.key == entry.key);
    if known.is_none() && matches!(entry.runner, Runner::Splash { .. }) {
        // Not in the list before the first start
        return Setup::of_entry(entry).judge(model, entry.context, overview.limit());
    }
    let configured = list.entry_or_main(model, Some(&entry.key));
    judge(model, configured, entry.context, overview.limit())
}

impl ModelsState {
    /// The start of a model from a place that has no details to choose something. `None` if nothing
    /// can start it.
    pub fn wish_for(self, id: &str) -> Option<Wish> {
        let overview = self.overview.read();
        let list = self.list.read();
        let (Some(overview), ListState::Open(start_list)) = (&*overview, &*list) else {
            return None;
        };
        let model = overview.model(id)?;
        let main = start_list.main_entry(model).map(|c| &c.entry.key);
        let mut candidates = candidates(start_list, model, None);
        let position = candidates.iter().position(|c| Some(&c.entry.key) == main);
        let Candidate { entry } = match position {
            Some(position) => candidates.swap_remove(position),
            None => candidates.into_iter().next()?,
        };
        let judgement = judged(&entry, model, start_list, overview);
        Some(Wish::new(entry, judgement))
    }

    /// All models that can be tested, as far as one knows without starting them. Reads the list and the
    /// models, so whoever shows them is drawn again when something changes.
    pub fn testable(self) -> Vec<Testable> {
        let overview = self.overview.read();
        let list = self.list.read();
        let (Some(overview), ListState::Open(start_list)) = (&*overview, &*list) else {
            return Vec::new();
        };
        let models = overview.scan.models.iter();
        let can_start =
            |model: &&Model| model.status == Status::Ready && model.source != Source::Ollama;
        models
            .filter(can_start)
            .flat_map(|model| {
                let candidates = candidates(start_list, model, None).into_iter();
                candidates.map(move |Candidate { entry }| {
                    let judgement = judged(&entry, model, start_list, overview);
                    Testable {
                        verdict: judgement.verdict,
                        wish: Wish::new(entry, judgement),
                        model: model.clone(),
                    }
                })
            })
            .collect()
    }

    /// What a model needs with the settings of a test, which may not be in the list any more
    pub fn need(self, model: &Model, subject: &Subject) -> Estimate {
        let overview = self.overview.read();
        let limit = overview.as_ref().and_then(Overview::limit);
        let setup = match subject.program {
            Program::Splash => Setup::for_splash(&subject.flags),
            Program::LlamaServer | Program::LmStudio => Setup::from_flags(&subject.flags),
        };
        setup.judge(model, subject.context, limit).need
    }

    /// The same with the context of an earlier test. Only LM Studio takes one that is not in the
    /// list.
    pub fn testable_with(self, testable: &Testable, context: u64) -> Testable {
        let overview = self.overview.read();
        let list = self.list.read();
        let (Some(overview), ListState::Open(start_list)) = (&*overview, &*list) else {
            return testable.clone();
        };
        let entry = Entry {
            context,
            ..testable.wish.entry.clone()
        };
        let judgement = judged(&entry, &testable.model, start_list, overview);
        Testable {
            verdict: judgement.verdict,
            wish: Wish::new(entry, judgement),
            model: testable.model.clone(),
        }
    }

    /// The start of an entry as it is in the list, for a menu that has no details to choose
    /// something. `None` as long as nobody knows whether it is too big.
    pub fn wish(self, key: &str) -> Option<Wish> {
        let overview = self.overview.peek();
        let list = self.list.peek();
        let (Some(overview), ListState::Open(start_list)) = (&*overview, &*list) else {
            return None;
        };
        let mut entries = start_list.entries.iter();
        let entry = &entries.find(|c| c.entry.key == key)?.entry;
        let mut models = overview.scan.models.iter();
        Some(match models.find(|model| entry.starts(model)) {
            Some(model) => {
                let judgement = judged(entry, model, start_list, overview);
                Wish::new(entry.clone(), judgement)
            }
            // The file may be outside the known folders.
            None => entry.clone().into(),
        })
    }
}

/// A model with the settings of one entry that can be tested
#[derive(Debug, Clone, PartialEq)]
pub struct Testable {
    pub model: Model,
    pub wish: Wish,
    pub verdict: Verdict,
}

/// A button that starts the model
struct Candidate {
    entry: Entry,
}

impl Candidate {
    fn is_lm_studio(&self) -> bool {
        matches!(self.entry.runner, Runner::LmStudio { .. })
    }

    fn is_splash(&self) -> bool {
        matches!(self.entry.runner, Runner::Splash { .. })
    }

    /// Whether this button would change nothing.
    fn is_running(&self, view: &View) -> bool {
        if let Host::LmStudio(Some(instance)) = &view.host {
            let is_same_context = |context| context == self.entry.context;
            // By name, because there may be no entry for it any more.
            return self.is_lm_studio()
                && instance.identifier.as_ref() == Some(&self.entry.model_name())
                && (view.is_own || instance.context.is_none_or(is_same_context));
        }
        let entry = view.entry.as_ref();
        entry.is_some_and(|entry| entry.key == self.entry.key)
    }
}

/// LM Studio needs no entry and takes the context that is chosen in the details.
fn candidates(list: &StartList, model: &Model, chosen_context: Option<u64>) -> Vec<Candidate> {
    let mut entries: Vec<Entry> = list.entries_for(model).map(|c| c.entry.clone()).collect();
    if let (true, Format::Mlx, Some(lms_key)) = (entries.is_empty(), model.format, &model.lms_key) {
        entries.push(list.lm_studio_entry(lms_key, default_context(model)));
    }
    for entry in &mut entries {
        if let (Runner::LmStudio { .. }, Some(context)) = (&entry.runner, chosen_context) {
            entry.context = context;
        }
    }
    entries
        .into_iter()
        .map(|entry| Candidate { entry })
        .collect()
}
