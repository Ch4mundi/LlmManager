//! What the window shows about the downloads: the list on the Find screen, one of them in the
//! sidebar of every screen, the button next to each version, and a line on the Models screen.

use dioxus::prelude::*;
use llm_core::download::{Download, Id, OpenError, Order, Phase, Problem};
use llm_core::hugging_face::HuggingFaceError;
use llm_core::i18n::{Language, Texts};
use llm_core::memory::{Judgement, Verdict};
use llm_core::model::{Format, Status};
use llm_core::overview::Overview;
use llm_core::paths::Paths;
use llm_core::zsh_sync;

use super::entry::NotAdded;
use super::{DownloadsState, Kind, Wanted, percent};
use crate::find::{FindState, error_text, technical};
use crate::models::{self, ListState, ModelsState};
use crate::parts::limit_size;
use crate::server::{Place, ServerState, focus, focus_on};
use crate::state::{AppState, Screen};
use crate::status::Front;

const DAY: u64 = 24 * 60 * 60;

/// `9,7 GB von 21,5 GB · 48,2 MB/s · noch 7 Min.`, without the percentage
fn numbers(download: &Download, language: Language) -> Vec<String> {
    let texts = language.texts();
    let size = language.size(download.size_bytes);
    if matches!(download.phase, Phase::Done | Phase::Checking { .. }) || download.loaded_bytes == 0
    {
        return vec![size];
    }
    let mut parts = vec![(texts.size_of)(
        &language.size(download.loaded_bytes),
        &size,
    )];
    if download.phase == Phase::Loading {
        let speed = download.bytes_per_second;
        parts.extend(speed.map(|speed| format!("{}/s", language.size(speed))));
        parts.extend(time_left(download, language));
    }
    parts
}

fn time_left(download: &Download, language: Language) -> Option<String> {
    let texts = language.texts();
    let left = download.time_left?;
    // Nobody needs it more exactly, and the days have another ending there in German.
    let left = if left.as_secs() >= DAY {
        texts.more_than_a_day.to_owned()
    } else {
        language.duration(left)
    };
    Some((texts.time_left)(&left))
}

fn percent_text(download: &Download) -> Option<String> {
    let has_percent = match Kind::of(download) {
        Kind::Done | Kind::Waiting => false,
        Kind::Checking => true,
        _ => download.loaded_bytes > 0,
    };
    has_percent.then(|| format!("{} %", percent(download)))
}

/// Why it does not load right now, or what helps
fn reason(download: &Download, language: Language, paths: &Paths) -> Option<String> {
    let texts = language.texts();
    Some(match &download.phase {
        Phase::Waiting => texts.waits_for_turn.to_owned(),
        Phase::NoConnection(error) => {
            let why = match error {
                HuggingFaceError::TooManyRequests { .. } => texts.waits_busy,
                HuggingFaceError::Server(_) => texts.waits_server,
                _ => texts.waits_offline,
            };
            format!("{why} {}", texts.goes_on_itself)
        }
        Phase::Paused(None) => texts.paused_hint.to_owned(),
        Phase::Paused(Some(problem)) | Phase::Failed(problem) => {
            problem_text(problem, language, paths)
        }
        Phase::Loading | Phase::Checking { .. } | Phase::Done => return None,
    })
}

/// What has happened and what helps
pub(super) fn problem_text(problem: &Problem, language: Language, paths: &Paths) -> String {
    let texts = language.texts();
    match problem {
        Problem::HuggingFace(error) => return error_text(error, language),
        Problem::OtherSize(_) => texts.why_other_size,
        Problem::WrongChecksum(_) => texts.why_wrong_checksum,
        Problem::OtherContent(path) => return (texts.why_other_content)(&paths.short(path)),
        Problem::ForeignPart(path) => return (texts.why_foreign_part)(&paths.short(path)),
        Problem::SymbolicLink(path) => return (texts.why_link)(&paths.short(path)),
        Problem::NoFolder(path) => return (texts.why_no_folder)(&paths.short(path)),
        Problem::UnsuitableDisk => texts.why_unsuitable_disk,
        Problem::DiskFull { needed, free } => {
            return (texts.disk_full)(
                &language.size(needed.saturating_sub(*free)),
                &language.size(*needed),
                &language.size(*free),
            );
        }
        Problem::AlreadyListed(_) => texts.why_already_listed,
        Problem::NotPossible(_) => texts.why_not_downloadable,
        Problem::System(_) => texts.why_system,
    }
    .to_owned()
}

