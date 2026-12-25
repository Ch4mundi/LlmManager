//! Downloads one version of a model like the app does it, but into any folder:
//! `cargo run --release -p llm-core --example download -- --models <folder> --list <folder> [--version <quantization or name>] <owner/name>`
//!
//! `--models` stands for the model folder of LM Studio, and `--list` for the folder of the app with
//! `downloads.toml`. Both have to be given, and the real model folder is refused. Ctrl-C pauses, and
//! the same command continues, also after the program was killed. Without `--version`, it lists what
//! there is.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use llm_core::download::{Download, Downloads, Id, Options, Order, Phase};
use llm_core::hugging_face::{
    ADDRESS, HuggingFace, Order as SearchOrder, Query, RepoId, Search, Timing, Version,
};
use llm_core::i18n::Language;
use llm_core::model::Format;
use llm_core::paths::Paths;

const USAGE: &str =
    "usage: download --models <folder> --list <folder> [--version <name>] <owner/name>";

fn main() -> Result<(), Box<dyn Error>> {
    let (mut models, mut list, mut version, mut repo) = (None, None, None, None);
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--models" => models = arguments.next(),
            "--list" => list = arguments.next(),
            "--version" => version = arguments.next(),
            _ => repo = RepoId::parse(&argument),
        }
    }
    let (Some(models), Some(list), Some(repo)) = (models, list, repo) else {
        return Err(USAGE.into());
    };
    let paths = paths(Path::new(&models), Path::new(&list))?;

    let hugging_face = HuggingFace::new(ADDRESS, Timing::default());
    let downloads = Downloads::open(&paths, hugging_face.clone(), Options::default())?;
    let state = downloads.watch();
    let is_wanted = |download: &Download| {
        let names = [
            Some(download.name.as_str()),
            download.quantization.as_deref(),
        ];
        download.repo == repo && names.contains(&version.as_deref())
    };
    let known = state
        .borrow()
        .downloads
        .iter()
        .find(|known| is_wanted(known))
        .cloned();
    let id = match known {
        Some(known) => {
            println!("Continues with {} bytes", known.loaded_bytes);
            downloads.resume(known.id)?;
            known.id
        }
        None => {
            let Some(order) = find(&hugging_face, &repo, version.as_deref())? else {
                return Ok(());
            };
            downloads.add(order)?
        }
    };
    follow(&downloads, id)
}

/// Everything goes into the two folders, whatever else the app knows.
fn paths(models: &Path, list: &Path) -> Result<Paths, Box<dyn Error>> {
    let real = Paths::real()?;
    let is_same = |folder: &Path, other: &Path| {
        let full = |path: &Path| path.canonicalize().unwrap_or_else(|_| PathBuf::from(path));
        full(folder).starts_with(full(other))
    };
    if is_same(models, &real.lmstudio_models) || is_same(list, &real.app_support) {
        return Err("this example does not write into the folders of the app".into());
    }
    Ok(Paths {
        lmstudio_models: models.to_owned(),
        app_support: list.to_owned(),
        ..Paths::under(list)
    })
}

/// `None` after a list of all versions
fn find(
    hugging_face: &HuggingFace,
    repo: &RepoId,
    wanted: Option<&str>,
) -> Result<Option<Order>, Box<dyn Error>> {
    let search = Search {
        query: Query::Model(repo.clone()),
        format: Format::Gguf,
        order: SearchOrder::Downloads,
    };
    let page = hugging_face.search(&search, None)?;
    let hit = page.hits.first().ok_or("there is no such model")?;
    let versions = hugging_face.versions(hit)?;
    let is_called = |version: &&Version| {
        wanted == Some(&version.name)
            || wanted.is_some() && wanted == version.quantization.as_deref()
    };
    if let Some(version) = versions.iter().find(is_called) {
        return Ok(Some(Order::new(hit, version)));
    }
    for version in &versions {
        let size = Language::English.size(version.size_bytes());
        println!("{size:<9} {} x {}", version.files.len(), version.name);
    }
    match wanted {
        Some(_) => Err("there is no such version".into()),
        None => Ok(None),
    }
}

fn follow(downloads: &Downloads, id: Id) -> Result<(), Box<dyn Error>> {
    let is_interrupted = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&is_interrupted);
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        if runtime.is_ok_and(|runtime| runtime.block_on(tokio::signal::ctrl_c()).is_ok()) {
            flag.store(true, Ordering::Relaxed);
        }
    });

    let state = downloads.watch();
    let start = Instant::now();
    let mut last = String::new();
    loop {
        if is_interrupted.swap(false, Ordering::Relaxed) {
            downloads.pause(id);
        }
        let download = state
            .borrow()
            .downloads
            .iter()
            .find(|known| known.id == id)
            .cloned();
        let download = download.ok_or("the download is gone")?;
        let line = describe(&download);
        if line != last {
            println!("{:7.1} s  {line}", start.elapsed().as_secs_f64());
            last = line;
        }
        match download.phase {
            Phase::Done => return Ok(()),
            Phase::Paused(None) => {
                println!("Paused. The same command continues.");
                return Ok(());
            }
            Phase::Paused(Some(problem)) | Phase::Failed(problem) => return Err(problem.into()),
            _ => thread::sleep(Duration::from_millis(300)),
        }
    }
}

/// With exact bytes, so nothing is hidden when a block is loaded twice
fn describe(download: &Download) -> String {
    let speed = download
        .bytes_per_second
        .map(|speed| format!("{:.2} MB/s", speed as f64 / 1e6));
    let left = download
        .time_left
        .map(|left| format!("{} s left", left.as_secs()));
    let phase = match &download.phase {
        Phase::NoConnection(why) => format!("NoConnection ({why})"),
        phase => format!("{phase:?}"),
    };
    format!(
        "{} of {} bytes  {phase}  {}  {}",
        download.loaded_bytes,
        download.size_bytes,
        speed.unwrap_or_default(),
        left.unwrap_or_default(),
    )
}
