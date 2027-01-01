//! The versions of one model: how big they are, whether they fit, and which one to take.
//!
//! The sizes are there at once, the verdicts some seconds later. Until then, nothing in the list
//! moves: the smallest version comes first, and those that are too big are folded away at the end.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use dioxus::prelude::*;
use llm_core::hugging_face::{Basis, HuggingFaceError, Installed, RemoteFile};
use llm_core::i18n::{Language, Texts};
use llm_core::memory::{Judgement, Verdict};
use llm_core::offers::{Advice, Offer, Offers};
use llm_core::overview::StartList;
use llm_core::paths::Paths;

use super::state::{Candidate, FindState, Opened, Work};
use super::{Problem, error_text, program};
use crate::downloads::{DownloadsState, Get};
use crate::models::{ListState, ModelsState};
use crate::parts::{
    Answer, Calculation, FileLine, FileList, VerdictLabel, is_small_file, limit_size,
    scroll_to_top, verdict_basis, verdict_name, what_to_do,
};
use crate::server::{Elapsed, Place, focus, focus_on};
use crate::state::AppState;

#[component]
pub fn Versions() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let find = use_context::<FindState>();
    let opened = find.opened.read();
    let Some(Opened {
        hit,
        list,
        versions,
        ..
    }) = opened.as_ref()
    else {
        return rsx! {};
    };
    let parameters = hit.parameters.map(|number| language.parameters(number));
    let mut subtitle = vec![hit.repo.owner().to_owned(), hit.format.name().to_owned()];
    subtitle.extend(parameters.map(|number| (texts.parameters)(&number)));

    rsx! {
        section {
            class: "details",
            aria_labelledby: "found-title",
            onkeydown: move |event| {
                if event.key() == Key::Escape && !event.is_composing() {
                    find.close();
                }
            },
            header {
                div {
                    h2 { id: "found-title", {hit.repo.name()} }
                    p { class: "hint", {subtitle.join(" · ")} }
                }
                button {
                    r#type: "button",
                    class: "close",
                    tabindex: "0",
                    aria_label: texts.close_details,
                    title: texts.close_details,
                    onclick: move |_| find.close(),
                    span { aria_hidden: "true", "×" }
                }
            }
            div {
                class: "details-body found",
                role: "group",
                aria_labelledby: "found-title",
                tabindex: "0",
                div { class: "actions",
                    // The window opens links in the browser, see `main`.
                    a { class: "button", tabindex: "0", href: hit.repo.page(),
                        {texts.view_on_hugging_face}
                    }
                }
                if hit.gated {
                    div { class: "notice", p { {texts.hf_gated} } }
                }
                // Always present, so screen readers announce what changes.
                p { class: "only-spoken", role: "status",
                    match list {
                        Work::Running(_) => texts.versions_loading.to_owned(),
                        Work::Failed(error) => error_text(error, language),
                        Work::Done if versions.is_empty() => texts.no_versions.to_owned(),
                        Work::Done => String::new(),
                    }
                }
                match list {
                    Work::Running(_) => rsx! {
                        div { class: "part", p { {texts.versions_loading} } }
                    },
                    Work::Failed(error) => rsx! {
                        div { class: "part problem",
                            Problem { error: error.clone(), onretry: move |()| find.try_again() }
                        }
                    },
                    Work::Done if versions.is_empty() => rsx! {
                        div { class: "part", p { {texts.no_versions} } }
                    },
                    Work::Done => rsx! { VersionList {} },
                }
                AboutModel {}
            }
        }
    }
}

/// What the versions of the model are called. The quantization is enough if no other version has
/// the same one.
fn labels(versions: &[Candidate]) -> Vec<String> {
    let quantization = |candidate: &Candidate| candidate.version.quantization.clone();
    let all: Vec<_> = versions.iter().map(quantization).collect();
    let label = |candidate: &Candidate| {
        let own = quantization(candidate);
        let is_unique = all.iter().filter(|other| **other == own).count() == 1;
        let name = || candidate.version.name.clone();
        own.filter(|_| is_unique).unwrap_or_else(name)
    };
    versions.iter().map(label).collect()
}

/// What the user has unfolded
#[derive(Clone, Copy, PartialEq)]
struct Folds {
    versions: Signal<HashSet<usize>>,
    /// The versions that are too big. `None`: the user has not touched them.
    too_big: Signal<Option<bool>>,
    /// Row and button of each version
    rows: CopyValue<HashMap<usize, Rc<MountedData>>>,
    buttons: CopyValue<HashMap<usize, Rc<MountedData>>>,
}

