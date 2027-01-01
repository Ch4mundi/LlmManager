//! What a deletion would do, and what speaks against it.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{Running, ollama};
use crate::control::Control;
use crate::llama_server::State;
use crate::lm_studio::{self, Instance};
use crate::model::{Model, Source, Status};
use crate::paths::Paths;
use crate::registry::{Entry, Runner};
use crate::scan::{Scan, finished_name};
use crate::splash;

/// Whoever still loads a file has written to it more recently than this.
const STILL_LOADING: Duration = Duration::from_secs(10 * 60);
/// The Finder leaves one in every folder that somebody has looked at. It belongs to nobody.
pub(super) const FINDER_FILE: &str = ".DS_Store";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    /// Id of a model
    Model(String),
    /// Files that belong to no model, see [`Scan::unassigned`]
    Files(Vec<PathBuf>),
}

/// The user agrees to all of this together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub target: Target,
    /// Of the model, with its quantization. For files the name of the only one, or of the folder in which they are
    pub name: String,
    pub source: Source,
    /// Everything that goes. Without the files of the Finder, which change when somebody looks
    pub files: Vec<PlannedFile>,
    pub stays: Vec<Staying>,
    /// All entries that start this model. They go with it.
    pub entries: Vec<Entry>,
    /// If there is anything here, a deletion is not possible.
    pub obstacles: Vec<Obstacle>,
    /// The folder of LM Studio or Ollama that all files are in
    pub(super) root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    pub path: PathBuf,
    pub size_bytes: u64,
}

/// A file that the model uses, but another one too
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staying {
    pub path: PathBuf,
    pub size_bytes: u64,
    /// Names of the others
    pub needed_by: Vec<String>,
}

/// A program that can have a model loaded
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holder {
    LlamaServer,
    LmStudio,
    Ollama,
    Splash,
}

/// Why nothing can be deleted at this moment
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obstacle {
    Runs(Holder),
    Loads(Holder),
    /// The program runs, but it does not say what it has loaded.
    Unclear(Holder),
    /// A test or a queue of tests, of whatever model
    Test,
    /// A download in the list of the app is not finished yet.
    Download,
    /// Somebody else is most likely still loading the files.
    StillLoading,
    /// `is_only`: the list has no other model that could be the default.
    Default {
        key: String,
        is_only: bool,
    },
    /// Another entry needs this file: it is in its flags, or it is the file that it starts.
    NamedBy {
        key: String,
        file: PathBuf,
    },
    /// The model list cannot be read, so nobody knows which entries need the files.
    NoList(String),
    /// Another start, stop or change is not finished yet.
    Busy,
    /// Data of Ollama that no model uses. Ollama removes it itself.
    LeftToOllama,
    /// Ollama does not run, and its program is not where it should be.
    NoOllama,
    /// The Ollama that runs has another folder, or another model with this name.
    UnknownToOllama,
}

impl Plan {
    pub fn is_possible(&self) -> bool {
        self.obstacles.is_empty()
    }

    /// Whether there is no way back
    pub fn is_final(&self) -> bool {
        self.source == Source::Ollama
    }

    pub fn size_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size_bytes).sum()
    }

    pub(super) fn is_of(&self, model: &Model) -> bool {
        matches!(&self.target, Target::Model(id) if *id == model.id)
    }

    fn uses(&self, file: &Path) -> bool {
        self.files.iter().any(|own| is_same_file(&own.path, file))
    }
}

/// The part of a plan that only depends on what the window knows anyway. `None` if there is nothing
/// (any more) to delete. Reads no file, except to compare paths.
pub fn outline(
    target: &Target,
    paths: &Paths,
    scan: &Scan,
    entries: &[&Entry],
    default_key: Option<&str>,
) -> Option<Plan> {
    let mut plan = match target {
        Target::Model(id) => {
            let model = scan.models.iter().find(|model| model.id == *id)?;
            let own = entries.iter().filter(|entry| entry.starts(model));
            Plan {
                entries: own.copied().cloned().collect(),
                ..of_model(model, paths, scan)?
            }
        }
        Target::Files(files) => of_files(files, paths, scan)?,
    };

    let is_default = |entry: &&Entry| default_key == Some(entry.key.as_str());
    if let Some(entry) = plan.entries.iter().find(is_default) {
        plan.obstacles.push(Obstacle::Default {
            key: entry.key.clone(),
            is_only: entries.len() == plan.entries.len(),
        });
    }
    for entry in entries.iter().filter(|entry| !plan.entries.contains(entry)) {
        let file = plan.files.iter().find(|file| names(entry, &file.path));
        if let Some(file) = file {
            let (key, file) = (entry.key.clone(), file.path.clone());
            plan.obstacles.push(Obstacle::NamedBy { key, file });
        }
    }
    if plan.source == Source::Ollama && matches!(target, Target::Files(_)) {
        plan.obstacles.push(Obstacle::LeftToOllama);
    }
    Some(plan)
}

