//! Says before a download whether a model fits into the memory of this Mac.
//!
//! There is no second calculation: this module builds the same [`Model`] that the scanner makes
//! of the files after the download, and [`crate::memory`] judges it like any other.
//!
//! A GGUF header has 11 to 16 MB, nearly all of it the tokenizer, and what is needed is on both
//! sides of it. So for all versions of a repository only one header is read. They have the same
//! layers and differ in the size of the files.
//!
//! What can be different is the size of a lookup table that stays on the SSD. If it is in a later
//! part, that part has a small header, which is read too. Else the table counts as large as in the
//! version that was read. That is the smallest one, so the real table is hardly ever smaller, and the
//! number shown is rather too high than too low.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};

use reqwest::{Response, Url};

use super::files::{RemoteFile, Version};
use super::{Connection, Hit, HuggingFace, HuggingFaceError, RepoId, file_url, unexpected};
use crate::gguf::{self, GgufError, GgufInfo, Source};
use crate::memory::{Judgement, MemoryLimit, Setup, Verdict, default_context};
use crate::mlx::MlxConfig;
use crate::model::{Format, Model, Status};
use crate::scan::{self, Found, GgufGroup, Headers};

/// Whose description the estimate is based on
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    Own,
    /// Another version of the same repository
    OtherVersion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// As the scanner will list it after the download. The paths start at the model folder of
    /// LM Studio.
    pub model: Model,
    pub basis: Basis,
}

impl Checked {
    /// With the context that every model gets at first, usually 64K
    pub fn judge(&self, limit: Option<MemoryLimit>) -> Judgement {
        Setup::default().judge(&self.model, default_context(&self.model), limit)
    }
}

/// How much of the limit a recommended version may need. The largest model that was measured needs
/// 93 %, and then only 5 % of the memory of this Mac were free.
const RECOMMENDED_PERCENT: u64 = 95;

/// The largest version that fits and leaves some room, because it is the one with the best quality.
/// "Tight" is enough: the estimates are 6 to 10 % too high.
///
/// Takes the size of each version, and the judgement that the user sees. `None` if it was not checked.
pub fn recommended<'a>(
    versions: impl IntoIterator<Item = (u64, Option<&'a Judgement>)>,
) -> Option<usize> {
    let leaves_room = |judgement: &Judgement| {
        let fits = matches!(judgement.verdict, Verdict::Fits | Verdict::Tight);
        let limit = judgement.limit.map(|limit| limit.bytes);
        let room = limit.map(|bytes| bytes / 100 * RECOMMENDED_PERCENT);
        let need = judgement.need.high();
        fits && need.zip(room).is_some_and(|(need, room)| need <= room)
    };
    let versions = versions.into_iter().enumerate();
    versions
        .filter(|(_, (_, judgement))| judgement.is_some_and(leaves_room))
        .max_by_key(|(_, (size_bytes, _))| *size_bytes)
        .map(|(index, _)| index)
}

/// A model on this Mac with the same file names from the same repository
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed<'a> {
    /// The sizes are the same too. The contents are not compared.
    Same(&'a Model),
    /// Loaded before somebody has changed the repository, which happens often. The new files cannot
    /// be in the same folder.
    OtherState(&'a Model),
}

pub fn installed<'a>(
    repo: &RepoId,
    version: &Version,
    models: &'a [Model],
) -> Option<Installed<'a>> {
    let folder = format!("lmstudio:{repo}");
    let is_from_repo = |model: &Model| {
        let (start, rest) = model.id.split_at_checked(folder.len()).unwrap_or_default();
        start.eq_ignore_ascii_case(&folder) && (rest.is_empty() || rest.starts_with('/'))
    };
    // LM Studio leaves out files such as README.md.
    let weights = || version.files.iter().filter(|file| file.is_weights());
    let size_of = |file: &RemoteFile, model: &Model| {
        let mut files = model.files.iter();
        let found = files.find(|found| found.path.ends_with(file.name()))?;
        Some(found.size_bytes)
    };
    let model = models.iter().find(|model| {
        is_from_repo(model) && weights().all(|file| size_of(file, model).is_some())
    })?;
    if weights().all(|file| size_of(file, model) == Some(file.size_bytes)) {
        Some(Installed::Same(model))
    } else {
        Some(Installed::OtherState(model))
    }
}

