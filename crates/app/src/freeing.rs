//! "Free memory": the user chooses programs that nobody needs at the moment, and the app asks them
//! to quit. Nothing is closed before the user has seen the list and agreed to it.

use std::collections::BTreeSet;

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::open_programs::{Closed, Keep, OpenPrograms, Program};
use llm_core::paths::Paths;
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::spawn_blocking;

use crate::server::{Place, ServerState, focus, focus_on};
use crate::state::{AppState, signal};
use crate::status::Front;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// Which programs are open, and which of them have a model
    Looking,
    Choice {
        programs: Vec<Program>,
        /// Their ids
        chosen: BTreeSet<String>,
    },
    /// Names of the programs that are still open
    Closing(Vec<String>),
    Done(Closed),
}

#[derive(Clone, Copy)]
pub struct FreeingState {
    app: AppState,
    server: ServerState,
    programs: Signal<OpenPrograms>,
    step: Signal<Option<Step>>,
}

impl FreeingState {
    pub fn new(app: AppState, server: ServerState, programs: OpenPrograms) -> Self {
        Self {
            app,
            server,
            programs: signal(programs),
            step: signal(None),
        }
    }

    /// Whether [`ProgramsToClose`] has something to show. Whoever asks while drawing is drawn again
    /// when the answer changes.
    pub fn is_open(self) -> bool {
        self.step.read().is_some()
    }

    /// Looks which programs are open and shows them, also if an older list is there already.
    pub fn open(mut self) {
        if matches!(*self.step.peek(), Some(Step::Looking | Step::Closing(_))) {
            return;
        }
        self.step.set(Some(Step::Looking));
        let programs = self.programs.peek().clone();
        let keep = self.keep();
        // Not `spawn`: this is no task of the button.
        spawn_forever(async move {
            let list = spawn_blocking(move || programs.list(&keep())).await;
            // The user may have closed it in the meantime.
            if *self.step.peek() != Some(Step::Looking) {
                return;
            }
            match list {
                Ok(programs) => {
                    let is_chosen = |program: &&Program| {
                        self.app.closes(&program.id).unwrap_or(program.is_proposed)
                    };
                    let chosen = programs.iter().filter(is_chosen);
                    let chosen = chosen.map(|program| program.id.clone()).collect();
                    self.step.set(Some(Step::Choice { programs, chosen }));
                }
                Err(error) => {
                    error!("open programs: {error}");
                    self.step.set(None);
                }
            }
        });
    }

    /// Finds out what must stay open. Asks the servers, so it takes some time.
    fn keep(self) -> impl FnOnce() -> Keep + Send + 'static {
        let control = self.server.control();
        let is_busy = self.server.is_busy();
        move || Keep::new(&control.status(), is_busy)
    }

    fn choose(mut self, id: &str) {
        if let Some(Step::Choice { chosen, .. }) = self.step.write().as_mut()
            && !chosen.remove(id)
        {
            chosen.insert(id.to_owned());
        }
    }

    /// Changes nothing. What is already closing goes on.
    fn close(mut self) {
        if !matches!(*self.step.peek(), Some(Step::Closing(_))) {
            self.step.set(None);
        }
    }

    fn close_programs(mut self) {
        let Some(Step::Choice { programs, chosen }) = self.step.peek().clone() else {
            return;
        };
        let choices = programs.iter().map(|program| {
            let is_chosen = chosen.contains(&program.id);
            let differs = is_chosen != program.is_proposed;
            (program.id.clone(), differs.then_some(is_chosen))
        });
        self.app.remember_closing(choices.collect());

        let chosen: Vec<Program> = programs
            .into_iter()
            .filter(|program| chosen.contains(&program.id))
            .collect();
        if chosen.is_empty() {
            return;
        }
        let names: Vec<String> = chosen.iter().map(|program| program.name.clone()).collect();
        info!("closing {}", names.join(", "));
        self.step.set(Some(Step::Closing(names)));

        let programs = self.programs.peek().clone();
        let memory = self.server.control().memory().clone();
        let keep = self.keep();
        spawn_forever(async move {
            let (sender, mut waiting) = unbounded_channel();
            let work = spawn_blocking(move || {
                programs.close(&chosen, &keep(), &memory, &|names| {
                    // Fails only if the window is gone, and then nobody needs to know.
                    let _ = sender.send(names);
                })
            });
            // Ends together with the work, because the sender is gone then.
            while let Some(names) = waiting.recv().await {
                // The names of the last ones stay until the result is there.
                if !names.is_empty() {
                    self.step.set(Some(Step::Closing(names)));
                }
            }
            match work.await {
                Ok(closed) => {
                    info!("{closed:?}");
                    self.step.set(Some(Step::Done(closed)));
                }
                Err(error) => {
                    error!("closing programs: {error}");
                    self.step.set(None);
                }
            }
            // LM Studio or Ollama may be gone.
            self.server.look_now();
        });
    }
}

/// Below the numbers of the memory, on every screen
#[component]
pub fn FreeMemoryButton() -> Element {
    let texts = use_context::<AppState>().texts();
    let freeing = use_context::<FreeingState>();

    rsx! {
        div { class: "free-memory",
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                onclick: move |_| freeing.open(),
                {texts.free_memory}
            }
        }
    }
}