fn is_finder_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == FINDER_FILE)
}

/// With the quantization, because a folder often has several of the same model. For Ollama, the name
/// alone says everything, and its commands need exactly that.
fn full_name(model: &Model) -> String {
    let name = &model.name;
    let is_part = |kind: &&String| !name.to_lowercase().contains(&kind.to_lowercase());
    match model.quantization.as_ref().filter(is_part) {
        Some(kind) if model.source == Source::LmStudio => format!("{name} {kind}"),
        _ => name.clone(),
    }
}

fn of_model(model: &Model, paths: &Paths, scan: &Scan) -> Option<Plan> {
    let models = scan.models.iter();
    let names: HashMap<&str, String> = models
        .map(|model| (model.id.as_str(), full_name(model)))
        .collect();
    let name = |id: &String| names.get(id.as_str()).unwrap_or(id).clone();
    let mut files = Vec::new();
    let mut stays = Vec::new();
    for file in model
        .owned_files()
        .filter(|file| !is_finder_file(&file.path))
    {
        let (path, size_bytes) = (file.path.clone(), file.size_bytes);
        if file.also_used_by.is_empty() {
            files.push(PlannedFile { path, size_bytes });
        } else {
            stays.push(Staying {
                path,
                size_bytes,
                needed_by: file.also_used_by.iter().map(name).collect(),
            });
        }
    }
    stays.extend(model.shared.iter().map(|file| Staying {
        path: file.path.clone(),
        size_bytes: file.size_bytes,
        needed_by: vec![name(&file.owner)],
    }));
    Some(Plan {
        target: Target::Model(model.id.clone()),
        name: full_name(model),
        source: model.source,
        root: root_of(&files, model.source, paths)?,
        files,
        stays,
        entries: Vec::new(),
        obstacles: Vec::new(),
    })
}

fn of_files(wanted: &[PathBuf], paths: &Paths, scan: &Scan) -> Option<Plan> {
    let mut files = Vec::new();
    for path in wanted {
        let file = scan.unassigned.iter().find(|file| file.path == *path)?;
        files.push(PlannedFile {
            path: file.path.clone(),
            size_bytes: file.size_bytes,
        });
    }
    let first = files.first()?;
    let source = match first.path.starts_with(&paths.ollama_models) {
        true => Source::Ollama,
        false => Source::LmStudio,
    };
    let named = match &files[..] {
        [only] => only.path.as_path(),
        _ => first.path.parent()?,
    };
    Some(Plan {
        target: Target::Files(wanted.to_vec()),
        name: named.file_name()?.to_string_lossy().into_owned(),
        source,
        root: root_of(&files, source, paths)?,
        files,
        stays: Vec::new(),
        entries: Vec::new(),
        obstacles: Vec::new(),
    })
}

/// `None` if a file is somewhere else, or if there is none
fn root_of(files: &[PlannedFile], source: Source, paths: &Paths) -> Option<PathBuf> {
    let root = match source {
        Source::LmStudio => &paths.lmstudio_models,
        Source::Ollama => &paths.ollama_models,
    };
    let is_inside = |file: &PlannedFile| file.path.starts_with(root);
    (!files.is_empty() && files.iter().all(is_inside)).then(|| root.clone())
}

/// The disks of most Macs ignore the case, and a path can lead over a link.
fn is_same_file(one: &Path, other: &Path) -> bool {
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    let real = |path: &Path| fs::canonicalize(path).ok();
    one == other
        || lower(one) == lower(other)
        || real(one).is_some_and(|one| real(other) == Some(one))
}

/// Whether the entry needs the file, as the file to start or anywhere in its flags. Not a list of
/// known flags: an unknown one would be missing in it. The folder of the file counts too.
fn names(entry: &Entry, file: &Path) -> bool {
    let is_it = |named: &str| {
        let named = Path::new(named);
        // `/` or the home folder would be every file.
        let is_near = || {
            file.parent()
                .is_some_and(|folder| is_same_file(named, folder))
        };
        named.is_absolute() && (is_same_file(named, file) || is_near())
    };
    let started = entry.runner.file();
    started.is_some_and(|started| is_same_file(started, file))
        || entry.extra_flags.iter().any(|word| {
            // `--lora=a.gguf`, `a.gguf,b.gguf` and `a.gguf:0.5`
            let value = word
                .split_once('=')
                .map_or(word.as_str(), |(_, value)| value);
            let mut parts = [word.as_str(), value].into_iter().chain(value.split(','));
            parts.any(|part| {
                is_it(part) || part.rsplit_once(':').is_some_and(|(path, _)| is_it(path))
            })
        })
}