/// What a program has said, always in English
fn details_of(problem: &Problem) -> Option<String> {
    match problem {
        Problem::HuggingFace(error) => technical(error),
        Problem::OtherSize(file) | Problem::WrongChecksum(file) => Some(file.clone()),
        Problem::NotPossible(message) | Problem::System(message) => Some(message.clone()),
        _ => None,
    }
}

#[component]
fn Technical(text: String) -> Element {
    let texts = use_context::<AppState>().texts();
    rsx! {
        details {
            summary { tabindex: "0", {texts.technical_details} }
            p { class: "technical", lang: "en", {text} }
        }
    }
}

/// The word above it says what it is about, and VoiceOver reads both.
#[component]
fn Progress(download: Download) -> Element {
    let texts = use_context::<AppState>().texts();
    let kind = Kind::of(&download);
    let percent = percent(&download);
    let color = if kind.is_active() { "moving" } else { "still" };

    rsx! {
        div {
            class: "meter",
            role: "progressbar",
            aria_label: format!("{}: {}", kind.word(texts), download.name),
            aria_valuemin: "0",
            aria_valuemax: "100",
            aria_valuenow: "{percent}",
            aria_valuetext: "{percent} %",
            div { class: color, style: "width: {percent}%" }
        }
    }
}

fn color(kind: Kind) -> &'static str {
    match kind {
        Kind::Loading | Kind::Checking => "working",
        Kind::Done => "on",
        Kind::Failed | Kind::Stopped => "bad",
        Kind::Waiting | Kind::Offline | Kind::Paused => "off",
    }
}

/// In the sidebar of every screen, as long as there is something to say.
#[component]
pub fn DownloadStatus() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let downloads = use_context::<DownloadsState>();
    let mut screen = state.screen;
    let current = downloads.current();
    let others = {
        let list = downloads.list.read();
        let is_other = |download: &&Download| {
            let is_current = current.as_ref().is_some_and(|own| own.id == download.id);
            !is_current && Kind::of(download) != Kind::Done
        };
        list.iter().filter(is_other).count()
    };

    rsx! {
        // Always present, so screen readers announce what appears later. Only the phase: the numbers
        // would never be quiet again.
        p { class: "only-spoken", role: "status",
            if let Some(download) = &current {
                {format!("{}: {}", Kind::of(download).word(texts), download.name)}
            }
        }
        if let Some(download) = current {
            section { class: "server download", aria_label: texts.downloads_title,
                h2 { aria_hidden: "true", {texts.downloads_title} }
                p { class: "server-state {color(Kind::of(&download))}",
                    {Kind::of(&download).word(texts)}
                }
                p { class: "server-name", {download.name.clone()} }
                if Kind::of(&download) != Kind::Done {
                    Progress { download: download.clone() }
                    p { class: "server-name hint",
                        for (index , part) in sidebar_numbers(&download, language).into_iter().enumerate() {
                            if index > 0 {
                                " · "
                            }
                            span { class: "whole", {part} }
                        }
                    }
                }
                if let Phase::Paused(Some(Problem::DiskFull { needed, free })) = &download.phase {
                    p { class: "server-name hint",
                        {(texts.disk_short)(&language.size(needed.saturating_sub(*free)))}
                    }
                }
                if others > 0 {
                    p { class: "server-name hint", {(texts.more_downloads)(others)} }
                }
                if screen() != Screen::Find {
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        aria_label: texts.show_download,
                        onclick: move |_| screen.set(Screen::Find),
                        {texts.show}
                    }
                }
            }
        }
    }
}

/// `45 %`, `48,2 MB/s` and `noch 7 Min.`
fn sidebar_numbers(download: &Download, language: Language) -> Vec<String> {
    let mut parts = Vec::from_iter(percent_text(download));
    if download.phase == Phase::Loading {
        let speed = download.bytes_per_second;
        parts.extend(speed.map(|speed| format!("{}/s", language.size(speed))));
        parts.extend(time_left(download, language));
    }
    if parts.is_empty() {
        parts.push(language.size(download.size_bytes));
    }
    parts
}

