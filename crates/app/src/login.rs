//! "Open at login" in the settings. The switch always shows what the file and macOS say, and never
//! what somebody has clicked.

use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use llm_core::i18n::Texts;
use llm_core::login::{Entry, Login, LoginError, Look, Opens, Place};
use llm_core::paths::Paths;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use crate::server::{Place as Focus, ServerAccess, focus};
use crate::state::{AppState, signal, value};
use crate::window::WindowState;

#[derive(Clone, Copy)]
pub struct LoginState {
    login: CopyValue<Login>,
    /// `None` until the first answer, so the switch never shows a guess
    look: Signal<Option<Look>>,
    /// Between a click and what has become of it
    is_busy: CopyValue<bool>,
    /// Counts looks and clicks. An answer from before the last one says nothing any more.
    turn: CopyValue<u32>,
    /// Why the last click changed nothing
    problem: Signal<Option<LoginError>>,
}

impl LoginState {
    pub fn new(login: Login) -> Self {
        Self {
            login: value(login),
            look: signal(None),
            is_busy: value(false),
            turn: value(0),
            problem: signal(None),
        }
    }

    fn next_turn(mut self) -> u32 {
        let next = self.turn.peek().wrapping_add(1);
        self.turn.set(next);
        next
    }

    async fn refresh(mut self) {
        let turn = self.next_turn();
        let login = self.login.peek().clone();
        let look = spawn_blocking(move || login.look()).await;
        if *self.turn.peek() != turn {
            return;
        }
        match look {
            Ok(look) if self.look.peek().as_ref() != Some(&look) => self.look.set(Some(look)),
            Ok(_) => {}
            Err(error) => error!("open at login: {error}"),
        }
    }

    /// Switches it on or off. An entry that leads somewhere else is corrected by switching it on.
    fn switch(mut self, on: bool) {
        if self.is_busy.replace(true) {
            return;
        }
        self.next_turn();
        info!("open at login: {}", if on { "on" } else { "off" });
        self.problem.set(None);
        let login = self.login.peek().clone();
        // Not `spawn`: it has to end also if somebody leaves the settings.
        spawn_forever(async move {
            let change = move || {
                if on {
                    login.switch_on()
                } else {
                    login.switch_off()
                }
            };
            let result = spawn_blocking(change).await;
            // Whatever has happened, only the file counts.
            self.refresh().await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    error!("open at login: {error}");
                    self.problem.set(Some(error));
                }
                Err(error) => error!("open at login: {error}"),
            }
            self.is_busy.set(false);
        });
    }
}

/// What there is to say about the state, and whether something is wrong with it
fn explain(look: &Look, texts: &Texts, paths: &Paths, file: &str) -> Option<(String, bool)> {
    let short = |path: &std::path::Path| paths.short(path);
    let bad = |text: String| Some((text, true));
    let good = |text: String| Some((text, false));
    match &look.entry {
        Entry::Foreign => bad((texts.login_foreign)(file)),
        Entry::Unreadable(_) => bad((texts.login_unreadable)(file)),
        Entry::Own {
            app,
            opens: Opens::Nothing,
            ..
        } => bad((texts.login_app_gone)(&short(app))),
        Entry::Own {
            is_switched_off: true,
            ..
        } => bad(texts.login_switched_off.to_owned()),
        Entry::Own {
            app,
            opens: Opens::OtherCopy,
            ..
        } => good((texts.login_other_copy)(&short(app))),
        Entry::Own { .. } => good(texts.login_where.to_owned()),
        Entry::None => match &look.place {
            Place::Installed(_) => None,
            Place::Elsewhere(app) => good((texts.login_wrong_folder)(&short(app))),
            Place::NoApp => good(texts.login_needs_app.to_owned()),
        },
    }
}

#[component]
pub fn OpenAtLogin() -> Element {
    let app = use_context::<AppState>();
    let texts = app.texts();
    let paths = use_context::<Paths>();
    let state = use_context::<LoginState>();
    let window = use_context::<WindowState>();
    let pace = use_context::<ServerAccess>().pace;
    use_future(move || async move {
        loop {
            // System Settings or the Finder may have changed something in the meantime. The first look
            // does not wait for the window, so the switch is there as soon as anybody sees it.
            let is_wanted = window.is_seen() || state.look.peek().is_none();
            if is_wanted && !*state.is_busy.peek() {
                state.refresh().await;
            }
            sleep(pace.visible).await;
        }
    });

    let mut switch: Focus = use_signal(|| None);

    let look = state.look.read();
    let Some(look) = look.as_ref() else {
        return rsx! {};
    };
    let is_on = look.is_on();
    let file = paths.short(state.login.peek().file());
    let message = explain(look, texts, &paths, &file);
    let detail = match &look.entry {
        Entry::Unreadable(error) => Some(error.clone()),
        _ => None,
    };
    let problem = state.problem.read();
    let problem = problem.as_ref().map(|problem| {
        let detail = match problem {
            LoginError::File { source, .. } => source.to_string(),
            other => other.to_string(),
        };
        ((texts.login_not_changed)(&file), detail)
    });

    rsx! {
        div { class: "login",
            label { class: "check",
                input {
                    id: "open-at-login",
                    r#type: "checkbox",
                    tabindex: "0",
                    aria_describedby: "login-hint login-state",
                    checked: is_on,
                    disabled: !look.can_change(),
                    onmounted: move |event| switch.set(Some(event.data())),
                    // The page must not move the switch by itself: it would stay there if the file
                    // cannot be written.
                    onclick: move |event| {
                        event.prevent_default();
                        state.switch(!is_on);
                    },
                }
                {texts.open_at_login}
            }
            p { id: "login-hint", class: "hint", {texts.open_at_login_hint} }
            // Always present, so screen readers announce what changes.
            div { id: "login-state", role: "status",
                if let Some((text, is_bad)) = message {
                    p { class: if is_bad { "wrong" } else { "hint" }, {text} }
                }
                if let Some(detail) = detail {
                    p { class: "technical", {detail} }
                }
                if look.can_correct() {
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| {
                            // The button disappears.
                            focus(switch);
                            state.switch(true);
                        },
                        {texts.login_correct}
                    }
                }
                if let Some((text, detail)) = problem {
                    p { class: "wrong", {text} }
                    p { class: "technical", {detail} }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