impl Folds {
    fn toggle(mut self, index: usize, is_too_big: bool) {
        // Folding the last of them must not make all of them disappear.
        if is_too_big {
            self.too_big.set(Some(true));
        }
        let mut versions = self.versions.write();
        if !versions.remove(&index) {
            versions.insert(index);
        }
    }

    /// Unfolds the version and leads there.
    fn show(mut self, index: usize) {
        self.versions.write().insert(index);
        if let Some(button) = self.buttons.peek().get(&index) {
            focus_on(Rc::clone(button));
        }
        if let Some(row) = self.rows.peek().get(&index) {
            scroll_to_top(Rc::clone(row));
        }
    }
}

/// How far the check of all versions is
#[derive(Debug, Clone, PartialEq)]
enum Stage {
    /// Since when, if Hugging Face is asked and not only this Mac
    Checking(Option<Instant>),
    Failed(HuggingFaceError),
    Done,
}

#[component]
fn VersionList() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let find = use_context::<FindState>();
    let models = use_context::<ModelsState>();
    let downloads = use_context::<DownloadsState>();
    let folds = Folds {
        versions: use_signal(|| {
            let opened = find.opened.peek();
            let count = opened.as_ref().map_or(0, |opened| opened.versions.len());
            // A single one has nothing to be compared with.
            (0..count).filter(|_| count == 1).collect()
        }),
        too_big: use_signal(|| None),
        rows: use_hook(|| CopyValue::new(HashMap::new())),
        buttons: use_hook(|| CopyValue::new(HashMap::new())),
    };
    let mut too_big_fold = folds.too_big;

    let opened = find.opened.read();
    let overview = models.overview.read();
    let list = models.list.read();
    let Some(opened) = opened.as_ref() else {
        return rsx! {};
    };
    let none = StartList::default();
    let list = match &*list {
        ListState::Open(list) => list,
        ListState::Reading | ListState::Failed { .. } => &none,
    };
    // Without the first scan, neither the limit nor the models on this Mac are known.
    let is_scanning = overview.is_none() && !(models.scan_failed)();
    let limit = overview.as_ref().and_then(|overview| overview.limit());
    let installed = overview.as_ref().map(|overview| &overview.scan.models[..]);
    let known = opened.versions.iter().map(|candidate| {
        let checked = candidate.checked.as_ref().filter(|_| !is_scanning);
        (&candidate.version, checked)
    });
    let offers = Offers::new(
        &opened.hit.repo,
        known,
        installed.unwrap_or_default(),
        list,
        limit,
    );
    let stage = match &opened.check {
        Work::Running(since) => Stage::Checking(Some(*since)),
        Work::Done if is_scanning => Stage::Checking(None),
        Work::Failed(error) => Stage::Failed(error.clone()),
        Work::Done => Stage::Done,
    };
    let labels = labels(&opened.versions);
    // The message above the results says why not.
    let can_download = downloads.open_error().is_none();
    let is_single = offers.all.len() == 1;

    let is_too_big = |offer: &Offer| {
        let judgement = offer.judgement.as_ref();
        !is_single && judgement.is_some_and(|judgement| judgement.verdict == Verdict::TooBig)
    };
    let (too_big, others): (Vec<_>, Vec<_>) =
        offers.all.iter().partition(|offer| is_too_big(offer));
    // Whoever reads about a version keeps it when its verdict arrives.
    let is_read = |offer: &&Offer| folds.versions.read().contains(&offer.index);
    let too_big_shown = too_big_fold().unwrap_or_else(|| too_big.iter().any(is_read));
    let best = match offers.advice {
        Some(Advice::Take(position)) if !is_single => Some(offers.all[position].index),
        _ => None,
    };
    let row = |offer: &Offer| {
        let here = offer
            .installed
            .map(|installed| matches!(installed, Installed::Same(_)));
        rsx! {
            Row {
                key: "{offer.index}",
                index: offer.index,
                label: labels[offer.index].clone(),
                size_bytes: offer.version.size_bytes(),
                judgement: offer.judgement.clone(),
                flags_of: offer.flags_of.map(str::to_owned),
                here,
                is_best: best == Some(offer.index),
                can_get: here.is_none() && !opened.hit.gated && can_download,
                stage: stage.clone(),
                folds,
            }
        }
    };
    // Below the list, so nothing moves when they appear
    let mut notes = Vec::new();
    if let Some(Advice::Take(position)) = offers.advice
        && offers.has_larger_tight(position)
    {
        notes.push((texts.larger_is_possible)(texts.tight));
    }
    let has_table = |offer: &Offer| {
        let judgement = offer.judgement.as_ref();
        judgement.is_some_and(|judgement| judgement.on_ssd_bytes > 0)
    };
    if offers.all.iter().any(has_table) {
        notes.push(texts.table_on_ssd.to_owned());
    }
    let mut unknown_types: Vec<String> = Vec::new();
    for checked in opened
        .versions
        .iter()
        .filter_map(|candidate| candidate.checked.as_ref())
    {
        let unknown = find.unknown_type(&checked.model);
        unknown_types.extend(unknown.filter(|name| !unknown_types.contains(name)));
    }

    rsx! {
        // One short sentence for screen readers instead of everything that changes.
        p { class: "only-spoken", role: "status",
            {spoken(&offers, &stage, &labels, language)}
        }
        for name in unknown_types {
            div { key: "{name}", class: "notice",
                p { {(texts.type_unknown_here)(&name)} }
            }
        }
        if !opened.hit.gated {
            if !is_single || matches!(stage, Stage::Failed(_)) {
                div { class: "advice",
                    match (&stage, offers.advice) {
                        (Stage::Failed(error), _) => rsx! {
                            Problem { error: error.clone(), onretry: move |()| find.try_again() }
                        },
                        (Stage::Checking(since), _) => rsx! { Checking { since: *since } },
                        (Stage::Done, Some(advice)) => rsx! {
                            {recommendation(&offers, advice, &labels, language, &paths, folds)}
                        },
                        (Stage::Done, None) => rsx! {},
                    }
                }
            }
        }
        section { class: "part versions", aria_labelledby: "versions-title",
            div {
                h3 { id: "versions-title", {texts.versions} }
                if !opened.hit.gated {
                    p { class: "hint",
                        if is_scanning {
                            "…"
                        } else {
                            {verdict_basis(limit, language)}
                        }
                    }
                }
            }
            ul {
                for offer in others {
                    {row(offer)}
                }
                if !too_big.is_empty() {
                    li {
                        button {
                            id: "too-big",
                            r#type: "button",
                            class: "fold",
                            tabindex: "0",
                            aria_expanded: if too_big_shown { "true" } else { "false" },
                            onclick: move |_| too_big_fold.set(Some(!too_big_shown)),
                            {(texts.versions_too_big)(too_big.len())}
                        }
                    }
                }
                if too_big_shown {
                    for offer in too_big {
                        {row(offer)}
                    }
                }
            }
            for note in notes {
                p { key: "{note}", class: "hint", {note.clone()} }
            }
        }
    }
}