impl HuggingFace {
    /// What `versions` need, in the same order. Loads one header, or config.json for MLX.
    ///
    /// `None` for a version that has another name than most: it can be another model. Ask for it
    /// with [`Self::check_version`].
    pub fn check(
        &self,
        hit: &Hit,
        versions: &[Version],
    ) -> Result<Vec<Option<Checked>>, HuggingFaceError> {
        let Some(sample) = sample(versions) else {
            return Ok(Vec::new());
        };
        let connection = Connection::open(self)?;
        let mut tables = Tables::new();
        let own = connection.check(hit, &versions[sample], &mut tables)?;
        let Some(info) = own.model.gguf.clone() else {
            return Ok(vec![Some(own)]);
        };

        let check = |(index, version): (usize, &Version)| {
            if index == sample {
                return Ok(Some(own.clone()));
            }
            if family(version) != family(&versions[sample]) {
                return Ok(None);
            }
            let mut headers = Headers::default();
            headers.add(GgufInfo {
                quantization: None,
                split: None,
                per_layer_token_embd_bytes: match info.per_layer_token_embd_bytes {
                    Some(own) => connection.table(hit, version, &mut tables)?.or(Some(own)),
                    None => None,
                },
                ..info.clone()
            });
            let model = gguf_model(&hit.repo, version, headers)?;
            let basis = Basis::OtherVersion;
            Ok(Some(Checked { model, basis }))
        };
        versions.iter().enumerate().map(check).collect()
    }

    /// Reads the headers of exactly this version.
    pub fn check_version(&self, hit: &Hit, version: &Version) -> Result<Checked, HuggingFaceError> {
        Connection::open(self)?.check(hit, version, &mut Tables::new())
    }
}

/// Versions with the same family only differ in the quantization.
fn family(version: &Version) -> String {
    gguf::without_quantization(&version.name)
}

/// The smallest version of the largest family. If there are several, the one with the most bytes
/// counts: a repository can contain a small adapter next to a single model.
fn sample(versions: &[Version]) -> Option<usize> {
    let mut families: HashMap<String, (usize, u64)> = HashMap::new();
    for version in versions {
        let (count, bytes) = families.entry(family(version)).or_default();
        *count += 1;
        *bytes += version.size_bytes();
    }
    (0..versions.len()).max_by_key(|&index| {
        let version = &versions[index];
        (families[&family(version)], Reverse(version.size_bytes()))
    })
}

/// Sizes of lookup tables by the size of the part they are in. Many versions use the same table, and
/// two different parts of one family never have the same number of bytes.
type Tables = HashMap<u64, u64>;

impl Connection {
    fn check(
        &self,
        hit: &Hit,
        version: &Version,
        tables: &mut Tables,
    ) -> Result<Checked, HuggingFaceError> {
        let model = match hit.format {
            Format::Gguf => {
                let mut headers = Headers::default();
                for file in &version.files {
                    let info = self.header(hit, file)?;
                    if let Some(table) = info.per_layer_token_embd_bytes {
                        tables.insert(file.size_bytes, table);
                    }
                    headers.add(info);
                }
                gguf_model(&hit.repo, version, headers)?
            }
            Format::Mlx => {
                let url = self.file_url(hit, "config.json")?;
                let (_, config) = self.read(url)?;
                mlx_model(&hit.repo, version, &config)?
            }
        };
        Ok(Checked {
            model,
            basis: Basis::Own,
        })
    }

    fn file_url(&self, hit: &Hit, path: &str) -> Result<Url, HuggingFaceError> {
        file_url(&self.address, &hit.repo, &hit.sha, path)
    }

    /// Ends the connection as soon as the header is complete.
    fn header(&self, hit: &Hit, file: &RemoteFile) -> Result<GgufInfo, HuggingFaceError> {
        let response = self.get(self.file_url(hit, &file.path)?, self.timing.header)?;
        if response.content_length() != Some(file.size_bytes) {
            return Err(unexpected("a file has another size than in the list"));
        }
        let body = Body {
            connection: self,
            response,
            piece: Cursor::default(),
        };
        GgufInfo::read_from(body, file.size_bytes, Path::new(file.name())).map_err(header_error)
    }

    /// Size of the lookup table, if it is in one of the later parts
    fn table(
        &self,
        hit: &Hit,
        version: &Version,
        tables: &mut Tables,
    ) -> Result<Option<u64>, HuggingFaceError> {
        let mut parts: Vec<&RemoteFile> = version.files.iter().skip(1).collect();
        let known = parts.iter().find_map(|part| tables.get(&part.size_bytes));
        if known.is_some() {
            return Ok(known.copied());
        }
        // The table is usually larger than the other parts.
        parts.sort_by_key(|part| Reverse(part.size_bytes));
        for part in parts {
            let table = self.header(hit, part)?.per_layer_token_embd_bytes;
            if let Some(table) = table {
                tables.insert(part.size_bytes, table);
                return Ok(Some(table));
            }
        }
        Ok(None)
    }
}

