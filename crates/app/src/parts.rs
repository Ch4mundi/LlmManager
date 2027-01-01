//! Parts that the Models screen and the Find screen share, so the same thing always looks the same and
//! has the same words.

use std::rc::Rc;

use dioxus::html::{ScrollBehavior, ScrollLogicalPosition, ScrollToOptions};
use dioxus::prelude::*;
use llm_core::i18n::{Language, Texts};
use llm_core::memory::{
    DEFAULT_CONTEXT, Estimate, EstimateKind, Judgement, MemoryLimit, Verdict, WhyUnknown,
};
use llm_core::paths::Paths;

use crate::state::AppState;

/// The options have their position as value. Anything else means "all".
pub fn chosen<T: Copy>(options: &[T], event: &FormEvent) -> Option<T> {
    let index: usize = event.value().parse().ok()?;
    options.get(index).copied()
}

pub fn verdict_name(verdict: Verdict, texts: &Texts) -> &'static str {
    match verdict {
        Verdict::Fits => texts.fits,
        Verdict::Tight => texts.tight,
        Verdict::TooBig => texts.too_big,
        Verdict::Unknown => texts.verdict_unknown,
    }
}

fn verdict_color(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Fits => "fits",
        Verdict::Tight => "tight",
        Verdict::TooBig => "too-big",
        Verdict::Unknown => "unknown",
    }
}

/// The color only repeats what the word says. `is_partly_on_ssd`: Splash reads the rest of the weights
/// from there, which says more than "tight".
#[component]
pub fn VerdictLabel(verdict: Verdict, #[props(default)] is_partly_on_ssd: bool) -> Element {
    let texts = use_context::<AppState>().texts();
    let color = verdict_color(verdict);
    let name = if is_partly_on_ssd {
        texts.partly_on_ssd
    } else {
        verdict_name(verdict, texts)
    };
    rsx! {
        span { class: "verdict {color}", {name} }
    }
}

/// `21.5 GB`. The default of macOS is only known roughly.
pub fn limit_size(limit: MemoryLimit, language: Language) -> String {
    let size = language.size(limit.bytes);
    if limit.macos_default {
        format!("{} {size}", language.texts().about)
    } else {
        size
    }
}

/// `Verdict for 64K context and 21.5 GB memory limit`
pub fn verdict_basis(limit: Option<MemoryLimit>, language: Language) -> String {
    let texts = language.texts();
    let limit = match limit {
        Some(limit) => limit_size(limit, language),
        None => texts.limit_unknown.to_owned(),
    };
    (texts.verdict_basis)(&language.context(DEFAULT_CONTEXT), &limit)
}

/// The verdict in a word, in numbers and with what to do about it.
#[component]
pub fn Answer(judgement: Judgement) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();

    let need = language.estimate(judgement.need);
    let numbers = match judgement.limit {
        Some(limit) => (texts.need_of_limit)(&need, &language.size(limit.bytes)),
        None => need,
    };
    let color = verdict_color(judgement.verdict);

    rsx! {
        // Read out after every change of the context.
        div { class: "answer", role: "status",
            p {
                VerdictLabel {
                    verdict: judgement.verdict,
                    is_partly_on_ssd: judgement.moved_to_ssd > 0,
                }
                span { class: "numbers", {numbers} }
            }
            if let Some(percent) = percent_of_limit(&judgement) {
                div { class: "meter", aria_hidden: "true",
                    div { class: "{color}", style: "width: {percent}%" }
                }
            }
            p { {what_to_do(&judgement, language, &paths)} }
        }
    }
}

/// How much of the limit is needed at most. `None` if there is nothing to draw.
fn percent_of_limit(judgement: &Judgement) -> Option<u64> {
    let limit = judgement.limit?.bytes;
    let (EstimateKind::About(need) | EstimateKind::AtMost(need)) = judgement.need.kind() else {
        return None;
    };
    Some((need.saturating_mul(100)).checked_div(limit)?.min(100))
}

/// About the verdict, or why there is none
pub fn what_to_do(judgement: &Judgement, language: Language, paths: &Paths) -> String {
    let texts = language.texts();
    if judgement.moved_to_ssd > 0 {
        return {
            let moved = Estimate::about(judgement.moved_to_ssd);
            (texts.partly_on_ssd_hint)(&language.estimate(moved))
        };
    }
    let text = match (&judgement.why_unknown, judgement.verdict) {
        (Some(WhyUnknown::MissingFiles(files)), _) => {
            let files: Vec<String> = files.iter().map(|file| paths.short(file)).collect();
            return (texts.why_missing_files)(&files.join(", "));
        }
        (Some(WhyUnknown::ModelNotReady), _) => texts.why_not_ready,
        (Some(WhyUnknown::CacheType), _) => texts.why_cache_type,
        (Some(WhyUnknown::MaybeTooBig), _) => texts.why_maybe_too_big,
        (Some(WhyUnknown::NoLimit), _) => texts.why_no_limit,
        (Some(WhyUnknown::NotMeasured), _) => texts.why_not_measured,
        (Some(WhyUnknown::MissingValues), _) | (None, Verdict::Unknown) => texts.why_missing_values,
        (None, Verdict::Fits) => texts.fits_hint,
        (None, Verdict::Tight) => texts.tight_hint,
        (None, Verdict::TooBig) => texts.too_big_hint,
    };
    text.to_owned()
}

