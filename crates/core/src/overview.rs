//! What the Models screen shows: every model with its verdict, searched, filtered and sorted.
//!
//! [`Overview::read`] and [`StartList::open`] read files and start programs, so they must not run
//! where the window is drawn. Everything else is only arithmetic.

use std::cmp::Reverse;
use std::io;

use crate::disk;
use crate::import_zsh::{self, ImportError, Notice};
use crate::memory::{
    EstimateKind, Judgement, LimitError, MemoryLimit, Setup, Verdict, default_context,
};
use crate::model::{Model, Source, Status};
use crate::paths::Paths;
use crate::registry::{Entry, Runner};
use crate::scan::{Scan, scan};
use crate::splash;

/// The state of this Mac at one moment.
#[derive(Debug)]
pub struct Overview {
    pub scan: Scan,
    pub limit: Result<MemoryLimit, LimitError>,
    pub free_bytes: io::Result<u64>,
}

impl Overview {
    pub fn read(paths: &Paths) -> Self {
        Self {
            scan: scan(paths),
            limit: MemoryLimit::read(),
            free_bytes: disk::free_bytes(paths),
        }
    }

    pub fn limit(&self) -> Option<MemoryLimit> {
        self.limit.as_ref().ok().copied()
    }

    pub fn model(&self, id: &str) -> Option<&Model> {
        self.scan.models.iter().find(|model| model.id == id)
    }

    /// Size of all models, without files that belong to none.
    pub fn model_bytes(&self) -> u64 {
        self.scan.models.iter().map(|model| model.size_bytes).sum()
    }
}

/// An entry of `models.toml` with what its flags mean for the memory.
#[derive(Debug, Clone)]
pub struct Configured {
    pub entry: Entry,
    pub setup: Setup,
    /// This model starts if no other one is chosen.
    pub is_default: bool,
    pub is_file_missing: bool,
}

impl Configured {
    /// Reads the files that the flags name.
    pub fn new(entry: Entry, default_key: Option<&str>) -> Self {
        Self {
            setup: Setup::of_entry(&entry),
            is_default: default_key == Some(&entry.key),
            is_file_missing: entry.is_file_missing(),
            entry,
        }
    }
}

/// The models that can be started.
#[derive(Debug, Clone, Default)]
pub struct StartList {
    pub entries: Vec<Configured>,
    /// Set if the list was imported just now
    pub imported: Option<Vec<Notice>>,
}

impl StartList {
    /// Creates `models.toml` from the list of the terminal commands if it does not exist yet.
    /// This can take some seconds.
    pub fn open(paths: &Paths) -> Result<Self, ImportError> {
        let opened = import_zsh::open(paths)?;
        let default_key = opened.registry.default_key.as_deref();
        let entries = opened.registry.entries.into_iter();
        Ok(Self {
            entries: entries
                .map(|entry| Configured::new(entry, default_key))
                .collect(),
            imported: opened.imported,
        })
    }

    pub fn entries_for(&self, model: &Model) -> impl Iterator<Item = &Configured> {
        self.entries
            .iter()
            .filter(|configured| configured.entry.starts(model))
    }

    /// The entry whose flags count if none is chosen: the default model, else the first one.
    pub fn main_entry(&self, model: &Model) -> Option<&Configured> {
        self.entries_for(model)
            .find(|configured| configured.is_default)
            .or_else(|| self.entries_for(model).next())
    }

    /// The entry that starts a model in LM Studio with this context. Without one in the list it is
    /// a new one, which [`crate::registry::Registry::remember`] saves.
    pub fn lm_studio_entry(&self, lms_key: &str, context: u64) -> Entry {
        let starts = |entry: &&Entry| match &entry.runner {
            Runner::LmStudio { lms_key: other } => other == lms_key,
            Runner::LlamaCpp { .. } | Runner::Splash { .. } => false,
        };
        let entries = || self.entries.iter().map(|configured| &configured.entry);
        match entries().find(starts) {
            Some(entry) => Entry {
                context,
                ..entry.clone()
            },
            None => {
                let taken: Vec<&str> = entries().map(|entry| entry.key.as_str()).collect();
                Entry::for_lm_studio(lms_key, context, &taken)
            }
        }
    }