fn spoken(offers: &Offers, stage: &Stage, labels: &[String], language: Language) -> String {
    let texts = language.texts();
    let title = |position: usize, title: &str| {
        let offer = &offers.all[position];
        let judgement = offer.judgement.as_ref();
        let verdict = judgement.map_or("", |judgement| verdict_name(judgement.verdict, texts));
        format!("{title}: {}, {verdict}", labels[offer.index])
    };
    match (stage, offers.advice) {
        (Stage::Checking(_), _) => texts.checking.to_owned(),
        (Stage::Failed(error), _) => error_text(error, language),
        // With one version, its verdict is all there is to say.
        (Stage::Done, Some(_)) if offers.all.len() == 1 => title(0, texts.memory),
        (Stage::Done, Some(Advice::Take(position))) => title(position, texts.recommended_here),
        (Stage::Done, Some(Advice::BarelyFits(position))) => title(position, texts.barely_fits),
        (Stage::Done, Some(Advice::Unclear(_))) => texts.no_recommendation.to_owned(),
        (Stage::Done, Some(Advice::NothingFits(_))) => nothing_fits(offers, texts).to_owned(),
        (Stage::Done, None) => String::new(),
    }
}

fn nothing_fits(offers: &Offers, texts: &Texts) -> &'static str {
    if offers.all.iter().all(|offer| offer.judgement.is_some()) {
        texts.nothing_fits
    } else {
        texts.nothing_checked_fits
    }
}

#[component]
fn Checking(since: Option<Instant>) -> Element {
    let texts = use_context::<AppState>().texts();

    rsx! {
        p { class: "checking",
            {texts.checking}
            if let Some(since) = since {
                " "
                Elapsed { since }
            }
        }
        p { class: "hint", {texts.checking_hint} }
    }
}