#[component]
pub fn Calculation(judgement: Judgement) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let limit_name = match judgement.limit {
        Some(limit) if limit.macos_default => texts.gpu_limit_default,
        _ => texts.gpu_limit,
    };
    let limit = match judgement.limit {
        Some(limit) => limit_size(limit, language),
        None => texts.unknown.to_owned(),
    };

    rsx! {
        dl { class: "sum",
            div { dt { {texts.weights} } dd { {language.estimate(judgement.weights)} } }
            div { dt { {texts.context_cache} } dd { {language.estimate(judgement.cache)} } }
            div { dt { {texts.working_space} } dd { {language.estimate(judgement.working_space)} } }
            div { class: "total", dt { {texts.need} } dd { {language.estimate(judgement.need)} } }
            div { dt { {limit_name} } dd { {limit} } }
            if judgement.on_ssd_bytes > 0 {
                div {
                    dt { {texts.stays_on_ssd} }
                    dd {
                        // The lookup table has an exact size, but what Splash moves there does not.
                        if judgement.moved_to_ssd > 0 {
                            {language.estimate(Estimate::about(judgement.on_ssd_bytes))}
                        } else {
                            {language.size(judgement.on_ssd_bytes)}
                        }
                    }
                }
            }
        }
    }
}

/// One line of a list of files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLine {
    pub name: String,
    /// Shown when the pointer rests on the name
    pub path: String,
    pub size: String,
    pub notes: Vec<String>,
}

/// The files of a model. An MLX model has a dozen small texts and settings, which would hide the
/// weights, so the small ones are folded away.
#[component]
pub fn FileList(big: Vec<FileLine>, small: Vec<FileLine>, small_bytes: u64) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());

    rsx! {
        FileLines { lines: big }
        if !small.is_empty() {
            details {
                summary { tabindex: "0",
                    {(texts.small_files)(small.len(), &language.size(small_bytes))}
                }
                FileLines { lines: small }
            }
        }
    }
}

/// Whether a file is too small to matter among the files of a model with this size
pub fn is_small_file(size_bytes: u64, model_bytes: u64) -> bool {
    size_bytes < model_bytes / 100
}

#[component]
fn FileLines(lines: Vec<FileLine>) -> Element {
    rsx! {
        ul { class: "files",
            for line in lines {
                li { key: "{line.path}",
                    span { class: "file", title: line.path.clone(), {line.name.clone()} }
                    span { class: "size", {line.size.clone()} }
                    if !line.notes.is_empty() {
                        span { class: "hint", {line.notes.join(", ")} }
                    }
                }
            }
        }
    }
}

/// The row that a key selects. `last` was selected before the details were closed: the first
/// arrow key opens it again.
pub fn next_row(
    key: &Key,
    count: usize,
    active: Option<usize>,
    last: Option<usize>,
) -> Option<usize> {
    let end = count.checked_sub(1)?;
    match (key, active) {
        (Key::Home, _) => Some(0),
        (Key::End, _) => Some(end),
        (Key::ArrowDown, Some(active)) => Some((active + 1).min(end)),
        (Key::ArrowUp, Some(active)) => Some(active.saturating_sub(1)),
        (Key::ArrowDown, None) => Some(last.unwrap_or(0)),
        (Key::ArrowUp, None) => Some(last.unwrap_or(end)),
        _ => None,
    }
}

/// Scrolls no more than necessary.
pub fn scroll_to(element: Rc<MountedData>) {
    scroll(element, ScrollLogicalPosition::Nearest);
}

/// So what is below it is visible too
pub fn scroll_to_top(element: Rc<MountedData>) {
    scroll(element, ScrollLogicalPosition::Start);
}

fn scroll(element: Rc<MountedData>, vertical: ScrollLogicalPosition) {
    spawn(async move {
        let options = ScrollToOptions {
            behavior: ScrollBehavior::Instant,
            vertical,
            horizontal: ScrollLogicalPosition::Nearest,
        };
        if let Err(error) = element.scroll_to_with_options(options).await {
            warn!("cannot scroll to the selected row: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrow_keys_stay_inside_the_list() {
        let next = |key, active, last| next_row(&key, 5, active, last);
        assert_eq!(next(Key::ArrowDown, None, None), Some(0));
        assert_eq!(next(Key::ArrowUp, None, None), Some(4));
        assert_eq!(next(Key::ArrowDown, None, Some(3)), Some(3));
        assert_eq!(next(Key::ArrowDown, Some(3), Some(3)), Some(4));
        assert_eq!(next(Key::ArrowDown, Some(4), None), Some(4));
        assert_eq!(next(Key::ArrowUp, Some(0), None), Some(0));
        assert_eq!(next(Key::Home, Some(3), None), Some(0));
        assert_eq!(next(Key::End, None, None), Some(4));
        assert_eq!(next(Key::Tab, Some(3), None), None);
        assert_eq!(next_row(&Key::ArrowDown, 0, None, None), None);
    }
}