/// All downloads, on the Find screen
#[component]
pub fn DownloadList() -> Element {
    let texts = use_context::<AppState>().texts();
    let downloads = use_context::<DownloadsState>();
    let mut place: Place = use_signal(|| None);
    let list = downloads.list.read();
    // One message at a time above the screens.
    let error = downloads.open_error().filter(|_| Front::now().is_none());

    rsx! {
        div { role: "status",
            if let Some(error) = error {
                NotOpen { error }
            }
        }
        // Gets the keyboard focus when a button disappears.
        div { tabindex: "-1", onmounted: move |event| place.set(Some(event.data())),
            if !list.is_empty() {
                section { class: "download-list", aria_labelledby: "downloads-title",
                    h2 { id: "downloads-title", {texts.downloads_title} }
                    ul {
                        for download in list.iter() {
                            li { key: "{download.id.0}",
                                Card { download: download.clone(), place }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn NotOpen(error: OpenError) -> Element {
    let texts = use_context::<AppState>().texts();
    let downloads = use_context::<DownloadsState>();
    let (text, details) = match &error {
        OpenError::Busy => (texts.downloads_busy, None),
        OpenError::Journal(error) => (texts.downloads_damaged, Some(error.to_string())),
        OpenError::System(error) => (texts.downloads_not_open, Some(error.clone())),
    };
    rsx! {
        div { class: "notice",
            div { class: "problem",
                p { {text} }
                if let Some(text) = details {
                    Technical { text }
                }
            }
            button {
                r#type: "button",
                class: "button",
                tabindex: "0",
                onclick: move |_| downloads.open_again(),
                {texts.try_again}
            }
        }
    }
}

#[component]
fn Card(download: Download, place: Place) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let downloads = use_context::<DownloadsState>();
    let mut asks = use_signal(|| false);
    let (id, kind) = (download.id, Kind::of(&download));
    let name = download.name.clone();
    // The answer to "Continue" is not part of the download.
    let refused = downloads.refused.read();
    let refused = refused
        .as_ref()
        .filter(|(wanted, _)| *wanted == Wanted::Download(id) && !kind.is_active());
    let problem = refused
        .map(|(_, problem)| problem)
        .or(match &download.phase {
            Phase::Paused(problem) => problem.as_ref(),
            Phase::Failed(problem) => Some(problem),
            _ => None,
        });
    let text = match refused {
        Some((_, problem)) => Some(problem_text(problem, language, &paths)),
        None => reason(&download, language, &paths),
    };
    let mut line = Vec::from_iter(percent_text(&download));
    line.extend(numbers(&download, language));
    let is_asking = downloads.asking.read().is_some();
    // One button for both, so the keyboard focus stays on it.
    let (label, spoken) = if kind.is_active() {
        (texts.pause, (texts.pause_download)(&name))
    } else {
        (texts.go_on, (texts.continue_download)(&name))
    };
    let has_content = download.loaded_bytes > 0;

    rsx! {
        div { class: "card",
            div { class: "about",
                p { class: "card-title",
                    strong { title: download.repo.to_string(), {name.clone()} }
                    span { class: "server-state {color(kind)}", {kind.word(texts)} }
                }
                p { class: "numbers", {line.join(" · ")} }
                if kind != Kind::Done {
                    Progress { download: download.clone() }
                }
            }
            if kind == Kind::Done {
                Finished { download: download.clone(), place }
            } else {
                div { class: "buttons",
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        aria_label: spoken,
                        disabled: is_asking && !kind.is_active(),
                        onclick: move |_| {
                            if kind.is_active() {
                                downloads.pause(id);
                            } else {
                                downloads.resume(id);
                            }
                        },
                        {label}
                    }
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        aria_label: (texts.cancel_download)(&name),
                        onclick: move |_| {
                            if has_content {
                                asks.set(true);
                            } else {
                                focus(place);
                                downloads.cancel(id);
                            }
                        },
                        {texts.cancel}
                    }
                }
                if let Some(text) = text {
                    div { class: "card-more", role: "status",
                        p { class: if problem.is_some() { "wrong" } else { "hint" }, {text} }
                        if let Some(text) = problem.and_then(details_of) {
                            Technical { text }
                        }
                    }
                }
                if asks() {
                    Ask {
                        id: "cancel-{id.0}",
                        lines: vec![(texts.cancel_download_question)(
                            &name,
                            &language.size(download.loaded_bytes),
                        )],
                        no: texts.keep_download,
                        yes: texts.cancel_and_delete,
                        onanswer: move |is_yes| {
                            focus(place);
                            asks.set(false);
                            if is_yes {
                                downloads.cancel(id);
                            }
                        },
                    }
                }
            }
        }
    }
}

/// A question right where the click was. The first button changes nothing, like Escape.
#[component]
fn Ask(
    id: String,
    lines: Vec<String>,
    no: &'static str,
    yes: &'static str,
    onanswer: EventHandler<bool>,
) -> Element {
    rsx! {
        div {
            id: "{id}-box",
            class: "notice question",
            role: "group",
            aria_labelledby: id.clone(),
            tabindex: "-1",
            onkeydown: move |event| {
                if event.key() == Key::Escape {
                    // The details around it would close too.
                    event.stop_propagation();
                    onanswer.call(false);
                }
            },
            // VoiceOver reads the question when it gets the focus.
            onmounted: move |event| focus_on(event.data()),
            div { id,
                for line in lines {
                    p { {line} }
                }
            }
            div { class: "buttons",
                for (label , is_yes) in [(no, false), (yes, true)] {
                    button {
                        r#type: "button",
                        class: "button",
                        tabindex: "0",
                        onclick: move |_| onanswer.call(is_yes),
                        {label}
                    }
                }
            }
        }
    }
}

/// What has become of a finished download
#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    /// Nobody has looked at the models yet.
    Unknown,
    Adding,
    /// As soon as another model has started or stopped
    Delayed,
    NotAdded(NotAdded),
    /// Key of the entry, and whether the terminal commands know it too
    InList(String, bool),
    NoEntry,
    ReadyInLmStudio,
    /// LM Studio has to give it a name first.
    NoName,
    /// LM Studio runs, and still there is none.
    NoUniqueName,
    FilesGone,
}

/// The id of the model as the scan writes it, and what can be said about it
fn outcome(
    download: &Download,
    downloads: DownloadsState,
    models: ModelsState,
    server: ServerState,
) -> (Option<String>, Outcome) {
    let overview = models.overview.read();
    let list = models.list.read();
    let mut found = overview.iter().flat_map(|overview| &overview.scan.models);
    let model = found.find(|model| {
        model.id.eq_ignore_ascii_case(&download.model_id) && model.status == Status::Ready
    });
    let id = model.map(|model| model.id.clone());
    if let Some(error) = downloads.not_added.read().get(&download.id) {
        return (id, Outcome::NotAdded(error.clone()));
    }
    if *downloads.delayed.read() == Some(download.id) {
        return (id, Outcome::Delayed);
    }
    let ListState::Open(start_list) = &*list else {
        let is_settled = downloads.is_settled(download);
        let outcome = if is_settled {
            Outcome::Unknown
        } else {
            Outcome::Adding
        };
        return (id, outcome);
    };
    if !downloads.is_settled(download) {
        return (id, Outcome::Adding);
    }
    let Some(model) = model else {
        let is_looking = overview.is_none() || (models.refreshing)();
        let outcome = if is_looking {
            Outcome::Unknown
        } else {
            Outcome::FilesGone
        };
        return (id, outcome);
    };
    let outcome = match (model.format, start_list.main_entry(model)) {
        (Format::Gguf, Some(configured)) => {
            let look = models.sync.look.read();
            let is_same = look
                .as_ref()
                .is_some_and(|look| look.state == zsh_sync::State::Same);
            Outcome::InList(configured.entry.key.clone(), is_same)
        }
        (Format::Gguf, None) if (models.refreshing)() => Outcome::Adding,
        (Format::Gguf, None) => Outcome::NoEntry,
        (Format::Mlx, None) if model.lms_key.is_none() => {
            if server.is_lm_studio_running() && !(models.refreshing)() {
                Outcome::NoUniqueName
            } else {
                Outcome::NoName
            }
        }
        (Format::Mlx, _) => Outcome::ReadyInLmStudio,
    };
    (id, outcome)
}

impl Outcome {
    fn text(&self, texts: &Texts) -> String {
        match self {
            Self::Unknown => "…",
            Self::Adding => texts.is_being_added,
            Self::Delayed => texts.is_added_later,
            Self::NotAdded(NotAdded::FilesGone) | Self::FilesGone => texts.files_are_gone,
            Self::NotAdded(NotAdded::List(_)) => texts.not_added,
            Self::InList(key, true) => return (texts.is_in_list)(key),
            Self::InList(key, false) => return (texts.is_in_app_list)(key),
            Self::NoEntry => texts.has_no_entry,
            Self::ReadyInLmStudio => texts.ready_in_lm_studio,
            Self::NoName => texts.name_comes_later,
            Self::NoUniqueName => texts.mlx_without_key,
        }
        .to_owned()
    }
}

/// The buttons and the text of a download that is done
#[component]
fn Finished(download: Download, place: Place) -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let paths = use_context::<Paths>();
    let downloads = use_context::<DownloadsState>();
    let models = use_context::<ModelsState>();
    let server = use_context::<ServerState>();
    let mut screen = state.screen;
    let (id, name) = (download.id, download.name.clone());
    let (model, outcome) = outcome(&download, downloads, models, server);

    let can_add = matches!(
        outcome,
        Outcome::NoEntry | Outcome::NotAdded(NotAdded::List(_))
    );
    // Until then, the end of the app must not lose the download.
    let can_clear = !matches!(
        outcome,
        Outcome::Unknown | Outcome::Adding | Outcome::Delayed
    );
    let views = server.views(&models.list.read().entries());
    let wish = model.as_ref().and_then(|id| models.wish_for(id));
    let wish = wish.filter(|wish| {
        // It runs already, or it was started with one of its entries.
        !can_add && !server.runs(&wish.entry)
    });
    let can_start = wish
        .as_ref()
        .is_some_and(|wish| views.can_start(&wish.entry));
    let is_wrong = matches!(outcome, Outcome::NotAdded(_) | Outcome::FilesGone);
    let error = match &outcome {
        Outcome::NotAdded(NotAdded::List(error)) => Some(error),
        _ => None,
    };
    let mut show = move |model: &str| {
        models.select(model);
        screen.set(Screen::Models);
    };

    rsx! {
        div { class: "buttons",
            if can_add {
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    aria_label: (texts.add_now_version)(&name),
                    onclick: move |_| {
                        focus(place);
                        downloads.add_entry(id);
                    },
                    {texts.add_now}
                }
            }
            if let (Some(wish), Some(model)) = (wish, model.clone()) {
                button {
                    r#type: "button",
                    class: "button primary",
                    tabindex: "0",
                    aria_label: (texts.start_version)(&name),
                    disabled: !can_start,
                    // What happens then, and the questions about the memory, are on that screen.
                    onclick: move |_| {
                        show(&model);
                        server.start(wish.clone());
                    },
                    {texts.start}
                }
            }
            if let Some(model) = model {
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    aria_label: (texts.show_version_in_models)(&name),
                    onclick: move |_| show(&model),
                    {texts.show_in_models}
                }
            }
            if can_clear {
                button {
                    r#type: "button",
                    class: "button",
                    tabindex: "0",
                    aria_label: (texts.clear_download)(&name),
                    onclick: move |_| {
                        focus(place);
                        downloads.cancel(id);
                    },
                    {texts.clear}
                }
            }
        }
        div { class: "card-more", role: "status",
            p { class: if is_wrong { "wrong" } else { "hint" },
                {outcome.text(texts)}
                if let Some(error) = error {
                    " "
                    {models::error_text(error, texts, &paths)}
                }
            }
            if let Some(text) = error.and_then(models::technical) {
                Technical { text }
            }
        }
    }
}

/// Next to a version of a model: the button, or how far its download is. Below it, the question
/// before the start and why nothing has started.
#[component]
pub fn Get(
    index: usize,
    label: String,
    size_bytes: u64,
    judgement: Option<Judgement>,
    place: Place,
) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let downloads = use_context::<DownloadsState>();
    let find = use_context::<FindState>();
    let models = use_context::<ModelsState>();
    let mut reasons = use_signal(Vec::<String>::new);
    let opened = find.opened.read();
    let candidate = opened
        .as_ref()
        .and_then(|opened| Some((opened, opened.versions.get(index)?)));
    let Some((opened, candidate)) = candidate else {
        return rsx! {};
    };
    let (repo, version) = (&opened.hit.repo, &candidate.version);
    let order = Order::new(&opened.hit, version);
    if let Some(download) = downloads.of_version(repo, &version.name) {
        let kind = Kind::of(&download);
        let percent = percent_text(&download);
        return rsx! {
            p { class: "get hint",
                {kind.word(texts)}
                if let Some(percent) = percent {
                    " · "
                    {percent}
                }
            }
        };
    }
    let wanted = Wanted::Version {
        repo: repo.clone(),
        name: version.name.clone(),
    };
    let refused = downloads.refused.read();
    let refused = refused.as_ref().filter(|(other, _)| *other == wanted);
    let is_asking = downloads.asking.read().is_some();
    let size = language.size(size_bytes);
    // Only if there is a reason
    let limit = models.overview.read().as_ref().and_then(Overview::limit);
    let too_big = limit.and_then(|limit| {
        let limit_text = limit_size(limit, language);
        match &judgement {
            Some(judgement) if judgement.verdict == Verdict::TooBig => {
                let need = language.estimate(judgement.need);
                Some((texts.too_big_to_download)(&label, &need, &limit_text))
            }
            Some(judgement) if judgement.verdict != Verdict::Unknown => None,
            // The check is not done yet, or it has led to nothing. The size alone says a lot.
            _ if size_bytes > limit.bytes => {
                Some((texts.larger_than_limit)(&label, &size, &limit_text))
            }
            _ => None,
        }
    });
    let unknown = candidate
        .checked
        .as_ref()
        .and_then(|checked| find.unknown_type(&checked.model));
    let unknown = unknown.map(|name| (texts.type_unknown_here)(&name));
    let why_not: Vec<String> = too_big.into_iter().chain(unknown).collect();
    let to_start = order.clone();

    rsx! {
        button {
            id: "get-{index}",
            r#type: "button",
            class: "button get",
            tabindex: "0",
            aria_label: (texts.download_version)(&label, &size),
            disabled: is_asking || !reasons.read().is_empty(),
            onclick: move |_| {
                if why_not.is_empty() {
                    focus(place);
                    downloads.start(order.clone());
                } else {
                    reasons.set(why_not.clone());
                }
            },
            {texts.download}
        }
        if !reasons.read().is_empty() {
            Ask {
                id: "ask-{index}",
                lines: {
                    let mut lines = reasons();
                    lines.push((texts.download_anyway_question)(&size));
                    lines
                },
                no: texts.cancel,
                yes: texts.download_anyway,
                onanswer: move |is_yes| {
                    focus(place);
                    reasons.write().clear();
                    if is_yes {
                        downloads.start(to_start.clone());
                    }
                },
            }
        }
        div { class: "refused", role: "status",
            if let Some((_, problem)) = refused {
                p { class: "wrong",
                    strong { {texts.not_started} }
                    " "
                    {problem_text(problem, language, &paths)}
                }
                if let Some(text) = details_of(problem) {
                    Technical { text }
                }
            }
        }
    }
}

/// On the Models screen, for files that this app is loading: how far it is and where to go on.
#[component]
pub fn OwnDownload(id: Id) -> Element {
    let state = use_context::<AppState>();
    let texts = state.texts();
    let downloads = use_context::<DownloadsState>();
    let mut screen = state.screen;
    let list = downloads.list.read();
    let Some(download) = list.iter().find(|download| download.id == id) else {
        return rsx! {};
    };
    let word = Kind::of(download).word(texts);

    rsx! {
        section { class: "part",
            h3 {
                {word}
                if let Some(percent) = percent_text(download) {
                    " · "
                    {percent}
                }
            }
            Progress { download: download.clone() }
            p { {texts.own_download} }
            div { class: "actions",
                button {
                    id: "own-download",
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
