//! Prints every model on this Mac: `cargo run --release -p llm-core --example scan [-- --json]`
//!
//! Only reads. Ends with a check that the size of all models and unassigned files is the size of
//! the model folders.

use std::error::Error;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use llm_core::i18n::Language;
use llm_core::model::{Format, HelperKind, Missing, Model, Source, Status};
use llm_core::paths::Paths;
use llm_core::scan::{Problem, Scan, scan};

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let json = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("--json") => true,
        Some(other) => {
            eprintln!("unknown option {other}, only --json is supported");
            return Ok(ExitCode::from(2));
        }
    };

    let paths = Paths::real()?;
    let start = Instant::now();
    let result = scan(&paths);
    let duration = start.elapsed();

    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        print_models(&result.models);
        print_helpers(&result.models, &paths);
        print_rest(&result, &paths);
        println!("\nScan time: {} ms", duration.as_millis());
    }
    if adds_up(&result, json) {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::FAILURE)
    }
}

fn print_models(models: &[Model]) {
    let line = |cells: [&str; 7]| {
        let [name, source, format, quantization, size, context, status] = cells;
        println!(
            "{name:<34} {source:<9} {format:<6} {quantization:<11} {size:>9} {context:>9}  {status}"
        );
    };
    line([
        "NAME", "SOURCE", "FORMAT", "QUANT", "SIZE", "CONTEXT", "STATUS",
    ]);
    for model in models {
        let context = model.max_context.map(|n| Language::English.number(n));
        line([
            &model.name,
            source(model.source),
            format(model.format),
            model.quantization.as_deref().unwrap_or("-"),
            &size(model.size_bytes),
            context.as_deref().unwrap_or("-"),
            &status(model),
        ]);
    }
}

fn print_helpers(models: &[Model], paths: &Paths) {
    println!("\nHelper files (part of the size above):");
    for model in models {
        for helper in &model.helpers {
            let kind = match helper.kind {
                HelperKind::Projector => "projector",
                HelperKind::Draft => "draft",
                HelperKind::Other => "other",
                HelperKind::Companion => "companion",
            };
            let shared = match helper.file.also_used_by.len() {
                0 => String::new(),
                count => format!(", shared with {count} more"),
            };
            println!(
                "  {kind:<9} {:>9}  {} -> {}{shared}",
                size(helper.file.size_bytes),
                relative(&helper.file.path, paths),
                model.name,
            );
        }
    }
}

fn print_rest(result: &Scan, paths: &Paths) {
    println!(
        "\nFiles that belong to no model: {}",
        result.unassigned.len()
    );
    for file in &result.unassigned {
        let path = relative(&file.path, paths);
        println!("  {:>9}  {path}", size(file.size_bytes));
    }
    println!("Problems: {}", result.problems.len());
    for problem in &result.problems {
        match problem {
            Problem::UnreadableFolder { path, error } | Problem::UnreadableFile { path, error } => {
                println!("  {}: {error}", relative(path, paths));
            }
            Problem::Ignored { path } => {
                println!("  {}: link, not followed", relative(path, paths));
            }
        }
    }
}

/// Goes to stderr with `--json`, so that stdout stays valid JSON.
fn adds_up(result: &Scan, json: bool) -> bool {
    let models: u64 = result.models.iter().map(|model| model.size_bytes).sum();
    let unassigned: u64 = result.unassigned.iter().map(|file| file.size_bytes).sum();
    let correct = models + unassigned == result.total_bytes;
    let text = format!(
        "Check: models {models} + unassigned {unassigned} = {}, folders {} bytes: {}",
        models + unassigned,
        result.total_bytes,
        if correct { "ok" } else { "WRONG" }
    );
    if json {
        eprintln!("{text}");
    } else {
        println!("{text}");
    }
    correct
}

fn size(bytes: u64) -> String {
    Language::English.size(bytes)
}

fn relative(path: &Path, paths: &Paths) -> String {
    [&paths.lmstudio_models, &paths.ollama_models]
        .into_iter()
        .find_map(|root| path.strip_prefix(root).ok())
        .unwrap_or(path)
        .display()
        .to_string()
}

fn source(source: Source) -> &'static str {
    match source {
        Source::LmStudio => "LM Studio",
        Source::Ollama => "Ollama",
    }
}

fn format(format: Format) -> &'static str {
    match format {
        Format::Gguf => "GGUF",
        Format::Mlx => "MLX",
    }
}

fn status(model: &Model) -> String {
    match &model.status {
        Status::Ready if model.can_start() => "ready".to_owned(),
        Status::Ready => "ready, cannot be started in v1".to_owned(),
        Status::Downloading => "download not finished".to_owned(),
        Status::Incomplete { missing } => {
            let missing: Vec<String> = missing.iter().map(describe).collect();
            format!("incomplete: {} missing", missing.join(", "))
        }
        Status::Unreadable { error, .. } => format!("unreadable: {error}"),
    }
}

fn describe(missing: &Missing) -> String {
    match missing {
        Missing::Parts { numbers, of } => format!("{} of {of} parts", numbers.len()),
        Missing::Weights => "weights".to_owned(),
        Missing::Config => "config".to_owned(),
        Missing::Tokenizer => "tokenizer".to_owned(),
        Missing::Blobs { count } => format!("{count} data files"),
    }
}