/// What only the disk and the other programs know
pub(super) struct Look<'a> {
    pub control: &'a Control,
    pub running: &'a Running,
    pub scan: &'a Scan,
    pub entries: &'a [&'a Entry],
}

impl Look<'_> {
    pub fn obstacles(&self, plan: &Plan) -> Vec<Obstacle> {
        let model = self.scan.models.iter().find(|model| plan.is_of(model));
        let mut obstacles = Vec::new();
        obstacles.extend(self.in_llama_server(plan, model));
        obstacles.extend(match plan.source {
            Source::LmStudio => self.in_lm_studio(plan, model),
            Source::Ollama => self.in_ollama(plan, model),
        });
        obstacles.extend(self.in_splash(plan, model));
        let is_unfinished = is_unfinished(plan, model);
        let paths = self.control.paths();
        let is_occupied = match crate::download::occupied(paths) {
            Ok(occupied) => plan.files.iter().any(|file| {
                let path = file.path.strip_prefix(&plan.root).unwrap_or(&file.path);
                let path = path.to_string_lossy().to_lowercase();
                plan.source == Source::LmStudio && occupied.files.contains(&path)
            }),
            // Nobody knows which files belong to a download.
            Err(_) => is_unfinished && plan.source == Source::LmStudio,
        };
        if is_occupied {
            obstacles.push(Obstacle::Download);
        } else if is_unfinished && plan.files.iter().any(has_just_changed) {
            obstacles.push(Obstacle::StillLoading);
        }
        obstacles
    }

    /// Compares the file, because the same one can have several entries, and an entry can have changed
    /// since the start.
    fn in_llama_server(&self, plan: &Plan, model: Option<&Model>) -> Option<Obstacle> {
        let holder = Holder::LlamaServer;
        let Ok(status) = self.control.llama().status_or_stopped() else {
            return Some(Obstacle::Unclear(holder));
        };
        // Also if the file itself stays, because another model needs it
        let is_it = |file: &Path| {
            let mut own = model.into_iter().flat_map(Model::owned_files);
            plan.uses(file) || own.any(|own| is_same_file(&own.path, file))
        };
        let of_entry = || {
            let entry = status.entry(self.entries.iter().copied())?;
            match &entry.runner {
                Runner::LlamaCpp { file } => Some(is_it(file)),
                Runner::LmStudio { .. } | Runner::Splash { .. } => None,
            }
        };
        match (&status.state, &status.file) {
            (State::Stopped | State::Failed(_), _) => None,
            (State::Silent | State::Other, _) => Some(Obstacle::Unclear(holder)),
            (State::Ready { .. }, Some(file)) => is_it(file).then_some(Obstacle::Runs(holder)),
            (State::Ready { .. }, None) => match of_entry() {
                Some(is_it) => is_it.then_some(Obstacle::Runs(holder)),
                None => Some(Obstacle::Unclear(holder)),
            },
            // After a crash, launchd starts it again.
            (State::Loading { .. } | State::Crashed, _) => match of_entry() {
                Some(is_it) => is_it.then_some(Obstacle::Loads(holder)),
                None => Some(Obstacle::Unclear(holder)),
            },
        }
    }

    /// Also for a Splash of the terminal, and for one that has put its model aside: it reads the files
    /// again for the next question.
    fn in_splash(&self, plan: &Plan, model: Option<&Model>) -> Option<Obstacle> {
        let holder = Holder::Splash;
        let Some(used) = self.control.splash().used_files() else {
            return Some(Obstacle::Unclear(holder));
        };
        let own = || model.into_iter().flat_map(Model::owned_files);
        let is_it =
            |file: &PathBuf| plan.uses(file) || own().any(|own| is_same_file(&own.path, file));
        if !used.iter().any(is_it) {
            return None;
        }
        let is_loading = |status: splash::Status| {
            matches!(status.state, splash::State::Loading { .. }) && status.others.is_empty()
        };
        let status = self.control.splash_status();
        Some(match status.is_ok_and(is_loading) {
            true => Obstacle::Loads(holder),
            false => Obstacle::Runs(holder),
        })
    }

    fn in_lm_studio(&self, plan: &Plan, model: Option<&Model>) -> Option<Obstacle> {
        let holder = Holder::LmStudio;
        // Cancelled by the user, but LM Studio may finish it nevertheless.
        if let Some(name) = self.control.late_load() {
            let is_named = |entry: &&Entry| entry.model_name() == name;
            let is_known = self.entries.iter().copied().any(|entry| is_named(&entry));
            if plan.entries.iter().any(|entry| is_named(&entry)) || !is_known {
                return Some(Obstacle::Loads(holder));
            }
        }
        let loaded = match self.control.lm_studio().status() {
            lm_studio::State::Running { loaded, .. } => loaded,
            lm_studio::State::Silent | lm_studio::State::Unclear => {
                return Some(Obstacle::Unclear(holder));
            }
            // It can also run without its server, and then only its window knows what is loaded.
            lm_studio::State::Closed => {
                let runs = self.running.any(|path| self.is_lm_studio(path));
                return runs.then_some(Obstacle::Unclear(holder));
            }
        };
        let is_it = |instance: &Instance| {
            let has_key = |entry: &Entry| match &entry.runner {
                Runner::LmStudio { lms_key } => instance.key.as_ref() == Some(lms_key),
                Runner::LlamaCpp { .. } | Runner::Splash { .. } => false,
            };
            model.is_some_and(|model| instance.is_of(model)) || plan.entries.iter().any(has_key)
        };
        if loaded.iter().any(is_it) {
            return Some(Obstacle::Runs(holder));
        }
        // LM Studio names no files. If a loaded model is none of those on the disk, it may be this one.
        let is_unknown = |instance: &&Instance| {
            let is_other = self.scan.models.iter().any(|other| instance.is_of(other));
            !is_other && may_be_from(instance, plan)
        };
        (loaded.iter().find(is_unknown)).map(|_| Obstacle::Unclear(holder))
    }

    /// The app, or its service without a window. `lms` itself holds no model.
    fn is_lm_studio(&self, program: &Path) -> bool {
        let home = &self.control.paths().home;
        let is_tool = program.file_name().is_some_and(|name| name == "lms");
        program.iter().any(|part| part == "LM Studio.app")
            || program.starts_with(home.join(".lmstudio")) && !is_tool
    }

    fn in_ollama(&self, plan: &Plan, model: Option<&Model>) -> Option<Obstacle> {
        let holder = Holder::Ollama;
        let port = self.control.ollama_port();
        if !ollama::is_open(port) {
            // It has just been started, or it uses another port.
            let is_ollama = |path: &Path| {
                let name = path.file_name().unwrap_or_default();
                name.eq_ignore_ascii_case("ollama")
            };
            if self.running.any(is_ollama) {
                return Some(Obstacle::Unclear(holder));
            }
            let is_installed = ollama::is_installed(self.control.paths());
            return (!is_installed).then_some(Obstacle::NoOllama);
        }
        let Some(loaded) = self.control.ollama() else {
            return Some(Obstacle::Unclear(holder));
        };
        match model.map(|model| ollama::knows(self.control.paths(), port, model)) {
            Some(Some(false)) => return Some(Obstacle::UnknownToOllama),
            Some(None) => return Some(Obstacle::Unclear(holder)),
            Some(Some(true)) | None => {}
        }
        let goes: BTreeSet<&Path> = plan.files.iter().map(|file| file.path.as_path()).collect();
        for loaded in loaded {
            let of_name =
                |model: &&Model| model.source == Source::Ollama && model.name == loaded.name;
            let Some(other) = self.scan.models.iter().find(of_name) else {
                return Some(Obstacle::Unclear(holder));
            };
            let mut files = other.owned_files().map(|file| file.path.as_path());
            let is_it = model.is_some_and(|model| model.id == other.id);
            if is_it || files.any(|file| goes.contains(file)) {
                return Some(Obstacle::Runs(holder));
            }
        }
        None
    }
}

