//! Asks Hugging Face like the Find screen does it, without downloading a model:
//! `cargo run --release -p llm-core --example find -- [--mlx] [--newest] <words, owner/name or address>`
//!
//! Words list the models. A single model lists its versions, with what each one needs and whether it
//! is on this Mac already. `--version <quantization or name>` reads the header of this version too.
//! The words go to Hugging Face, and nothing else does.

use std::error::Error;
use std::time::Instant;

use llm_core::hugging_face::{
    ADDRESS, Basis, Checked, Hit, HuggingFace, Installed, Order, Query, Search, Timing, Version,
    installed,
};
use llm_core::i18n::Language;
use llm_core::llama_library::LlamaLibrary;
use llm_core::memory::{Judgement, MemoryLimit, Setup, default_context};
use llm_core::model::{Format, Model};
use llm_core::offers::{Advice, Offers};
use llm_core::overview::StartList;
use llm_core::paths::Paths;
use llm_core::scan;

fn main() -> Result<(), Box<dyn Error>> {
    let mut format = Format::Gguf;
    let mut order = Order::Downloads;
    let mut version = None;
    let mut words = Vec::new();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--mlx" => format = Format::Mlx,
            "--newest" => order = Order::Newest,
            "--version" => version = arguments.next(),
            _ => words.push(argument),
        }
    }
    let query = Query::parse(&words.join(" ")).ok_or(
        "usage: find [--mlx] [--newest] [--version <name>] <words, owner/name or address>",
    )?;

    let hugging_face = HuggingFace::new(ADDRESS, Timing::default());
    let start = Instant::now();
    let search = Search {
        query,
        format,
        order,
    };
    let page = hugging_face.search(&search, None)?;
    for hit in &page.hits {
        print_hit(hit);
    }
    let more = if page.next.is_some() {
        ", and more"
    } else {
        ""
    };
    println!("{} hits{more} in {:.1?}", page.hits.len(), start.elapsed());
    if let [hit] = &page.hits[..] {
        print_versions(&hugging_face, hit, version.as_deref())?;
    }
    Ok(())
}

fn print_hit(hit: &Hit) {
    let number = |number: Option<u64>| number.map(|number| Language::English.number(number));
    let or_dash = |text: Option<String>| text.unwrap_or_else(|| "-".to_owned());
    let date = hit.updated.map(|date| {
        let (year, month, day) = (date.year, date.month, date.day);
        format!("{year}-{month:02}-{day:02}")
    });
    println!(
        "{:<70} {:<4} {:>15} numbers {:>11} loads {:>6} likes  {:<10} {}{}",
        hit.repo.to_string(),
        hit.format.name(),
        or_dash(number(hit.parameters)),
        or_dash(number(hit.downloads)),
        or_dash(number(hit.likes)),
        or_dash(date),
        or_dash(hit.license.clone()),
        if hit.gated { ", needs an account" } else { "" },
    );
}

fn print_versions(
    hugging_face: &HuggingFace,
    hit: &Hit,
    wanted: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let start = Instant::now();
    let versions = hugging_face.versions(hit)?;
    println!("{} versions in {:.1?}", versions.len(), start.elapsed());

    let start = Instant::now();
    let mut checked = hugging_face.check(hit, &versions)?;
    println!("Checked in {:.1?}", start.elapsed());
    for (version, checked) in versions.iter().zip(&mut checked) {
        if wanted.is_some_and(|name| is_called(version, name)) {
            let start = Instant::now();
            *checked = Some(hugging_face.check_version(hit, version)?);
            println!("{} checked again in {:.1?}", version.name, start.elapsed());
        }
    }

    let paths = Paths::real()?;
    let models = scan::scan(&paths).models;
    let limit = MemoryLimit::read()?;
    let list = StartList::default();
    let known = versions.iter().zip(checked.iter().map(Option::as_ref));
    let offers = Offers::new(&hit.repo, known, &models, &list, Some(limit));
    let best = match offers.advice {
        Some(Advice::Take(position)) => Some(offers.all[position].index),
        _ => None,
    };
    println!("\n   VERSION       SIZE      ON SSD    NEED              VERDICT  FROM    FILES");
    for (index, (version, checked)) in versions.iter().zip(&checked).enumerate() {
        let mark = if best == Some(index) { "->" } else { "  " };
        print_version(mark, version, checked.as_ref(), limit);
        let (state, model) = match installed(&hit.repo, version, &models) {
            Some(Installed::Same(model)) => ("on this Mac:", model),
            Some(Installed::OtherState(model)) => ("older or newer one on this Mac:", model),
            None => continue,
        };
        let judgement = Setup::default().judge(model, default_context(model), Some(limit));
        println!("     {state:<31} {}", describe(&judgement));
    }
    print_support(
        &paths,
        checked.iter().flatten().map(|checked| &checked.model),
    );
    Ok(())
}

fn is_called(version: &Version, name: &str) -> bool {
    version.name == name || version.quantization.as_deref() == Some(name)
}

fn print_version(mark: &str, version: &Version, checked: Option<&Checked>, limit: MemoryLimit) {
    let judgement = checked.map(|checked| checked.judge(Some(limit)));
    // config.json knows more than the name of an MLX repository.
    let quantization = match checked {
        Some(checked) => checked.model.quantization.as_deref(),
        None => version.quantization.as_deref(),
    };
    let on_ssd = judgement
        .as_ref()
        .map_or(0, |judgement| judgement.on_ssd_bytes);
    println!(
        "{mark} {:<13} {:<9} {:<9} {} {:<7} {} x {}",
        quantization.unwrap_or("-"),
        Language::English.size(version.size_bytes()),
        Language::English.size(on_ssd),
        judgement.map_or_else(
            || format!("{:<26}", "not checked"),
            |judgement| describe(&judgement)
        ),
        match checked.map(|checked| checked.basis) {
            Some(Basis::Own) => "own",
            Some(Basis::OtherVersion) => "other",
            None => "-",
        },
        version.files.len(),
        version.name,
    );
}

fn describe(judgement: &Judgement) -> String {
    let need = Language::English.estimate(judgement.need);
    format!("{need:<17} {:<8}", format!("{:?}", judgement.verdict))
}

fn print_support<'a>(paths: &Paths, mut models: impl Iterator<Item = &'a Model>) {
    let Some(architecture) = models.find_map(|model| {
        let is_gguf = model.format == Format::Gguf;
        model.architecture.as_deref().filter(|_| is_gguf)
    }) else {
        return;
    };
    let start = Instant::now();
    let support = LlamaLibrary::read(paths).supports(architecture);
    println!(
        "\nllama.cpp knows {architecture}: {support:?}, found in {:.1?}",
        start.elapsed()
    );
}