/// Takes the error of the network out again that [`Body`] had to put into another one.
fn header_error(error: GgufError) -> HuggingFaceError {
    let error = match error {
        GgufError::Io(error) => match error.downcast() {
            Ok(network) => return network,
            Err(error) => GgufError::Io(error),
        },
        error => error,
    };
    HuggingFaceError::Unreadable(error.to_string())
}

/// A file while it is loaded
struct Body<'a> {
    connection: &'a Connection,
    response: Response,
    piece: Cursor<Vec<u8>>,
}

impl Read for Body<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let read = self.piece.read(buffer)?;
            if read > 0 || buffer.is_empty() {
                return Ok(read);
            }
            match self.connection.next(&mut self.response) {
                Ok(Some(piece)) => self.piece = Cursor::new(piece),
                Ok(None) => return Ok(0),
                Err(error) => return Err(io::Error::other(error)),
            }
        }
    }
}

impl Source for Body<'_> {}

fn folder(repo: &RepoId) -> PathBuf {
    Path::new(repo.owner()).join(repo.name())
}

/// GGUF files go directly into the folder of the repository, also if they are in a folder there:
/// LM Studio would take its name for the name of the model.
fn gguf_model(
    repo: &RepoId,
    version: &Version,
    headers: Headers,
) -> Result<Model, HuggingFaceError> {
    let folder = folder(repo);
    let files = version.files.iter();
    let files = files.map(|file| Found::new(folder.join(file.name()), file.size_bytes));
    let group = GgufGroup::collect(files.collect()).pop();
    match group {
        Some(group) if group.helper_kind(&headers).is_none() => {
            usable(group.into_entry(Path::new(""), &folder, headers))
        }
        _ => Err(HuggingFaceError::Unreadable("it is not a model".to_owned())),
    }
}

fn mlx_model(repo: &RepoId, version: &Version, config: &[u8]) -> Result<Model, HuggingFaceError> {
    let folder = folder(repo);
    let files = version.files.iter();
    let files = files.map(|file| Found::new(folder.join(&file.path), file.size_bytes));
    let read_config = |_: &Path| MlxConfig::parse(config);
    usable(scan::mlx_entry(
        Path::new(""),
        &folder,
        folder.clone(),
        files.collect(),
        read_config,
    ))
}

