//! The files of one model in the details.

use std::path::Path;

use dioxus::prelude::*;
use llm_core::i18n::Texts;
use llm_core::model::{Format, HelperKind, Model, ModelFile, Source};
use llm_core::overview::Overview;
use llm_core::paths::Paths;

use super::state::ModelsState;
use crate::state::AppState;

/// One line of the file list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    name: String,
    /// Shown when the pointer rests on the name
    path: String,
    size: String,
    notes: Vec<String>,
}

#[component]
pub fn Files(id: String) -> Element {
    let state = use_context::<AppState>();
    let (language, texts) = (state.language(), state.texts());
    let paths = use_context::<Paths>();
    let models = use_context::<ModelsState>();
    let overview = models.overview.read();
    let Some((overview, model)) = overview
        .as_ref()
        .and_then(|overview| Some((overview, overview.model(&id)?)))
    else {
        return rsx! {};
    };
    let names = Names::new(overview, model, &paths);
    let line = |file: &ModelFile, kind: Option<HelperKind>, downloading: bool| {
        let mut notes = Vec::new();
        notes.extend(kind.and_then(|kind| helper_name(kind, texts)));
        if downloading {
            notes.push(texts.download_running.to_owned());
        }
        if !file.also_used_by.is_empty() {
            let users: Vec<String> = file.also_used_by.iter().map(|id| names.model(id)).collect();
            notes.push((texts.also_used_by)(&users.join(", ")));
        }
        Line {
            name: names.file(&file.path),
            path: paths.short(&file.path),
            size: language.size(file.size_bytes),
            notes,
        }
    };

    // An MLX model has a dozen small texts and settings, which would hide the weights.
    let is_small = |file: &ModelFile| file.size_bytes < model.size_bytes / 100;
    let own = model.files.iter().map(|file| (file, None, false));
    let helpers = model
        .helpers
        .iter()
        .map(|helper| (&helper.file, Some(helper.kind), helper.downloading));
    let (small, big): (Vec<_>, Vec<_>) = own.chain(helpers).partition(|(file, kind, _)| {
        matches!(kind, None | Some(HelperKind::Companion)) && is_small(file)
    });
    let small_bytes = small.iter().map(|(file, ..)| file.size_bytes).sum();
    let shared = model.shared.iter().map(|file| Line {
        name: names.file(&file.path),
        path: paths.short(&file.path),
        size: language.size(file.size_bytes),
        notes: vec![(texts.belongs_to)(&names.model(&file.owner))],
    });
    let to_lines = |files: &[(&ModelFile, Option<HelperKind>, bool)]| {
        files
            .iter()
            .map(|&(file, kind, downloading)| line(file, kind, downloading))
            .collect::<Vec<_>>()
    };

    rsx! {
        section { class: "part",
            h3 { {texts.files} }
            FileLines { lines: to_lines(&big).into_iter().chain(shared).collect::<Vec<_>>() }
            if !small.is_empty() {
                details {
                    summary { tabindex: "0",
                        {(texts.small_files)(small.len(), &language.size(small_bytes))}
                    }
                    FileLines { lines: to_lines(&small) }
                }
            }
        }
    }
}

#[component]
fn FileLines(lines: Vec<Line>) -> Element {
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

fn helper_name(kind: HelperKind, texts: &Texts) -> Option<String> {
    let name = match kind {
        HelperKind::Projector => texts.projector,
        HelperKind::Draft => texts.draft_model,
        HelperKind::Other => texts.other_helper,
        // README.md and config.json need no explanation.
        HelperKind::Companion => return None,
    };
    Some(name.to_owned())
}

/// Short names for the files of one model.
struct Names<'a> {
    overview: &'a Overview,
    paths: &'a Paths,
    /// The folder that all names are relative to
    folder: Option<&'a Path>,
}

impl<'a> Names<'a> {
    fn new(overview: &'a Overview, model: &'a Model, paths: &'a Paths) -> Self {
        let folder = match (model.source, model.format) {
            (Source::Ollama, _) => Some(paths.ollama_models.as_path()),
            (Source::LmStudio, Format::Mlx) => model.location(),
            (Source::LmStudio, Format::Gguf) => model.location().and_then(Path::parent),
        };
        Self {
            overview,
            paths,
            folder,
        }
    }

    fn file(&self, path: &Path) -> String {
        let relative = self
            .folder
            .and_then(|folder| path.strip_prefix(folder).ok());
        match relative {
            Some(relative) => shorten_checksum(relative.display().to_string()),
            None => self.paths.short(path),
        }
    }

    /// Models with several quantizations share files, so the name alone would be ambiguous.
    fn model(&self, id: &str) -> String {
        match self.overview.model(id) {
            Some(model) => match &model.quantization {
                Some(quantization) => format!("{} {quantization}", model.name),
                None => model.name.clone(),
            },
            None => id.to_owned(),
        }
    }
}

/// Ollama names its files after their checksum. Like Ollama itself, show 12 of the 64 digits.
fn shorten_checksum(name: String) -> String {
    match name.split_once("sha256-") {
        Some((folder, digits)) if digits.len() == 64 && digits.is_ascii() => {
            format!("{folder}sha256-{}…", &digits[..12])
        }
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_checksums_are_shortened() {
        let digits = "0123456789abcdef".repeat(4);
        assert_eq!(
            shorten_checksum(format!("blobs/sha256-{digits}")),
            "blobs/sha256-0123456789ab…"
        );
        for name in ["model.gguf", "sha256-short", "MTP/mtp-Qwen.gguf"] {
            assert_eq!(shorten_checksum(name.to_owned()), name);
        }
    }
}
