//! The memory of this Mac in the window: at the bottom of the sidebar, in the details of a model
//! that could be started, and in a notice while a model runs and the memory is almost full.

use dioxus::prelude::*;
use llm_core::i18n::Texts;
use llm_core::memory::{Judgement, Verdict};
use llm_core::model::Source;
use llm_core::system::{Memory, Pressure, RAISE_LIMIT, Room, Sample, better_limit};
use tokio::time::sleep;

use crate::freeing::FreeingState;
use crate::models::{ModelsState, RemovalState};
use crate::server::{End, EndButton, Host, Pace, Place, ServerState, focus};
use crate::state::{AppState, Screen, signal};
use crate::window::WindowState;

/// Whether the notice about the full memory is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alarm {
    Off,
    On,
    /// The user has read it. It only comes back after the memory was fine again, or for another
    /// model.
    Closed,
}

#[derive(Clone, Copy)]
pub struct MemoryState {
    server: ServerState,
    source: Signal<Memory>,
    sample: Signal<Sample>,
    alarm: Signal<Alarm>,
}

impl MemoryState {
    pub fn new(source: Memory, server: ServerState) -> Self {
        let sample = source.sample();
        Self {
            server,
            source: signal(source),
            sample: signal(sample),
            alarm: signal(Alarm::Off),
        }
    }

    /// Looks at the memory again and again, but less often while nobody can see the window.
    pub fn use_watcher(self, visible: ReadSignal<bool>, pace: Pace) {
        // Starts again when the window appears, so nobody sees old numbers.
        use_resource(move || async move {
            let pause = if visible() { pace.visible } else { pace.hidden };
            loop {
                // Only some system calls, which take microseconds. Another thread would cost more.
                self.look();
                sleep(pause).await;
            }
        });
    }

    pub fn look(self) {
        let sample = self.source.peek().sample();
        self.show(sample);
    }

    /// Whether the memory is almost full and the user has not closed the notice about it.
    pub fn is_alarming(self) -> bool {
        (self.alarm)() == Alarm::On
    }

    pub fn show(mut self, sample: Sample) {
        let before = *self.sample.peek();
        if sample.pressure != before.pressure {
            info!("memory pressure: {:?}", sample.pressure);
        }
        if sample != before {
            self.sample.set(sample);
        }

        let alarm = *self.alarm.peek();
        let next = match sample.pressure {
            // Loading a model fills the memory for a moment, and that is no reason to worry.
            _ if !self.server.is_model_ready() => Alarm::Off,
            Some(Pressure::Critical) if alarm == Alarm::Off => Alarm::On,
            Some(Pressure::Normal) => Alarm::Off,
            // Between critical and normal, it stays as it is. Else the notice would come and go
            // every other second when the pressure is just at the edge.
            _ => alarm,
        };
        if next != alarm {
            self.alarm.set(next);
        }
    }
}

/// What is most important right now. There is only room for one of these messages, and all others
/// above the list of models wait until it is gone.
///
/// 1. What happens when the window is closed or the app is quit: the user has just asked for it, and
///    an answer can end everything else. Shown on every screen.
/// 2. The programs that can be closed to free memory: the user has just asked for them, perhaps because
///    of one of the next two, which come back afterwards. On every screen, like the button for it.
/// 3. The question of a start or stop: the user is in the middle of it, and it already says how
///    much memory is missing.
/// 4. The memory is almost full: the only message that gets worse by waiting.
/// 5. What has become of a deletion: the user has just asked for it, and it offers the way back. Not
///    before the memory, because nothing is lost by waiting.
/// 6. Why the last start failed, together with the notice about the two lists, because the first one
///    may refer to the second.
///
/// What becomes of a download is never above a screen: it is in the list of downloads, and the
/// sidebar of every screen leads there. Only the message that there is no such list waits here too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Front {
    Window,
    Programs,
    Question,
    FullMemory,
    Removal,
}

impl Front {
    /// Call while drawing: whoever asks is drawn again when the answer changes.
    pub fn now() -> Option<Self> {
        let screen = use_context::<AppState>().screen;
        let server = use_context::<ServerState>();
        let models = use_context::<ModelsState>();
        let memory = use_context::<MemoryState>();
        if use_context::<WindowState>().has_message() {
            return Some(Self::Window);
        }
        if use_context::<FreeingState>().is_open() {
            return Some(Self::Programs);
        }
        if server.consent.read().is_some() && screen() == Screen::Models {
            return Some(Self::Question);
        }
        let runs = || {
            let list = models.list.read();
            matches!(server.views(&list.entries()).main.end(), Some(End::Stop(_)))
        };
        if memory.is_alarming() && runs() {
            return Some(Self::FullMemory);
        }
        let has_note = use_context::<RemovalState>().has_note();
        (has_note && screen() == Screen::Models).then_some(Self::Removal)
    }
}