fn recommendation(
    offers: &Offers,
    advice: Advice,
    labels: &[String],
    language: Language,
    paths: &Paths,
    folds: Folds,
) -> Element {
    let texts = language.texts();
    let (Advice::Take(position)
    | Advice::BarelyFits(position)
    | Advice::Unclear(position)
    | Advice::NothingFits(position)) = advice;
    let offer = &offers.all[position];
    let label = &labels[offer.index];
    let index = offer.index;
    let Some(judgement) = &offer.judgement else {
        return rsx! {};
    };
    let need = language.estimate(judgement.need);
    let limit = judgement.limit.map(|limit| limit_size(limit, language));
    let limit = limit.unwrap_or_default();
    let (title, hint) = match advice {
        Advice::Take(_) => (texts.recommended_here, texts.recommended_hint.to_owned()),
        Advice::BarelyFits(_) => (
            texts.barely_fits,
            (texts.barely_fits_hint)(label, &need, &limit),
        ),
        Advice::Unclear(_) => (
            texts.no_recommendation,
            what_to_do(judgement, language, paths),
        ),
        Advice::NothingFits(_) => (
            nothing_fits(offers, texts),
            (texts.nothing_fits_hint)(label, &need, &limit),
        ),
    };

    rsx! {
        h3 { {title} }
        if let Advice::Take(_) = advice {
            p { class: "best",
                button {
                    id: "best",
                    r#type: "button",
                    class: "link",
                    tabindex: "0",
                    aria_label: (texts.show_version)(label),
                    title: (texts.show_version)(label),
                    onclick: move |_| folds.show(index),
                    "{label}"
                }
                span { class: "numbers", {language.size(offer.version.size_bytes())} }
                VerdictLabel { verdict: judgement.verdict }
                if matches!(offer.installed, Some(Installed::Same(_))) {
                    span { class: "tag", {texts.on_this_mac} }
                }
            }
        }
        p { class: "hint", {hint} }
    }
}

#[component]
fn Row(
    index: usize,
    label: String,
    size_bytes: u64,
    judgement: Option<Judgement>,
    flags_of: Option<String>,
    /// Whether the version on this Mac is the same one. `None` if there is none
    here: Option<bool>,
    is_best: bool,
    /// Whether it can be downloaded
    can_get: bool,
    stage: Stage,
    mut folds: Folds,
) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let need = judgement
        .as_ref()
        .map(|judgement| language.estimate(judgement.need));
    let verdict = match (&judgement, &stage) {
        (Some(judgement), _) => Some(judgement.verdict),
        (None, Stage::Failed(_)) => Some(Verdict::Unknown),
        (None, Stage::Checking(_) | Stage::Done) => None,
    };
    let is_open = folds.versions.read().contains(&index);
    let mut place: Place = use_signal(|| None);

    rsx! {
        // Gets the keyboard focus when the button for the download disappears.
        li {
            class: "version",
            tabindex: "-1",
            onmounted: move |event| {
                place.set(Some(event.data()));
                folds.rows.write().insert(index, event.data());
            },
            button {
                id: "version-{index}",
                r#type: "button",
                class: "fold",
                tabindex: "0",
                onmounted: move |event| {
                    folds.buttons.write().insert(index, event.data());
                },
                aria_expanded: if is_open { "true" } else { "false" },
                onclick: move |_| folds.toggle(index, verdict == Some(Verdict::TooBig)),
                span { class: "name",
                    span { {label.clone()} }
                    if is_best {
                        " "
                        span { class: "tag best", {texts.recommended} }
                    }
                    if here == Some(true) {
                        " "
                        span { class: "tag", {texts.on_this_mac} }
                    }
                }
                span { class: "result",
                    match verdict {
                        Some(verdict) => rsx! { VerdictLabel { verdict } },
                        None if stage == Stage::Done => rsx! {
                            span { class: "hint", {texts.not_checked} }
                        },
                        None => rsx! { span { class: "hint", aria_hidden: "true", "…" } },
                    }
                }
                span { class: "numbers",
                    {language.size(size_bytes)}
                    if let Some(need) = need {
                        " · "
                        {(texts.need_is)(&need)}
                    }
                }
            }
            if can_get {
                Get { index, label: label.clone(), size_bytes, judgement: judgement.clone(), place }
            }
            if is_open {
                AboutVersion { index, label, judgement, flags_of, here, stage }
            }
        }
    }
}