/// Whether this could be one of the files. The publisher is the first folder, also in LM Studio.
fn may_be_from(instance: &Instance, plan: &Plan) -> bool {
    let Some(publisher) = &instance.publisher else {
        return true;
    };
    plan.files.iter().any(|file| {
        let relative = file.path.strip_prefix(&plan.root).unwrap_or(&file.path);
        let folder = relative.iter().next().unwrap_or_default();
        folder.eq_ignore_ascii_case(publisher)
    })
}

/// Only then, the time of the last change matters: nobody loads into a model that is complete.
fn is_unfinished(plan: &Plan, model: Option<&Model>) -> bool {
    let has_other_name = |file: &PlannedFile| {
        let name = file.path.file_name().unwrap_or_default().to_string_lossy();
        // hf and Ollama add these.
        finished_name(&name) != name || name.ends_with(".incomplete") || name.contains("-partial")
    };
    model.is_some_and(|model| model.status != Status::Ready)
        || plan.files.iter().any(has_other_name)
}

fn has_just_changed(file: &PlannedFile) -> bool {
    let changed = fs::symlink_metadata(&file.path).and_then(|file| file.modified());
    // A time in the future means a clock that was wrong, and says nothing about the past.
    changed.is_ok_and(|changed| {
        SystemTime::now()
            .duration_since(changed)
            .map_or(true, |age| age < STILL_LOADING)
    })
}