fn pressure_word(pressure: Option<Pressure>, texts: &Texts) -> &'static str {
    match pressure {
        Some(Pressure::Normal) => texts.pressure_normal,
        Some(Pressure::High) => texts.pressure_high,
        Some(Pressure::Critical) => texts.pressure_critical,
        None => texts.unknown,
    }
}

/// The last lines of the sidebar. Always the same three, so nothing above them moves.
#[component]
pub fn MemoryStatus() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let memory = use_context::<MemoryState>();
    let Sample {
        free_percent,
        pressure,
        swap,
        ..
    } = (memory.sample)();

    let word = pressure_word(pressure, texts);
    let color = match pressure {
        Some(Pressure::High) => "high",
        Some(Pressure::Critical) => "critical",
        Some(Pressure::Normal) | None => "",
    };
    let unknown = || texts.unknown.to_owned();
    let free = free_percent.map_or_else(unknown, |percent| format!("{percent} %"));
    // Always in GB: a change of the unit would look like a jump.
    let used = |bytes: u64| format!("{} GB", language.decimal(bytes as f64 / 1e9, 1));
    let swap = swap.map_or_else(unknown, |swap| used(swap.used));

    rsx! {
        section { class: "memory", aria_label: texts.ram,
            h2 { aria_hidden: "true", {texts.ram} }
            dl {
                div { title: texts.ram_free_hint,
                    dt { {texts.ram_free} }
                    dd { {free} }
                }
                div {
                    dt { {texts.pressure} }
                    dd { class: color, {word} }
                }
                div {
                    dt { {texts.swap} }
                    dd { {swap} }
                }
            }
            // Read out when it changes, and only this: the numbers change all the time.
            p { class: "only-spoken", role: "status", {(texts.pressure_is)(word)} }
        }
    }
}

/// Nothing is stopped without a click.
#[component]
pub fn MemoryNotice() -> Element {
    let texts = use_context::<AppState>().texts();
    let memory = use_context::<MemoryState>();
    let server = use_context::<ServerState>();
    let models = use_context::<ModelsState>();
    let mut alarm = memory.alarm;
    let mut place: Place = use_signal(|| None);

    let is_shown = Front::now() == Some(Front::FullMemory);
    let view = is_shown.then(|| server.views(&models.list.read().entries()).main);
    let shown = view.and_then(|view| Some((view.end()?, view.name)));

    rsx! {
        // Gets the keyboard focus when the notice disappears. Always present, so screen readers
        // announce a message that appears later.
        div {
            role: "status",
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            if let Some((end, name)) = shown {
                div { class: "notice",
                    p { {(texts.ram_critical)(name.as_deref().unwrap_or(texts.the_model))} }
                    div { class: "buttons",
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            onclick: move |_| {
                                focus(place);
                                alarm.set(Alarm::Closed);
                            },
                            {texts.close}
                        }
                        EndButton { end, name, near: place }
                    }
                }
            }
        }
    }
}

/// Whether the model has room at this moment, next to the verdict, which does not depend on it.
#[component]
pub fn RoomNow(id: String, judgement: Judgement) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let memory = use_context::<MemoryState>();
    let server = use_context::<ServerState>();
    let models = use_context::<ModelsState>();
    let overview = models.overview.read();
    let Some(model) = overview.as_ref().and_then(|overview| overview.model(&id)) else {
        return rsx! {};
    };
    let views = server.views(&models.list.read().entries());
    // It is there already, or this app cannot start it.
    if !views.of(model).is_empty() || model.source == Source::Ollama {
        return rsx! {};
    }

    let sample = (memory.sample)();
    let room = match judgement.verdict {
        // More free memory would not help.
        Verdict::TooBig => None,
        _ => server
            .leaving()
            .map(|leaving| match sample.room_for(judgement.need, leaving) {
                Room::Enough => texts.room_enough.to_owned(),
                Room::Short(short) => (texts.room_short)(&language.size(short.missing)),
                Room::Unknown => texts.room_unknown.to_owned(),
            }),
    };
    let swap = sample
        .much_swap()
        .map(|used| (texts.much_swap)(&language.size(used)));
    let limit = judgement.limit.and_then(|limit| {
        let better = better_limit(limit, sample.ram)?;
        Some((texts.low_limit)(
            &language.size(limit.bytes),
            &language.size(better),
        ))
    });
    let in_ollama = views.rest.iter().filter_map(|view| match &view.host {
        Host::Ollama(model) => {
            let loaded = (texts.is_loaded_in)(&model.name, "Ollama");
            Some(format!("{loaded} {}", (texts.ollama_hint)(&model.name)))
        }
        _ => None,
    });

    rsx! {
        div { class: "room",
            if let Some(room) = room {
                p { {room} }
            }
            for line in in_ollama {
                p { class: "hint", {line} }
            }
            if let Some(swap) = swap {
                p { class: "hint", {swap} }
            }
            if let Some(limit) = limit {
                p { class: "hint", {limit} " " code { {RAISE_LIMIT} } }
            }
        }
    }
}