#[component]
fn AboutVersion(
    index: usize,
    label: String,
    judgement: Option<Judgement>,
    flags_of: Option<String>,
    here: Option<bool>,
    stage: Stage,
) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let find = use_context::<FindState>();
    let mut place: Place = use_signal(|| None);
    let opened = find.opened.read();
    let candidate = opened
        .as_ref()
        .and_then(|opened| opened.versions.get(index));
    let Some(candidate) = candidate else {
        return rsx! {};
    };
    let version = &candidate.version;
    let is_unchecked = judgement.is_none() && stage == Stage::Done;
    // The numbers of a model on this Mac come from its own files.
    let is_estimate = here != Some(true)
        && judgement.is_some()
        && candidate
            .checked
            .as_ref()
            .is_some_and(|checked| checked.basis == Basis::OtherVersion);
    let size = version.size_bytes();
    let line = |file: &RemoteFile| FileLine {
        name: file.name().to_owned(),
        path: file.path.clone(),
        size: language.size(file.size_bytes),
        notes: Vec::new(),
    };
    let (small, big): (Vec<_>, Vec<_>) = version
        .files
        .iter()
        .partition(|file| is_small_file(file.size_bytes, size));
    let small_bytes = small.iter().map(|file| file.size_bytes).sum();
    let is_gguf = version
        .files
        .iter()
        .all(|file| file.name().ends_with(".gguf"));

    rsx! {
        div {
            class: "about-version",
            tabindex: "-1",
            onmounted: move |event| place.set(Some(event.data())),
            if here == Some(false) {
                p { {texts.other_edition} }
                p { {texts.why_no_replacement} }
            }
            match (&judgement, &stage) {
                (Some(judgement), _) => rsx! {
                    Answer { judgement: judgement.clone() }
                    Calculation { judgement: judgement.clone() }
                    p { class: "hint",
                        if let Some(key) = &flags_of {
                            {(texts.calculated_with)(key)}
                            " "
                        }
                        if is_estimate {
                            {texts.from_other_version}
                        } else {
                            {texts.not_measured}
                        }
                    }
                },
                (None, Stage::Checking(since)) => rsx! { Checking { since: *since } },
                // The message above the versions says it for the whole model.
                (None, Stage::Failed(HuggingFaceError::Gated)) => rsx! {},
                (None, Stage::Failed(error)) => rsx! { p { {error_text(error, language)} } },
                (None, Stage::Done) => rsx! { p { {texts.why_not_checked} } },
            }
            if is_unchecked || is_estimate {
                div { class: "actions", role: "status",
                    if candidate.work.is_running() {
                        p { {texts.checking_version} }
                    } else {
                        if let Work::Failed(error) = &candidate.work {
                            p { class: "wrong", {error_text(error, language)} }
                        }
                        button {
                            r#type: "button",
                            class: "button",
                            tabindex: "0",
                            aria_label: if is_unchecked {
                                (texts.check_version)(&label)
                            } else {
                                (texts.check_exactly_version)(&label)
                            },
                            onclick: move |_| {
                                focus(place);
                                find.check_version(index);
                            },
                            if is_unchecked { {texts.check} } else { {texts.check_exactly} }
                        }
                    }
                }
            }
            h4 { {texts.files} }
            if is_gguf && version.files.len() > 1 {
                p { class: "hint", {(texts.in_parts)(version.files.len())} }
            }
            FileList {
                big: big.into_iter().map(line).collect::<Vec<_>>(),
                small: small.into_iter().map(line).collect::<Vec<_>>(),
                small_bytes,
            }
        }
    }
}

/// The same for all versions
#[component]
fn AboutModel() -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let find = use_context::<FindState>();
    let opened = find.opened.read();
    let Some(Opened { hit, versions, .. }) = opened.as_ref() else {
        return rsx! {};
    };
    let mut checked = versions
        .iter()
        .filter_map(|candidate| candidate.checked.as_ref());
    let model = checked.next().map(|checked| &checked.model);
    let architecture = model.and_then(|model| model.architecture.clone());
    let max_context = model.and_then(|model| model.max_context);
    let max_context = max_context.map(|tokens| language.number(tokens));
    let unknown = || texts.unknown.to_owned();
    let mut facts = Vec::new();
    facts.extend(
        hit.updated
            .map(|date| (texts.updated)(&language.date(date))),
    );
    facts.extend(hit.license.as_deref().map(texts.license));
    facts.extend(hit.downloads.map(texts.downloads_30_days));

    rsx! {
        section { class: "part",
            h3 { {texts.about_model} }
            if model.is_some() {
                dl { class: "facts",
                    div { dt { {texts.architecture} } dd { {architecture.unwrap_or_else(unknown)} } }
                    div { dt { {texts.max_context} } dd { {max_context.unwrap_or_else(unknown)} } }
                }
            }
            p { class: "hint", {(texts.runs_in)(hit.format.name(), program(hit.format))} }
            p { class: "hint", {facts.join(" · ")} }
        }
    }
}