    /// A new entry that starts the model in Splash, which [`crate::registry::Registry::remember`]
    /// saves. `None` if there is one already, or if Splash is no choice for this model.
    pub fn new_splash_entry(&self, model: &Model) -> Option<Entry> {
        if !splash::knows(model) {
            return None;
        }
        let is_splash = |c: &&Configured| matches!(c.entry.runner, Runner::Splash { .. });
        if self.entries_for(model).any(|c| is_splash(&c)) {
            return None;
        }
        let file = &model.files.first()?.path;
        let name = self
            .main_entry(model)
            .map_or(model.name.as_str(), |main| &main.entry.key);
        let taken: Vec<&str> = self.entries.iter().map(|c| c.entry.key.as_str()).collect();
        let context = default_context(model);
        Some(Entry::for_splash(file, name, context, &taken))
    }

    /// The program of the entry, if its key alone does not say it: another program can start the same
    /// model too.
    pub fn program_of(&self, entry: &Entry) -> Option<&'static str> {
        let file = entry.runner.file()?;
        let program = entry.runner.program();
        let mut others = self
            .entries
            .iter()
            .map(|configured| &configured.entry.runner);
        others
            .any(|other| other.file() == Some(file) && other.program() != program)
            .then_some(program)
    }

    /// The entry `key` if it starts this model, else the main entry.
    pub fn entry_or_main(&self, model: &Model, key: Option<&str>) -> Option<&Configured> {
        self.entries_for(model)
            .find(|configured| Some(configured.entry.key.as_str()) == key)
            .or_else(|| self.main_entry(model))
    }
}

/// What a model needs when it is started without further choices: with the flags of its main entry
/// and the usual context.
pub fn usual_judgement(model: &Model, list: &StartList, limit: Option<MemoryLimit>) -> Judgement {
    judge(model, list.main_entry(model), default_context(model), limit)
}