/// The list of programs, and what has become of them, above every screen.
#[component]
pub fn ProgramsToClose() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let freeing = use_context::<FreeingState>();
    let mut place: Place = use_signal(|| None);
    let is_shown = Front::now() == Some(Front::Programs);

    let step = freeing.step.read();
    let content = step.as_ref().filter(|_| is_shown).map(|step| match step {
        Step::Looking => (
            "looking",
            rsx! { p { id: "programs", {texts.looking_for_programs} } },
        ),
        Step::Choice { programs, .. } if programs.is_empty() => (
            "nothing",
            rsx! {
                p { id: "programs", {texts.nothing_to_close} }
                div { class: "buttons", CloseButton { place } }
            },
        ),
        Step::Choice { programs, chosen } => (
            "choice",
            rsx! { Choice { programs: programs.clone(), chosen: chosen.clone(), place } },
        ),
        Step::Closing(names) => (
            "closing",
            // Read out when it changes
            rsx! { p { id: "programs", role: "status", {(texts.waiting_for_programs)(&names.join(", "))} } },
        ),
        Step::Done(Closed { closed, still_open, used }) => (
            "done",
            rsx! {
                div { id: "programs", class: "result",
                    if *closed > 0 {
                        p {
                            {(texts.programs_closed)(*closed)}
                            if let Some((before, after)) = used {
                                " "
                                {(texts.memory_in_use)(&language.size(*before), &language.size(*after))}
                            }
                        }
                    }
                    if !still_open.is_empty() {
                        p { {(texts.programs_still_open)(&still_open.join(", "))} }
                    }
                }
                div { class: "buttons", CloseButton { place } }
            },
        ),
    });

    rsx! {
        // Gets the keyboard focus when the list disappears.
        div { tabindex: "-1", onmounted: move |event| place.set(Some(event.data())),
            if let Some((step, content)) = content {
                div {
                    // Another step is another box, so VoiceOver reads it too.
                    key: "{step}",
                    class: "notice info question",
                    role: "group",
                    aria_labelledby: "programs",
                    tabindex: "-1",
                    onkeydown: move |event| {
                        if event.key() == Key::Escape {
                            focus(place);
                            freeing.close();
                        }
                    },
                    onmounted: move |event| focus_on(event.data()),
                    {content}
                }
            }
        }
    }
}

#[component]
fn CloseButton(place: Place) -> Element {
    let texts = use_context::<AppState>().texts();
    let freeing = use_context::<FreeingState>();
    rsx! {
        button {
            r#type: "button",
            class: "button",
            tabindex: "0",
            onclick: move |_| {
                focus(place);
                freeing.close();
            },
            {texts.close}
        }
    }
}

#[component]
fn Choice(programs: Vec<Program>, chosen: BTreeSet<String>, place: Place) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let freeing = use_context::<FreeingState>();
    let paths = use_context::<Paths>();

    let sizes = programs
        .iter()
        .filter(|program| chosen.contains(&program.id))
        .map(|program| program.footprint);
    let sum = language.size(sizes.sum());
    let (in_dock, in_background): (Vec<&Program>, Vec<&Program>) =
        programs.iter().partition(|program| program.is_in_dock);
    let parts = [
        (texts.programs_in_dock, None, in_dock),
        (
            texts.programs_in_background,
            Some(texts.programs_in_background_hint),
            in_background,
        ),
    ];
    let parts = parts.into_iter().filter(|(_, _, list)| !list.is_empty());

    rsx! {
        div {
            p { id: "programs", strong { {texts.which_programs} } }
            p { class: "hint", {texts.which_programs_hint} }
        }
        div { class: "programs",
            for (title, hint, list) in parts {
                fieldset { key: "{title}",
                    legend { {title} }
                    if let Some(hint) = hint {
                        p { class: "hint", {hint} }
                    }
                    for program in list {
                        label { key: "{program.id}", class: "check",
                            input {
                                r#type: "checkbox",
                                tabindex: "0",
                                aria_label: "{program.name}, {language.size(program.footprint)}",
                                checked: chosen.contains(&program.id),
                                onchange: {
                                    let id = program.id.clone();
                                    move |_| freeing.choose(&id)
                                },
                            }
                            span { class: "program",
                                {program.name.clone()}
                                if let Some(path) = &program.path {
                                    span { class: "hint", {paths.short(path)} }
                                }
                            }
                            span { class: "numbers", {language.size(program.footprint)} }
                        }
                    }
                }
            }
        }
        div { class: "buttons",
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                onclick: move |_| {
                    focus(place);
                    freeing.close();
                },
                {texts.cancel}
            }
            button {
                r#type: "button",
                class: "button primary",
                tabindex: "0",
                disabled: chosen.is_empty(),
                onclick: move |_| freeing.close_programs(),
                {texts.close_programs}
            }
            // Read out after every change
            p { class: "hint", role: "status", {(texts.chosen_programs)(chosen.len(), &sum)} }
        }
    }
}

#[cfg(test)]
mod tests;