fn usable(entry: scan::Entry) -> Result<Model, HuggingFaceError> {
    let mut model = entry.model;
    match model.status {
        Status::Ready => {
            model.size_bytes = model.owned_files().map(|file| file.size_bytes).sum();
            Ok(model)
        }
        Status::Unreadable { error, .. } => Err(HuggingFaceError::Unreadable(error)),
        Status::Downloading | Status::Incomplete { .. } => {
            Err(HuggingFaceError::Unreadable("files are missing".to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};

    use super::super::files::tests::{QWEN3_VL, QWEN4, QWEN36};
    use super::super::tests::{assert_says_nothing, client, hit};
    use super::*;
    use crate::control::Cancel;
    use crate::fake_hugging_face::{FakeHuggingFace, Reply};
    use crate::gguf::testing::{GgufBuilder, text};
    use crate::memory::{Estimate, EstimateKind, WhyUnknown};
    use crate::paths::Paths;
    use crate::scan::scan;

    const TABLE: &str = "per_layer_token_embd.weight";
    const VL_CONFIG: &str = include_str!("../../tests/fixtures/hugging_face/qwen3-vl-config.json");

    /// The limit of the Mac that the numbers are known from
    fn limit() -> Option<MemoryLimit> {
        Some(MemoryLimit::new(20_480, 24 << 30))
    }

    fn best_for(checked: &[Option<Checked>], limit: Option<MemoryLimit>) -> Option<usize> {
        let judge = |checked: &Option<Checked>| {
            let checked = checked.as_ref()?;
            Some((checked.model.size_bytes, checked.judge(limit)))
        };
        let judged: Vec<_> = checked.iter().map(judge).collect();
        recommended(judged.iter().map(|judged| match judged {
            Some((size_bytes, judgement)) => (*size_bytes, Some(judgement)),
            None => (0, None),
        }))
    }

    /// Answers the list of files, and each file with the start that `content` gives. After that
    /// nothing more comes: whoever wants to read more than that waits in vain.
    fn repository(
        list: &str,
        content: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    ) -> FakeHuggingFace {
        let list = list.to_owned();
        let files: Vec<Value> = serde_json::from_str(&list).unwrap();
        FakeHuggingFace::start(move |path| {
            if path.contains("/tree/") {
                return Reply::ok(list.as_str());
            }
            if let Some((_, file)) = path.split_once("/resolve/") {
                let (_, file) = file.split_once('/').unwrap();
                return Reply::redirect(format!("/cdn/{file}"));
            }
            let path = path.strip_prefix("/cdn/").unwrap();
            let Some(file) = files.iter().find(|file| file["path"] == path) else {
                return Reply::status(404);
            };
            Reply {
                length: file["size"].as_u64(),
                hangs: true,
                ..Reply::ok(content(path))
            }
        })
    }

    /// The files that were asked for, without the redirections
    fn loaded(server: &FakeHuggingFace) -> Vec<String> {
        let paths = server.paths().into_iter();
        paths
            .filter_map(|path| Some(path.strip_prefix("/cdn/")?.to_owned()))
            .collect()
    }

    /// What the headers of Qwen3.6 and Qwen4 have in common, with a small tokenizer
    fn qwen(architecture: &str, blocks: u32) -> GgufBuilder {
        const STRING: u32 = 8;
        let tokens: Vec<u8> = (0..5000).flat_map(|n| text(&format!("t{n}"))).collect();
        let key = |name: &str| format!("{architecture}.{name}");
        let header = GgufBuilder::new()
            .string("general.architecture", architecture)
            .string("general.type", "model")
            .number(&key("block_count"), blocks)
            .number(&key("context_length"), 262_144)
            .number(&key("embedding_length"), 2048)
            .array("tokenizer.ggml.tokens", STRING, 5000, &tokens)
            .number(&key("attention.head_count"), 16)
            .number(&key("attention.head_count_kv"), 2)
            .number(&key("attention.key_length"), 256)
            .number(&key("attention.value_length"), 256)
            .number(&key("full_attention_interval"), 4);
        (0..blocks).fold(header, |header, n| {
            header.tensor(&format!("blk.{n}.weight"), 8)
        })
    }

    fn part(header: GgufBuilder, index: u32) -> GgufBuilder {
        header
            .number("split.no", index)
            .number("split.count", 2)
            .number("split.tensors.count", 912)
    }

    fn table(bytes: u64) -> GgufBuilder {
        GgufBuilder::new().raw_tensor(TABLE, &[bytes / 4], 0, 0)
    }

    fn qwen36() -> (FakeHuggingFace, Hit) {
        let server = repository(QWEN36, |_| qwen("qwen35moe", 40).header());
        (server, hit("unsloth/Qwen3.6-35B-A3B-GGUF", Format::Gguf))
    }

    /// The last part is the table and a header of 192 bytes. This is exact for the UD-IQ3_XXS on this
    /// Mac, and assumed for the others.
    fn qwen4() -> (FakeHuggingFace, Hit) {
        let files: Vec<Value> = serde_json::from_str(QWEN4).unwrap();
        let server = repository(QWEN4, move |path| {
            let is_last = path.ends_with("-00002-of-00002.gguf") || path.contains("-00003-of-");
            if is_last {
                let file = files.iter().find(|file| file["path"] == path).unwrap();
                part(table(file["size"].as_u64().unwrap() - 192), 1).header()
            } else {
                part(qwen("qwen4exp", 41), 0).header()
            }
        });
        (server, hit("unsloth/Qwen4-35B-A3B-GGUF", Format::Gguf))
    }

    fn find(versions: &[Version], quantization: &str) -> usize {
        let is_it = |version: &Version| version.quantization.as_deref() == Some(quantization);
        versions.iter().position(is_it).unwrap()
    }

    #[test]
    fn qwen_3_6_with_one_header() {
        let (server, hit) = qwen36();
        let versions = client(&server).versions(&hit).unwrap();
        let checked = client(&server).check(&hit, &versions).unwrap();
        assert_eq!(loaded(&server), ["Qwen3.6-35B-A3B-UD-IQ1_M.gguf"]);

        let checked: Vec<Checked> = checked.into_iter().map(Option::unwrap).collect();
        assert_eq!(checked.len(), 24);
        for (version, checked) in versions.iter().zip(&checked) {
            assert_eq!(checked.model.size_bytes, version.size_bytes());
            assert_eq!(checked.model.quantization, version.quantization);
            let is_own = version.quantization.as_deref() == Some("UD-IQ1_M");
            assert_eq!(checked.basis == Basis::Own, is_own);
        }
        let judged = |name| checked[find(&versions, name)].judge(limit());
        let known = judged("UD-IQ4_XS");
        // Weights, 10 of 40 layers with a cache for 64K, and 5 % of the weights
        let need = 17_730_509_792 + 1_342_177_280 + 17_730_509_792 / 20;
        assert_eq!(known.need, Estimate::about(need));
        assert_eq!(known.verdict, Verdict::Tight);
        assert_eq!(judged("UD-Q3_K_S").verdict, Verdict::Tight);
        assert_eq!(judged("UD-IQ3_S").verdict, Verdict::Fits);
        assert_eq!(judged("UD-Q4_K_S").verdict, Verdict::TooBig);
        assert_eq!(judged("BF16").verdict, Verdict::TooBig);

        let checked: Vec<Option<Checked>> = checked.into_iter().map(Some).collect();
        let best = best_for(&checked, limit()).unwrap();
        assert_eq!(best, find(&versions, "UD-IQ4_NL"));
    }

    #[test]
    fn qwen_4_with_one_table_for_each_size() {
        let (server, hit) = qwen4();
        let versions = client(&server).versions(&hit).unwrap();
        let checked = client(&server).check(&hit, &versions).unwrap();
        let expected = [
            "UD-IQ1_S/Qwen4-35B-A3B-UD-IQ1_S-00001-of-00002.gguf",
            "UD-IQ1_S/Qwen4-35B-A3B-UD-IQ1_S-00002-of-00002.gguf",
            "BF16/Qwen4-35B-A3B-BF16-00003-of-00003.gguf",
            "UD-Q8_K_XL/Qwen4-35B-A3B-UD-Q8_K_XL-00002-of-00002.gguf",
            "UD-Q5_K_XL/Qwen4-35B-A3B-UD-Q5_K_XL-00002-of-00002.gguf",
        ];
        assert_eq!(loaded(&server), expected);

        let judged = |name| {
            let checked = checked[find(&versions, name)].as_ref();
            checked.unwrap().judge(limit())
        };
        // The numbers of the model that is installed on this Mac
        let known = judged("UD-IQ3_XXS");
        assert_eq!(known.need, Estimate::about(19_417_889_480));
        assert_eq!(known.on_ssd_bytes, 11_520_258_048);
        assert_eq!(known.verdict, Verdict::Tight);
        assert_eq!(judged("UD-Q5_K_M").on_ssd_bytes, 15_360_344_064);
        assert_eq!(judged("Q8_0").on_ssd_bytes, 21_760_487_424);
        assert_eq!(judged("BF16").on_ssd_bytes, 40_960_917_504);
        let best = best_for(&checked, limit()).unwrap();
        // UD-IQ3_S fits too, but needs 96 % of the limit.
        assert_eq!(judged("UD-IQ3_S").verdict, Verdict::Tight);
        assert_eq!(best, find(&versions, "UD-IQ3_XXS"));

        // The same with its own headers
        let index = find(&versions, "UD-IQ3_XXS");
        let own = client(&server).check_version(&hit, &versions[index]);
        let own = own.unwrap();
        assert_eq!(own.basis, Basis::Own);
        assert_eq!(own.judge(limit()), known);
        let parts: Vec<&str> = versions[index]
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(loaded(&server)[5..], parts);
        // Lists, redirections and files
        assert_eq!(server.requests().len(), 1 + 2 * 7);
        assert_says_nothing(&server);
    }

    #[test]
    fn a_check_ends_when_nobody_waits_for_it_any_more() {
        let cancel = Cancel::default();
        let cancels = cancel.clone();
        // Somebody clicks on another model while the first of 1 GB arrive.
        let list = json!([file("M-Q8_0.gguf", 2 << 30), file("M-Q4_0.gguf", 1 << 30)]);
        let server = repository(&list.to_string(), move |_| {
            cancels.cancel();
            vec![b'G'; 1 << 20]
        });
        let hit = hit("a/b", Format::Gguf);
        let versions = client(&server).versions(&hit).unwrap();
        let client = client(&server).until(&cancel);
        let start = Instant::now();
        let cancelled = Err(HuggingFaceError::Cancelled);
        assert_eq!(client.check(&hit, &versions), cancelled);
        assert!(start.elapsed() < Duration::from_secs(5));
        let before = server.requests().len();
        // Nothing is asked for in its name after that.
        assert_eq!(client.check(&hit, &versions), cancelled);
        assert_eq!(server.requests().len(), before);
    }

    /// Without a network, there is not even the next piece of an answer.
    #[test]
    fn a_check_without_any_answer_ends_too() {
        let server = FakeHuggingFace::start(|_| Reply {
            length: Some(100),
            hangs: true,
            ..Reply::ok("")
        });
        let cancel = Cancel::default();
        let client = client(&server).until(&cancel);
        let start = Instant::now();
        let question = thread::spawn(move || client.versions(&hit("a/b", Format::Gguf)));
        while server.requests().is_empty() {
            thread::sleep(Duration::from_millis(1));
        }
        cancel.cancel();
        let answer = question.join().unwrap();
        assert_eq!(answer.err(), Some(HuggingFaceError::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn mlx_with_nothing_but_the_configuration() {
        let config = VL_CONFIG.trim_end();
        let list = QWEN3_VL.replace("7140", &config.len().to_string());
        let server = repository(&list, move |_| config.into());
        let hit = hit(
            "lmstudio-community/Qwen3-VL-8B-Instruct-MLX-4bit",
            Format::Mlx,
        );
        let versions = client(&server).versions(&hit).unwrap();
        let checked = client(&server).check(&hit, &versions).unwrap();
        assert_eq!(loaded(&server), ["config.json"]);
        let [Some(checked)] = &checked[..] else {
            panic!("{checked:?}");
        };
        assert_eq!(checked.basis, Basis::Own);
        let judged = checked.judge(limit());
        // At most 15.9 GB, as for the installed model: files, a cache for 36 layers, working space
        let need = versions[0].size_bytes() + 36 * 8 * 128 * 2 * 2 * 65_536 + 500_000_000;
        assert_eq!(judged.need.kind(), EstimateKind::AtMost(need));
        assert_eq!(judged.verdict, Verdict::Fits);
        assert_eq!(best_for(&[Some(checked.clone())], limit()), Some(0));
    }

    /// The promise of this module: the same models as the scanner finds in the loaded files.
    #[test]
    fn the_scanner_finds_the_same_model_after_the_download() {
        let small_table = GgufBuilder::new().tensor(TABLE, 64);
        let whole = GgufBuilder::model("test").tensor(TABLE, 16).build();
        let files = Arc::new([
            ("single/M-Q8_0.gguf", whole),
            (
                "split/M-Q4_0-00001-of-00002.gguf",
                part(qwen("test", 3), 0).build(),
            ),
            (
                "split/M-Q4_0-00002-of-00002.gguf",
                part(small_table, 1).build(),
            ),
            ("config.json", VL_CONFIG.into()),
            ("model.safetensors", crate::mlx::tests::weights(10)),
            ("tokenizer.json", b"{}".to_vec()),
        ]);
        let list = files
            .iter()
            .map(|(path, content)| json!({"type": "file", "path": path, "size": content.len()}));
        let list = Value::from_iter(list).to_string();
        let content = Arc::clone(&files);
        let server = repository(&list, move |path| {
            let file = content.iter().find(|(name, _)| *name == path);
            file.unwrap().1.clone()
        });

        for (format, repo) in [(Format::Gguf, "a/M-GGUF"), (Format::Mlx, "a/M-4bit")] {
            let hit = hit(repo, format);
            let root = tempfile::tempdir().unwrap();
            let paths = Paths::under(root.path());
            let folder = paths.lmstudio_models.join(repo);
            fs::create_dir_all(&folder).unwrap();

            let versions = client(&server).versions(&hit).unwrap();
            let mut before = Vec::new();
            for version in &versions {
                let checked = client(&server).check_version(&hit, version).unwrap();
                assert_eq!(checked.model.size_bytes, version.size_bytes());
                before.push(checked.model);
                for file in &version.files {
                    let (_, content) = files.iter().find(|(path, _)| *path == file.path).unwrap();
                    fs::write(folder.join(file.name()), content).unwrap();
                }
            }
            let mut after = scan(&paths).models;
            for model in &mut after {
                for file in &mut model.files {
                    let path = file.path.strip_prefix(&paths.lmstudio_models);
                    file.path = path.unwrap().to_owned();
                }
            }
            before.sort_by(|a, b| a.id.cmp(&b.id));
            after.sort_by(|a, b| a.id.cmp(&b.id));
            assert_eq!(before.len(), if format == Format::Gguf { 2 } else { 1 });
            assert_eq!(before, after);
        }
    }

    fn file(path: &str, size: u64) -> Value {
        json!({"type": "file", "path": path, "size": size})
    }

    /// Only the header of one file is known, but the others are not another model.
    #[test]
    fn a_table_in_a_single_file_counts_for_all_versions() {
        let list = json!([file("M-Q8_0.gguf", 60 << 30), file("M-Q2_K.gguf", 20 << 30)]);
        let server = repository(&list.to_string(), |_| {
            let header = qwen("test", 3);
            header.raw_tensor(TABLE, &[10 << 28], 0, 96).header()
        });
        let hit = hit("a/b", Format::Gguf);
        let versions = client(&server).versions(&hit).unwrap();
        let checked = client(&server).check(&hit, &versions).unwrap();
        assert_eq!(loaded(&server), ["M-Q2_K.gguf"]);
        for checked in checked {
            let judged = checked.unwrap().judge(limit());
            // Without the table's own size, the space to the end of the file counts.
            assert!(judged.on_ssd_bytes >= 10 << 30, "{judged:?}");
        }
    }

    #[test]
    fn other_models_in_the_same_repository_are_not_guessed() {
        let list = json!([
            file("M-Q8_0.gguf", 5 << 30),
            file("M-Q4_0.gguf", 3 << 30),
            file("M-LoRA.gguf", 1 << 20),
            file("Other-Q2_K.gguf", 2 << 30),
        ]);
        let server = repository(&list.to_string(), |path| match path {
            "M-LoRA.gguf" => GgufBuilder::model("test")
                .string("general.type", "adapter")
                .header(),
            "Other-Q2_K.gguf" => qwen("other", 5).header(),
            _ => qwen("test", 3).header(),
        });
        let hit = hit("a/b", Format::Gguf);
        let versions = client(&server).versions(&hit).unwrap();
        let checked = client(&server).check(&hit, &versions).unwrap();
        let known: Vec<bool> = checked.iter().map(Option::is_some).collect();
        assert_eq!(known, [true, true, false, false]);
        assert_eq!(loaded(&server), ["M-Q4_0.gguf"]);

        let other = client(&server).check_version(&hit, &versions[2]).unwrap();
        assert_eq!(other.model.architecture.as_deref(), Some("other"));
        assert_eq!(client(&server).check(&hit, &[]), Ok(Vec::new()));
    }

    /// The error for a repository with this one file of 1000 bytes
    fn error(name: &str, format: Format, reply: Reply) -> HuggingFaceError {
        let server = FakeHuggingFace::start(move |_| reply.clone());
        let files = [name, "model.safetensors", "tokenizer.json"].map(|path| RemoteFile {
            path: path.to_owned(),
            size_bytes: 1000,
            checksum: None,
        });
        let count = if format == Format::Mlx { 3 } else { 1 };
        let version = Version {
            name: "M".to_owned(),
            quantization: None,
            files: files[..count].to_vec(),
        };
        let hit = hit("a/b", format);
        let checked = client(&server).check(&hit, std::slice::from_ref(&version));
        let own = client(&server).check_version(&hit, &version);
        assert_eq!(checked.unwrap_err(), own.clone().unwrap_err());
        own.unwrap_err()
    }

    #[test]
    fn unusable_headers() {
        use HuggingFaceError::{Gated, NotFound, Offline, TooManyRequests, Unexpected, Unreadable};

        let gguf = |reply| error("M.gguf", Format::Gguf, reply);
        let promised = |body: Vec<u8>, hangs| Reply {
            length: Some(1000),
            hangs,
            ..Reply::ok(body)
        };
        let header = GgufBuilder::model("test").header();
        for length in [0, 3, 30, header.len() - 1] {
            // The connection breaks off, or nothing more comes.
            for hangs in [false, true] {
                let reply = promised(header[..length].to_vec(), hangs);
                assert_eq!(gguf(reply), Offline, "{length} bytes, {hangs}");
            }
        }

        let lies = |key: &str| {
            const STRING: u32 = 8;
            let endless = (u64::MAX - 8).to_le_bytes();
            GgufBuilder::new().raw(key, STRING, &endless).header()
        };
        let many = GgufBuilder::model("test").header_with(1, u64::MAX);
        let adapter = GgufBuilder::new()
            .string("general.architecture", "test")
            .string("general.type", "adapter")
            .header();
        let nameless = GgufBuilder::new().number("x", 1).tensor("a", 8).header();
        for body in [
            lies("general.name"),
            lies("other"),
            many,
            adapter,
            nameless,
            b"<html>sign in</html>".to_vec(),
        ] {
            let error = gguf(promised(body, true));
            assert!(matches!(error, Unreadable(_)), "{error:?}");
        }
        // Tensors that end behind the end of the file
        let large = GgufBuilder::new()
            .string("general.architecture", "test")
            .tensor("a", 1 << 20)
            .header();
        assert!(matches!(gguf(promised(large, true)), Unreadable(_)));

        // Another file than the one in the list
        assert!(matches!(gguf(Reply::ok(header)), Unexpected(_)));
        assert_eq!(gguf(Reply::status(404)), NotFound);
        let gated = Reply::status(403).with("X-Error-Code", "GatedRepo");
        assert_eq!(gguf(gated), Gated);
        let busy = Reply::status(429).with("RateLimit", "\"resolvers\";r=0;t=10");
        let wait = Some(Duration::from_secs(10));
        assert_eq!(gguf(busy), TooManyRequests { wait });

        for config in ["", "{", "[]", "7"] {
            let error = error("config.json", Format::Mlx, Reply::ok(config));
            assert!(matches!(error, Unreadable(_)), "{config}: {error:?}");
        }
    }

    #[test]
    fn a_model_that_says_little_has_no_verdict() {
        let list = json!([file("M.gguf", 3 << 30)]).to_string();
        let server = repository(&list, |_| GgufBuilder::model("new").header());
        let hit = hit("a/b", Format::Gguf);
        let versions = client(&server).versions(&hit).unwrap();
        let checked = client(&server).check(&hit, &versions).unwrap();
        let judged = checked[0].as_ref().unwrap().judge(limit());
        assert_eq!(judged.verdict, Verdict::Unknown);
        assert_eq!(judged.why_unknown, Some(WhyUnknown::MissingValues));
        assert_eq!(best_for(&checked, limit()), None);
    }

    #[test]
    fn the_recommendation_at_the_borders() {
        let (server, hit) = qwen36();
        let versions = client(&server).versions(&hit).unwrap();
        let mut checked = client(&server).check(&hit, &versions).unwrap();
        let limit_for = |index: usize| {
            let checked: &Option<Checked> = &checked[index];
            let need = checked.as_ref().unwrap().judge(None).need.high();
            // The lowest limit with enough room for it
            need.unwrap().div_ceil(RECOMMENDED_PERCENT) * 100
        };
        let best = |checked: &[Option<Checked>], bytes| {
            let macos_default = false;
            best_for(
                checked,
                Some(MemoryLimit {
                    bytes,
                    macos_default,
                }),
            )
        };
        let last = versions.len() - 1;
        for index in 0..last {
            assert_eq!(best(&checked, limit_for(index)), Some(index));
            assert_eq!(best(&checked, limit_for(index) - 1), Some(index + 1));
        }
        assert_eq!(best(&checked, u64::MAX), Some(0));
        assert_eq!(best(&checked, limit_for(last)), Some(last));
        assert_eq!(best(&checked, limit_for(last) - 1), None);
        assert_eq!(best(&checked, 0), None);
        assert_eq!(best_for(&checked, None), None);

        // Never one that was not checked
        let enough = limit_for(5);
        checked[5] = None;
        assert_eq!(best(&checked, enough), Some(6));
        assert_eq!(best(&[], u64::MAX), None);
    }

    #[test]
    fn models_that_are_on_this_mac() {
        let (server, hit) = qwen4();
        let versions = client(&server).versions(&hit).unwrap();
        let checked = client(&server).check(&hit, &versions).unwrap();
        let index = find(&versions, "UD-IQ3_XXS");
        let version = &versions[index];
        let mut models = vec![checked[index].clone().unwrap().model];
        for file in &mut models[0].files {
            file.path = Path::new("/models").join(&file.path);
        }

        let same = Some(Installed::Same(&models[0]));
        assert_eq!(installed(&hit.repo, version, &models), same);
        let other_case = RepoId::parse("Unsloth/qwen4-35b-a3b-gguf").unwrap();
        assert_eq!(installed(&other_case, version, &models), same);

        for name in [
            "unsloth/Qwen4-35B-A3B",
            "unsloth/Qwen4-35B-A3B-GGUF-2",
            "a/b",
        ] {
            let repo = RepoId::parse(name).unwrap();
            assert_eq!(installed(&repo, version, &models), None, "{name}");
        }
        let other = &versions[find(&versions, "UD-IQ3_S")];
        assert_eq!(installed(&hit.repo, other, &models), None);
        assert_eq!(installed(&hit.repo, version, &[]), None);

        let mut changed = models.clone();
        changed[0].files[0].size_bytes += 1;
        let expected = Some(Installed::OtherState(&changed[0]));
        assert_eq!(installed(&hit.repo, version, &changed), expected);
        changed[0].files.pop();
        assert_eq!(installed(&hit.repo, version, &changed), None);
    }
}
