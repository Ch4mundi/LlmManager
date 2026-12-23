//! Prints whether each model on this Mac fits into memory, and what the import of the real
//! `llm-models.zsh` gives: `cargo run --release -p llm-core --example models [-- <folder>]`
//!
//! Only reads the real files. `models.toml` and a new `llm-models.zsh` are written to the given
//! folder, or to a temporary one that is deleted at the end.

use std::error::Error;
use std::path::PathBuf;

use llm_core::i18n::Language;
use llm_core::memory::{MemoryEstimate, MemoryLimit, Setup, default_context};
use llm_core::model::Model;
use llm_core::paths::Paths;
use llm_core::registry::Registry;
use llm_core::{export_zsh, import_zsh, scan};

fn main() -> Result<(), Box<dyn Error>> {
    let temporary = tempfile::tempdir()?;
    let folder = match std::env::args_os().nth(1) {
        Some(folder) => std::path::absolute(PathBuf::from(folder))?,
        None => temporary.path().to_owned(),
    };
    let paths = Paths {
        app_support: folder.clone(),
        ..Paths::real()?
    };

    let opened = import_zsh::open(&paths)?;
    let list = folder.join("llm-models.zsh");
    export_zsh::write(&opened.registry, &paths.selected_file(), &list)?;
    print_registry(&opened.registry);
    println!("Imported: {:?}", opened.imported);

    let limit = MemoryLimit::read()?;
    println!("\nLimit: {} bytes", Language::English.number(limit.bytes));
    println!(
        "{:<34} {:>18} {:>17} {:>19} {:>16} {:>19}  VERDICT",
        "MODEL (KEY)", "WEIGHTS", "ON SSD", "CACHE", "WORKING SPACE", "NEED"
    );
    for model in scan::scan(&paths).models {
        print_estimate(&model, "", &Setup::default(), limit);
        for entry in opened.registry.entries_for(&model) {
            let setup = Setup::from_flags(&entry.extra_flags);
            print_estimate(&model, &entry.key, &setup, limit);
        }
    }
    Ok(())
}

fn print_registry(registry: &Registry) {
    println!(
        "Default: {}",
        registry.default_key.as_deref().unwrap_or("-")
    );
    for entry in &registry.entries {
        println!(
            "{:<12} {:<15} {:>7} {} notes, missing: {}, flags: {:?}",
            entry.key,
            entry.alias,
            entry.context,
            entry.notes.lines().count(),
            entry.is_file_missing(),
            entry.extra_flags,
        );
    }
}

/// `key` is empty for the estimate without any flags.
fn print_estimate(model: &Model, key: &str, setup: &Setup, limit: MemoryLimit) {
    let result: MemoryEstimate = setup.estimate(model, default_context(model), limit);
    let name = match key {
        "" => model.name.clone(),
        key => format!("  {key}"),
    };
    let text = |estimate| Language::English.estimate(estimate);
    println!(
        "{name:<34} {:>18} {:>17} {:>19} {:>16} {:>19}  {:?}",
        text(result.weights),
        Language::English.size(result.on_ssd_bytes),
        text(result.cache),
        text(result.working_space),
        text(result.need),
        result.verdict,
    );
}