/// Uses the flags of the entry, or none if there is no entry.
pub fn judge(
    model: &Model,
    configured: Option<&Configured>,
    context: u64,
    limit: Option<MemoryLimit>,
) -> Judgement {
    match configured {
        Some(configured) => configured.setup.judge(model, context, limit),
        None => Setup::default().judge(model, context, limit),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// Words that must all appear somewhere: name, file, architecture, key and so on
    pub search: String,
    pub source: Option<Source>,
    pub verdict: Option<Verdict>,
}

impl Filter {
    pub fn is_active(&self) -> bool {
        !self.search.trim().is_empty() || self.source.is_some() || self.verdict.is_some()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    /// The biggest first
    Size,
    /// The best first, then the one that needs the least
    Verdict,
}

impl Sort {
    pub const ALL: [Self; 3] = [Self::Name, Self::Size, Self::Verdict];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row<'a> {
    pub model: &'a Model,
    pub judgement: Judgement,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rows<'a> {
    pub ready: Vec<Row<'a>>,
    /// Incomplete, damaged or still downloading
    pub unusable: Vec<Row<'a>>,
}

impl Rows<'_> {
    pub fn len(&self) -> usize {
        self.ready.len() + self.unusable.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub fn rows<'a>(overview: &'a Overview, list: &StartList, filter: &Filter, sort: Sort) -> Rows<'a> {
    let words: Vec<String> = filter
        .search
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let mut rows: Vec<Row> = overview
        .scan
        .models
        .iter()
        .filter(|model| filter.source.is_none_or(|source| model.source == source))
        .filter(|model| {
            let text = searchable(model, list);
            words.iter().all(|word| text.contains(word))
        })
        .map(|model| Row {
            model,
            judgement: usual_judgement(model, list, overview.limit()),
        })
        .filter(|row| {
            filter
                .verdict
                .is_none_or(|verdict| row.judgement.verdict == verdict)
        })
        .collect();

    // The ids keep the order stable for models with the same name.
    rows.sort_by_cached_key(|row| (row.model.name.to_lowercase(), row.model.id.clone()));
    match sort {
        Sort::Name => {}
        Sort::Size => rows.sort_by_key(|row| Reverse(row.model.size_bytes)),
        Sort::Verdict => rows.sort_by_key(|row| {
            let need = match row.judgement.need.kind() {
                EstimateKind::About(bytes)
                | EstimateKind::AtMost(bytes)
                | EstimateKind::AtLeast(bytes) => bytes,
                EstimateKind::Unknown => u64::MAX,
            };
            let verdict = row.judgement.verdict;
            let rank = Verdict::ALL.iter().position(|&other| other == verdict);
            (rank, need)
        }),
    }
    let (ready, unusable) = rows
        .into_iter()
        .partition(|row| row.model.status == Status::Ready);
    Rows { ready, unusable }
}

fn searchable(model: &Model, list: &StartList) -> String {
    let mut parts = vec![
        model.name.as_str(),
        model.id.as_str(),
        model.source.name(),
        model.format.name(),
    ];
    parts.extend(model.quantization.as_deref());
    parts.extend(model.architecture.as_deref());
    for configured in list.entries_for(model) {
        parts.extend([
            configured.entry.key.as_str(),
            configured.entry.alias.as_str(),
        ]);
    }
    // A line break cannot be part of a search word, so no word matches across two parts.
    parts.join("\n").to_lowercase()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::memory::WhyUnknown;
    use crate::model::{Format, Missing, ModelFile};
    use crate::registry::{Registry, Runner};

    const GB: u64 = 1_000_000_000;
    const LIMIT: MemoryLimit = MemoryLimit {
        bytes: 20 * GB,
        macos_default: false,
    };

    /// A model whose need is known: MLX with a cache of 65,536 * 4,000 bytes.
    fn model(name: &str, gigabytes: u64) -> Model {
        let mut layout = crate::mlx::MlxLayout {
            layers: Some(10),
            kv_heads: Some(1),
            head_length: Some(100),
            ..Default::default()
        };
        layout.heads = Some(1);
        Model {
            id: format!("lmstudio:publisher/{name}"),
            name: name.to_owned(),
            source: Source::LmStudio,
            format: Format::Mlx,
            files: vec![ModelFile {
                path: Path::new("/models/publisher").join(name).join("m"),
                size_bytes: gigabytes * GB,
                also_used_by: Vec::new(),
            }],
            helpers: Vec::new(),
            shared: Vec::new(),
            size_bytes: gigabytes * GB,
            quantization: Some("4bit".to_owned()),
            architecture: Some("test".to_owned()),
            max_context: Some(131_072),
            status: Status::Ready,
            lms_key: Some(format!("key/{name}")),
            gguf: None,
            mlx: Some(layout),
        }
    }

    fn overview(models: Vec<Model>) -> Overview {
        Overview {
            scan: Scan {
                total_bytes: models.iter().map(|model| model.size_bytes).sum(),
                models,
                ..Scan::default()
            },
            limit: Ok(LIMIT),
            free_bytes: Ok(GB),
        }
    }

    fn configured(key: &str, lms_key: &str, flags: &[&str]) -> Configured {
        let flags: Vec<String> = flags.iter().map(|&flag| flag.to_owned()).collect();
        Configured {
            setup: Setup::from_flags(&flags),
            entry: Entry {
                key: key.to_owned(),
                runner: Runner::LmStudio {
                    lms_key: lms_key.to_owned(),
                },
                alias: format!("{key}-alias"),
                context: 65_536,
                extra_flags: flags,
                description: String::new(),
                notes: String::new(),
            },
            is_default: false,
            is_file_missing: false,
        }
    }

    fn names<'a>(rows: &[Row<'a>]) -> Vec<&'a str> {
        rows.iter().map(|row| row.model.name.as_str()).collect()
    }

    fn several() -> Overview {
        let mut incomplete = model("broken", 5);
        incomplete.status = Status::Incomplete {
            missing: vec![Missing::Tokenizer],
        };
        let mut other = model("ollama", 9);
        other.source = Source::Ollama;
        let mut unknown = model("mystery", 1);
        unknown.mlx = None;
        overview(vec![
            model("Zebra", 6),
            model("alpha", 17),
            model("Huge", 30),
            incomplete,
            other,
            unknown,
        ])
    }

    #[test]
    fn sorting() {
        let overview = several();
        let sorted = |sort| {
            let rows = rows(&overview, &StartList::default(), &Filter::default(), sort);
            assert_eq!(names(&rows.unusable), ["broken"]);
            names(&rows.ready)
        };
        assert_eq!(
            sorted(Sort::Name),
            ["alpha", "Huge", "mystery", "ollama", "Zebra"]
        );
        assert_eq!(
            sorted(Sort::Size),
            ["Huge", "alpha", "ollama", "Zebra", "mystery"]
        );
        assert_eq!(
            sorted(Sort::Verdict),
            ["Zebra", "ollama", "alpha", "Huge", "mystery"]
        );
    }

    #[test]
    fn a_model_gets_an_entry_for_splash() {
        let mut model = model("Qwen4-35B-A3B", 17);
        model.format = Format::Gguf;
        let file = model.files[0].path.clone();
        let entry = |key: &str, runner| Configured {
            entry: Entry {
                runner,
                ..configured(key, "", &[]).entry
            },
            ..configured(key, "", &[])
        };
        let mut list = StartList::default();
        assert_eq!(list.new_splash_entry(&model), None);
        model.architecture = Some("qwen4exp".to_owned());
        let new = list.new_splash_entry(&model).unwrap();
        assert_eq!(new.key, "qwen4-35b-a3b-splash");

        // Named after the one that is there, which stays the main one
        let in_llama_cpp = Runner::LlamaCpp { file: file.clone() };
        list.entries = vec![entry("qwen4", in_llama_cpp)];
        let new = list.new_splash_entry(&model).unwrap();
        let expected = Runner::Splash { file };
        assert_eq!((new.key.as_str(), &new.runner), ("qwen4-splash", &expected));
        assert_eq!((new.context, &new.extra_flags[..]), (65_536, &[][..]));
        assert_eq!(list.program_of(&list.entries[0].entry), None);

        list.entries.push(entry(&new.key, new.runner));
        assert_eq!(list.new_splash_entry(&model), None);
        assert_eq!(list.main_entry(&model).unwrap().entry.key, "qwen4");
        let programs = list.entries.iter().map(|c| list.program_of(&c.entry));
        let programs: Vec<_> = programs.collect();
        assert_eq!(programs, [Some("llama.cpp"), Some("Splash")]);

        // Only a file of LM Studio, and nothing that runs there
        model.source = Source::Ollama;
        assert_eq!(StartList::default().new_splash_entry(&model), None);
    }

    #[test]
    fn filters_and_search() {
        let overview = several();
        let list = StartList {
            entries: vec![configured("quick", "key/alpha", &[])],
            imported: None,
        };
        let found = |filter: Filter| {
            let rows = rows(&overview, &list, &filter, Sort::Name);
            [names(&rows.ready), names(&rows.unusable)].concat()
        };
        let search = |search: &str| {
            found(Filter {
                search: search.to_owned(),
                ..Filter::default()
            })
        };
        assert_eq!(search("  ZEB "), ["Zebra"]);
        assert_eq!(search("quick"), ["alpha"]);
        assert_eq!(search("quick-alias mlx"), ["alpha"]);
        assert_eq!(search("publisher broken"), ["broken"]);
        assert!(search("alpha zebra").is_empty());
        assert_eq!(search("").len(), overview.scan.models.len());

        let source = |source| {
            found(Filter {
                source: Some(source),
                ..Filter::default()
            })
        };
        assert_eq!(source(Source::Ollama), ["ollama"]);
        assert_eq!(source(Source::LmStudio).len(), 5);

        let verdict = |verdict| {
            found(Filter {
                verdict: Some(verdict),
                ..Filter::default()
            })
        };
        assert_eq!(verdict(Verdict::Fits), ["ollama", "Zebra"]);
        assert_eq!(verdict(Verdict::Tight), ["alpha"]);
        assert_eq!(verdict(Verdict::TooBig), ["Huge"]);
        assert_eq!(verdict(Verdict::Unknown), ["mystery", "broken"]);

        assert!(!Filter::default().is_active());
        let blank = Filter {
            search: "  ".to_owned(),
            ..Filter::default()
        };
        assert!(!blank.is_active());
    }

    #[test]
    fn the_reason_for_unknown() {
        let reason = |model: &Model, flags: &[&str], limit| {
            let configured = configured("k", "key", flags);
            let judgement = judge(model, Some(&configured), 65_536, limit);
            assert_eq!(judgement.verdict, Verdict::Unknown);
            judgement.why_unknown.unwrap()
        };
        let good = model("good", 5);
        let mut broken = model("broken", 5);
        broken.status = Status::Downloading;
        let mut silent = model("silent", 5);
        silent.mlx = None;
        let limit = Some(LIMIT);

        assert_eq!(reason(&broken, &[], limit), WhyUnknown::ModelNotReady);
        assert_eq!(reason(&silent, &[], limit), WhyUnknown::MissingValues);
        assert_eq!(reason(&good, &[], None), WhyUnknown::NoLimit);
        assert_eq!(
            reason(&good, &["-md", "/no/draft.gguf"], limit),
            WhyUnknown::MissingFiles(vec![PathBuf::from("/no/draft.gguf")])
        );
        let mut gguf = model("gguf", 5);
        gguf.format = Format::Gguf;
        assert_eq!(
            reason(&gguf, &["--cache-type-k", "q9"], limit),
            WhyUnknown::CacheType
        );
        // The config does not say which layers need a cache, so 10 GB is only the upper bound.
        let mut wide = model("wide", 15);
        if let Some(layout) = &mut wide.mlx {
            layout.head_length = Some(4_000);
        }
        assert_eq!(reason(&wide, &[], limit), WhyUnknown::MaybeTooBig);

        let fits = judge(&good, None, 65_536, limit);
        assert_eq!((fits.verdict, fits.why_unknown), (Verdict::Fits, None));
        assert_eq!(fits.limit, limit);
    }

    #[test]
    fn a_model_with_several_entries() {
        let model = model("m", 5);
        let mut list = StartList {
            entries: vec![
                configured("other", "key/x", &[]),
                configured("first", "key/m", &[]),
                configured("second", "key/m", &[]),
            ],
            imported: None,
        };
        let key = |configured: Option<&Configured>| configured.unwrap().entry.key.clone();
        assert_eq!(list.entries_for(&model).count(), 2);
        assert_eq!(key(list.main_entry(&model)), "first");
        assert_eq!(key(list.entry_or_main(&model, Some("second"))), "second");
        assert_eq!(key(list.entry_or_main(&model, Some("other"))), "first");
        list.entries[2].is_default = true;
        assert_eq!(key(list.main_entry(&model)), "second");
        assert!(StartList::default().main_entry(&model).is_none());
    }

    #[test]
    fn opening_a_list_reads_flags_and_default() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        assert!(StartList::open(&paths).unwrap().entries.is_empty());

        let entry = |key: &str, file: &Path| Entry {
            runner: Runner::LlamaCpp {
                file: file.to_owned(),
            },
            ..configured(key, "", &[]).entry
        };
        let file = root.path().join("there.gguf");
        fs::write(&file, "x").unwrap();
        let registry = Registry {
            default_key: Some("b".to_owned()),
            entries: vec![
                entry("a", &root.path().join("gone.gguf")),
                entry("b", &file),
            ],
        };
        registry.save(&paths).unwrap();

        let list = StartList::open(&paths).unwrap();
        assert!(list.imported.is_none());
        let facts: Vec<_> = list
            .entries
            .iter()
            .map(|c| (c.entry.key.as_str(), c.is_default, c.is_file_missing))
            .collect();
        assert_eq!(facts, [("a", false, true), ("b", true, false)]);
    }
}
