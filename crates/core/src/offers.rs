//! What the Find screen shows about the versions of one model: what each one needs, whether it is on
//! this Mac already, and which one to take. Only arithmetic, so it can follow every change at once.

use crate::hugging_face::{Checked, Installed, RepoId, Version, installed, recommended};
use crate::memory::{Judgement, MemoryLimit, Verdict};
use crate::model::{Model, Status};
use crate::overview::{StartList, usual_judgement};

#[derive(Debug, Clone, PartialEq)]
pub struct Offer<'a> {
    /// Its place in the list that was given
    pub index: usize,
    pub version: &'a Version,
    pub checked: Option<&'a Checked>,
    pub installed: Option<Installed<'a>>,
    /// `None` until it is known. For a model that is on this Mac, it is the one of the Models screen.
    pub judgement: Option<Judgement>,
    /// Key of the entry whose extra flags are part of the judgement
    pub flags_of: Option<&'a str>,
}

/// Which version to take. The numbers are positions in [`Offers::all`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advice {
    Take(usize),
    /// Fits, but needs nearly the whole limit, and no smaller one is there.
    BarelyFits(usize),
    /// There is no verdict for this one, and none of the others fits.
    Unclear(usize),
    /// This one needs the least, and it is still too much.
    NothingFits(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Offers<'a> {
    /// The smallest first: when those that are too big are folded away, they disappear from the
    /// end, and the others stay where they are.
    pub all: Vec<Offer<'a>>,
    /// `None` as long as nothing was checked
    pub advice: Option<Advice>,
}

impl<'a> Offers<'a> {
    /// `versions` in the order of [`crate::hugging_face::HuggingFace::versions`], with what is known
    /// about each one so far.
    pub fn new(
        repo: &RepoId,
        versions: impl IntoIterator<Item = (&'a Version, Option<&'a Checked>)>,
        models: &'a [Model],
        list: &'a StartList,
        limit: Option<MemoryLimit>,
    ) -> Self {
        let offer = |(index, (version, checked)): (usize, (&'a Version, Option<&'a Checked>))| {
            let installed = installed(repo, version, models);
            // The Models screen has no verdict for a model that is not complete.
            let here = match installed {
                Some(Installed::Same(model)) if model.status == Status::Ready => Some(model),
                _ => None,
            };
            let entry = here.and_then(|model| list.main_entry(model));
            Offer {
                index,
                version,
                checked,
                installed,
                judgement: match here {
                    Some(model) => Some(usual_judgement(model, list, limit)),
                    None => checked.map(|checked| checked.judge(limit)),
                },
                flags_of: entry
                    .filter(|configured| !configured.entry.extra_flags.is_empty())
                    .map(|configured| configured.entry.key.as_str()),
            }
        };
        let mut all: Vec<Offer> = versions.into_iter().enumerate().map(offer).collect();
        all.reverse();
        Self {
            advice: advice(&all),
            all,
        }
    }

    /// Whether a larger version than this one fits too, but leaves hardly any room.
    pub fn has_larger_tight(&self, position: usize) -> bool {
        let is_tight = |offer: &Offer| {
            let judgement = offer.judgement.as_ref();
            judgement.is_some_and(|judgement| judgement.verdict == Verdict::Tight)
        };
        self.all[position + 1..].iter().any(is_tight)
    }
}

fn advice(offers: &[Offer]) -> Option<Advice> {
    let sizes = offers
        .iter()
        .map(|offer| (offer.version.size_bytes(), offer.judgement.as_ref()));
    if let Some(best) = recommended(sizes) {
        return Some(Advice::Take(best));
    }
    let least = |verdict: Verdict| {
        let judged = offers.iter().enumerate().filter_map(|(position, offer)| {
            let judgement = offer.judgement.as_ref()?;
            let need = judgement.need.high().unwrap_or(judgement.need.low());
            (judgement.verdict == verdict).then_some((need, position))
        });
        judged.min().map(|(_, position)| position)
    };
    least(Verdict::Tight)
        .map(Advice::BarelyFits)
        .or_else(|| least(Verdict::Unknown).map(Advice::Unclear))
        .or_else(|| least(Verdict::TooBig).map(Advice::NothingFits))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::hugging_face::{Basis, RemoteFile};
    use crate::memory::WhyUnknown;
    use crate::mlx::MlxLayout;
    use crate::model::{Format, ModelFile, Source};
    use crate::overview::{Configured, Overview, Sort, rows};
    use crate::registry::{Entry, Runner};
    use crate::scan::Scan;

    const GB: u64 = 1_000_000_000;

    fn repo() -> RepoId {
        RepoId::parse("a/M-GGUF").unwrap()
    }

    fn version(name: &str, size_bytes: u64) -> Version {
        Version {
            name: name.to_owned(),
            quantization: None,
            files: vec![RemoteFile {
                path: format!("{name}.gguf"),
                size_bytes,
                checksum: None,
            }],
        }
    }

    /// Its cache is tiny, so it needs the size of its files and 5 % more.
    fn checked(version: &Version) -> Checked {
        let layout = MlxLayout {
            layers: Some(1),
            heads: Some(1),
            kv_heads: Some(1),
            head_length: Some(1),
            ..MlxLayout::default()
        };
        Checked {
            model: model(version, Some(layout)),
            basis: Basis::Own,
        }
    }

    fn model(version: &Version, mlx: Option<MlxLayout>) -> Model {
        let files = version.files.iter().map(|file| ModelFile {
            path: Path::new("a/M-GGUF").join(&file.path),
            size_bytes: file.size_bytes,
            also_used_by: Vec::new(),
        });
        Model {
            id: format!("lmstudio:a/M-GGUF/{}.gguf", version.name),
            name: version.name.clone(),
            source: Source::LmStudio,
            format: Format::Mlx,
            files: files.collect(),
            helpers: Vec::new(),
            shared: Vec::new(),
            size_bytes: version.size_bytes(),
            quantization: None,
            architecture: None,
            max_context: None,
            status: Status::Ready,
            lms_key: None,
            gguf: None,
            mlx,
        }
    }

    fn limit() -> Option<MemoryLimit> {
        Some(MemoryLimit {
            bytes: 20 * GB,
            macos_default: false,
        })
    }

    /// The advice for versions with these sizes in GB, the largest first
    fn advice_for(sizes: &[u64]) -> Option<Advice> {
        let versions: Vec<Version> = sizes.iter().map(|gb| version("M", gb * GB)).collect();
        let checked: Vec<Checked> = versions.iter().map(checked).collect();
        let versions = versions.iter().zip(checked.iter().map(Some));
        let list = StartList::default();
        Offers::new(&repo(), versions, &[], &list, limit()).advice
    }

    #[test]
    fn which_version_to_take() {
        // 19 GB are 95 % of the limit, and 18 GB of files need 18.9 GB.
        assert_eq!(advice_for(&[30, 19, 18, 10]), Some(Advice::Take(1)));
        assert_eq!(advice_for(&[10]), Some(Advice::Take(0)));
        assert_eq!(advice_for(&[30, 19]), Some(Advice::BarelyFits(0)));
        assert_eq!(advice_for(&[60, 40, 30]), Some(Advice::NothingFits(0)));
        assert_eq!(advice_for(&[]), None);
    }

    #[test]
    fn the_smallest_comes_first_and_unknown_ones_keep_their_place() {
        let versions = [30, 19, 18, 10].map(|gb| version(&format!("M{gb}"), gb * GB));
        let known = [1, 2, 3].map(|index| checked(&versions[index]));
        let all_known = [None, Some(&known[0]), Some(&known[1]), Some(&known[2])];
        let list = StartList::default();
        let offers = Offers::new(&repo(), versions.iter().zip(all_known), &[], &list, limit());
        let names: Vec<&str> = offers.all.iter().map(|o| o.version.name.as_str()).collect();
        assert_eq!(names, ["M10", "M18", "M19", "M30"]);
        let indexes: Vec<usize> = offers.all.iter().map(|offer| offer.index).collect();
        assert_eq!(indexes, [3, 2, 1, 0]);
        assert_eq!(offers.all[3].judgement, None);
        assert_eq!(offers.advice, Some(Advice::Take(1)));
        // M19 needs 99.75 % of the limit.
        assert!(offers.has_larger_tight(1));
        assert!(!offers.has_larger_tight(2) && !offers.has_larger_tight(3));

        let none = versions.iter().map(|version| (version, None));
        assert_eq!(Offers::new(&repo(), none, &[], &list, limit()).advice, None);
    }

    #[test]
    fn without_a_limit_or_values_nothing_is_recommended() {
        let versions = [version("M", 30 * GB), version("M", 10 * GB)];
        let checked = [&versions[0], &versions[1]].map(checked);
        let list = StartList::default();
        let pairs = || versions.iter().zip(checked.iter().map(Some));
        let offers = Offers::new(&repo(), pairs(), &[], &list, None);
        assert_eq!(offers.advice, Some(Advice::Unclear(0)));
        let why = |offers: &Offers| offers.all[0].judgement.clone().unwrap().why_unknown;
        assert_eq!(why(&offers), Some(WhyUnknown::NoLimit));

        // The smallest says too little about itself, and the other one does not fit.
        let unclear = Checked {
            model: model(&versions[1], None),
            basis: Basis::Own,
        };
        let pairs = versions.iter().zip([Some(&checked[0]), Some(&unclear)]);
        let offers = Offers::new(&repo(), pairs, &[], &list, limit());
        assert_eq!(offers.advice, Some(Advice::Unclear(0)));
        assert_eq!(why(&offers), Some(WhyUnknown::MissingValues));
    }

    /// The flags of the user count on both screens.
    #[test]
    fn an_installed_model_has_the_same_verdict_as_on_the_models_screen() {
        let versions = [version("M-Q8_0", 18 * GB), version("M-Q4_0", 10 * GB)];
        let checked = [&versions[0], &versions[1]].map(checked);
        let here = checked[0].model.clone();
        let draft = "/no/such/draft.gguf";
        let entry = Entry {
            key: "m".to_owned(),
            runner: Runner::LlamaCpp {
                file: here.files[0].path.clone(),
            },
            alias: "m".to_owned(),
            context: 65_536,
            extra_flags: vec!["-md".to_owned(), draft.to_owned()],
            description: String::new(),
            notes: String::new(),
        };
        let list = StartList {
            entries: vec![Configured::new(entry, None)],
            imported: None,
        };
        let overview = Overview {
            scan: Scan {
                models: vec![here],
                ..Scan::default()
            },
            limit: Ok(limit().unwrap()),
            free_bytes: Ok(0),
        };

        let pairs = || versions.iter().zip(checked.iter().map(Some));
        let models = &overview.scan.models;
        let offers = Offers::new(&repo(), pairs(), models, &list, limit());
        let [small, large] = &offers.all[..] else {
            panic!("{offers:?}");
        };
        let shown = rows(&overview, &list, &Default::default(), Sort::Name);
        assert_eq!(large.judgement.as_ref(), Some(&shown.ready[0].judgement));
        let missing = WhyUnknown::MissingFiles(vec![draft.into()]);
        let judgement = large.judgement.as_ref().unwrap();
        assert_eq!(judgement.why_unknown.as_ref(), Some(&missing));
        assert_eq!(large.installed, Some(Installed::Same(&models[0])));
        assert_eq!(large.flags_of, Some("m"));
        assert_eq!((small.installed, small.flags_of), (None, None));
        // Without its flags, it would be the larger one.
        assert_eq!(offers.advice, Some(Advice::Take(0)));

        // Without a check, it is known too.
        let unchecked = versions.iter().map(|version| (version, None));
        let offers = Offers::new(&repo(), unchecked, models, &list, limit());
        assert_eq!(offers.all[1].judgement.as_ref(), Some(judgement));

        // The Models screen says nothing about a damaged model, so this one is judged by itself.
        let mut damaged = models.clone();
        damaged[0].status = Status::Downloading;
        let offers = Offers::new(&repo(), pairs(), &damaged, &list, limit());
        assert_eq!(offers.all[1].judgement, Some(checked[0].judge(limit())));
        assert!(offers.all[1].installed.is_some());
    }
}
