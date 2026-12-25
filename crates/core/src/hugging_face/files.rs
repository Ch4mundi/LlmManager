//! Which versions of a model a repository offers, from its list of files.
//!
//! The names of the files decide, with the same rules as in [`crate::scan`]: parts together are one
//! version, and files for images, drafts and importance matrices are none. Only complete versions
//! are offered.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::{
    Connection, Hit, HuggingFace, HuggingFaceError, RepoId, go_to, is_printable, unexpected,
};
use crate::gguf;
use crate::mlx;
use crate::model::Format;
use crate::scan::{self, Found, GgufGroup, Headers};

/// Real repositories fit on one page: the largest of 75 popular ones has 851 files and folders.
const MAX_PAGES: usize = 10;
const FILES_PER_PAGE: &str = "1000";
/// More than Hugging Face allows. So the sum of all files is never too large for a `u64`.
pub(crate) const MAX_FILE_BYTES: u64 = 1 << 40;

/// How the content of a file can be checked after a download
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checksum {
    /// Of large files
    Sha256([u8; 32]),
    /// Of small files, which Hugging Face keeps in git: `blob <size>`, a zero byte and the content
    GitSha1([u8; 20]),
}

impl Checksum {
    fn new(entry: &Value) -> Option<Self> {
        // A large file also has an `oid`, but that is the one of a small file that points to it.
        match entry.get("lfs") {
            Some(large) => parse_hex(large["oid"].as_str()?).map(Self::Sha256),
            None => parse_hex(entry["oid"].as_str()?).map(Self::GitSha1),
        }
    }
}

/// Only exactly `N` bytes
pub(crate) fn parse_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    if text.len() != 2 * N || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    for (byte, digits) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(str::from_utf8(digits).ok()?, 16).ok()?;
    }
    Some(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    /// Path in the repository. Never leads out of a folder and has no hidden parts.
    pub path: String,
    pub size_bytes: u64,
    /// Without one, the file is shown but never downloaded.
    pub checksum: Option<Checksum>,
}

impl RemoteFile {
    /// `None` for folders, and for files with a path that this app does not touch.
    fn new(entry: &Value) -> Option<Self> {
        let path = entry["path"].as_str().filter(|path| is_safe(path))?;
        let size_bytes = entry["size"].as_u64()?;
        (entry["type"] == "file" && size_bytes <= MAX_FILE_BYTES).then(|| Self {
            path: path.to_owned(),
            size_bytes,
            checksum: Checksum::new(entry),
        })
    }

    /// Without the folder
    pub fn name(&self) -> &str {
        self.path
            .rsplit_once('/')
            .map_or(&self.path, |(_, name)| name)
    }

    pub(super) fn is_weights(&self) -> bool {
        ["gguf", "safetensors"]
            .iter()
            .any(|end| scan::stem(self.name(), end).is_some())
    }
}

/// An absolute path has an empty part too. No model needs a file whose name starts with a dot.
pub(crate) fn is_safe(path: &str) -> bool {
    let is_visible = |part: &str| !part.is_empty() && !part.starts_with('.');
    is_printable(path) && path.split('/').all(is_visible)
}

/// What can be downloaded as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// The name of the GGUF file without part number and ending, or of the MLX repository. Tells
    /// versions with the same quantization apart.
    pub name: String,
    /// As far as the name says it
    pub quantization: Option<String>,
    /// For GGUF in the order of the parts
    pub files: Vec<RemoteFile>,
}

impl Version {
    pub fn size_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size_bytes).sum()
    }
}

impl HuggingFace {
    /// All complete versions, the largest first. An MLX repository has at most one.
    pub fn versions(&self, hit: &Hit) -> Result<Vec<Version>, HuggingFaceError> {
        let files = Connection::open(self)?.files(hit)?;
        let mut versions = match hit.format {
            Format::Gguf => gguf_versions(files),
            Format::Mlx => mlx_version(&hit.repo, files).into_iter().collect(),
        };
        versions
            .sort_by_cached_key(|version| (Reverse(version.size_bytes()), version.name.clone()));
        Ok(versions)
    }
}

impl Connection {
    fn files(&self, hit: &Hit) -> Result<Vec<RemoteFile>, HuggingFaceError> {
        let mut files = Vec::new();
        let mut page = None;
        for _ in 0..MAX_PAGES {
            let (owner, name) = (hit.repo.owner(), hit.repo.name());
            let mut url = self.url(["api", "models", owner, name, "tree", &hit.sha])?;
            url.query_pairs_mut()
                .append_pair("recursive", "true")
                .append_pair("limit", FILES_PER_PAGE);
            go_to(&mut url, page.as_ref());
            let (entries, next) = self.list(url)?;
            files.extend(entries.iter().filter_map(RemoteFile::new));
            if next.is_none() {
                return Ok(files);
            }
            page = next;
        }
        Err(unexpected("the repository has too many files"))
    }
}

fn gguf_versions(files: Vec<RemoteFile>) -> Vec<Version> {
    let ggufs = files
        .into_iter()
        .filter(|file| scan::stem(file.name(), "gguf").is_some());
    let ggufs: Vec<RemoteFile> = ggufs.collect();
    // All of them would end up in the same folder, and the disk of a Mac ignores the case. If a name
    // appears again in a deeper folder, for example with experiments, the first one counts.
    let place = |file: &RemoteFile| {
        (
            file.name().to_ascii_lowercase(),
            file.path.split('/').count(),
        )
    };
    let mut uses: HashMap<String, Vec<usize>> = HashMap::new();
    for (name, depth) in ggufs.iter().map(place) {
        uses.entry(name).or_default().push(depth);
    }
    let is_first = |file: &RemoteFile| {
        let (name, depth) = place(file);
        uses[&name].iter().filter(|&&other| other <= depth).count() == 1
    };
    let checksums: HashMap<String, Option<Checksum>> = ggufs
        .iter()
        .map(|file| (file.path.clone(), file.checksum))
        .collect();

    let ggufs = ggufs
        .into_iter()
        .map(|file| Found::new(file.path.into(), file.size_bytes));
    GgufGroup::collect(ggufs.collect())
        .into_iter()
        .filter(|group| {
            group.helper_kind(&Headers::default()).is_none()
                && !group.is_downloading()
                && group.missing_parts(None).is_none()
        })
        .map(|group| Version {
            quantization: gguf::split_quantization(&group.stem).1,
            name: group.stem,
            files: group
                .files
                .into_iter()
                .map(|file| {
                    let path = file.path.to_string_lossy().into_owned();
                    RemoteFile {
                        checksum: checksums.get(&path).copied().flatten(),
                        path,
                        size_bytes: file.size_bytes,
                    }
                })
                .collect(),
        })
        .filter(|version| version.files.iter().all(is_first))
        .collect()
}

/// The model in the main folder. Like for the scanner, a folder below with weights of its own is
/// another model.
fn mlx_version(repo: &RepoId, mut files: Vec<RemoteFile>) -> Option<Version> {
    let other_models: Vec<String> = files
        .iter()
        .filter(|file| file.is_weights())
        .filter_map(|file| Some(format!("{}/", file.path.rsplit_once('/')?.0)))
        .collect();
    files.retain(|file| {
        let is_in = |folder: &String| file.path.starts_with(folder);
        is_part_of_mlx(file.name()) && !other_models.iter().any(is_in)
    });

    let in_main_folder = files.iter().filter(|file| !file.path.contains('/'));
    let names: Vec<&str> = in_main_folder.map(RemoteFile::name).collect();
    let mut seen = HashSet::new();
    let is_new = |file: &RemoteFile| seen.insert(file.path.to_ascii_lowercase());
    let is_complete = scan::mlx_missing(&names).is_empty() && files.iter().all(is_new);
    is_complete.then(|| Version {
        name: repo.name().to_owned(),
        quantization: mlx::quantization_from_name(repo.name()),
        files,
    })
}

/// A list of what is allowed, because a repository can also contain programs, and weights that run
/// one when they are opened.
fn is_part_of_mlx(name: &str) -> bool {
    ["README.md", "merges.txt", "vocab.txt"].contains(&name)
        || mlx::is_tokenizer_data(name)
        || ["jinja", "json", "safetensors"]
            .iter()
            .any(|end| scan::stem(name, end).is_some())
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::json;

    use super::super::tests::{client, hit};
    use super::*;
    use crate::fake_hugging_face::{FakeHuggingFace, Reply};

    pub const QWEN36: &str = include_str!("../../tests/fixtures/hugging_face/qwen3.6-files.json");
    pub const QWEN4: &str = include_str!("../../tests/fixtures/hugging_face/qwen4-files.json");
    pub const QWEN3_VL: &str =
        include_str!("../../tests/fixtures/hugging_face/qwen3-vl-files.json");

    fn versions_of(list: impl Into<String>, hit: &Hit) -> Vec<Version> {
        let list = list.into();
        let server = FakeHuggingFace::start(move |_| Reply::ok(list.as_str()));
        client(&server).versions(hit).unwrap()
    }

    fn list(paths: &[&str]) -> String {
        let file = |path: &&str| json!({"type": "file", "path": path, "size": 100});
        Value::from_iter(paths.iter().map(file)).to_string()
    }

    fn gguf(paths: &[&str]) -> Vec<Version> {
        versions_of(list(paths), &hit("a/b", Format::Gguf))
    }

    fn paths(version: &Version) -> Vec<&str> {
        version
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect()
    }

    /// Quantization, size and number of files
    fn overview(versions: &[Version]) -> Vec<(&str, u64, usize)> {
        let mut lines = Vec::new();
        for version in versions {
            let label = version.quantization.as_deref().unwrap_or("-");
            lines.push((label, version.size_bytes(), version.files.len()));
        }
        lines
    }

    #[test]
    fn all_versions_of_qwen_3_6() {
        let versions = versions_of(QWEN36, &hit("unsloth/Qwen3.6-35B-A3B-GGUF", Format::Gguf));
        let expected = [
            ("BF16", 69_376_638_176, 2),
            ("UD-Q8_K_XL", 38_451_182_560, 1),
            ("Q8_0", 36_903_140_320, 1),
            ("UD-Q6_K_XL", 31_843_777_504, 1),
            ("UD-Q6_K", 29_308_320_736, 1),
            ("UD-Q5_K_XL", 26_592_508_896, 1),
            ("UD-Q5_K_M", 26_456_194_016, 1),
            ("UD-Q5_K_S", 24_942_050_272, 1),
            ("UD-Q4_K_XL", 22_360_456_160, 1),
            ("UD-Q4_K_M", 22_134_528_992, 1),
            ("MXFP4_MOE", 21_706_144_736, 1),
            ("UD-Q4_K_S", 20_893_015_008, 1),
            ("UD-IQ4_NL_XL", 19_500_506_080, 1),
            ("UD-IQ4_NL", 18_040_888_288, 1),
            ("UD-IQ4_XS", 17_730_509_792, 1),
            ("UD-Q3_K_XL", 16_845_511_648, 1),
            ("UD-Q3_K_M", 16_600_710_112, 1),
            ("UD-Q3_K_S", 15_359_196_128, 1),
            ("UD-IQ3_S", 13_676_723_168, 1),
            ("UD-IQ3_XXS", 13_211_155_424, 1),
            ("UD-Q2_K_XL", 12_290_628_576, 1),
            ("UD-IQ2_M", 11_522_702_304, 1),
            ("UD-IQ2_XXS", 10_756_586_464, 1),
            ("UD-IQ1_M", 10_047_749_088, 1),
        ];
        assert_eq!(overview(&versions), expected);
        assert_eq!(versions[0].name, "Qwen3.6-35B-A3B-BF16");
        let parts = [
            "BF16/Qwen3.6-35B-A3B-BF16-00001-of-00002.gguf",
            "BF16/Qwen3.6-35B-A3B-BF16-00002-of-00002.gguf",
        ];
        assert_eq!(paths(&versions[0]), parts);
    }

    #[test]
    fn all_versions_of_qwen_4() {
        let versions = versions_of(QWEN4, &hit("unsloth/Qwen4-35B-A3B-GGUF", Format::Gguf));
        let expected = [
            ("BF16", 112_810_988_000, 3),
            ("UD-Q8_K_XL", 62_290_657_568, 2),
            ("Q8_0", 59_993_231_392, 2),
            ("UD-Q6_K_XL", 52_211_487_008, 2),
            ("UD-Q6_K", 50_947_469_600, 2),
            ("UD-Q5_K_XL", 43_198_980_896, 2),
            ("UD-Q5_K_M", 42_378_167_072, 2),
            ("UD-Q5_K_S", 41_258_550_048, 2),
            ("UD-Q4_K_XL", 36_239_364_384, 2),
            ("UD-Q4_K_M", 35_184_587_040, 2),
            ("UD-Q4_K_S", 34_175_766_816, 2),
            ("UD-IQ4_NL", 33_102_024_992, 2),
            ("UD-IQ4_XS", 32_036_540_704, 2),
            ("UD-Q3_K_XL", 30_881_001_760, 2),
            ("UD-IQ3_S", 29_809_193_248, 2),
            ("UD-IQ3_XXS", 28_735_222_048, 2),
            ("UD-Q2_K_XL", 27_681_796_384, 2),
            ("UD-IQ2_M", 26_612_994_336, 2),
            ("UD-IQ2_S", 25_540_333_856, 2),
            ("UD-IQ2_XS", 24_474_366_240, 2),
            ("UD-IQ2_XXS", 23_396_782_368, 2),
            ("UD-IQ1_M", 22_346_076_448, 2),
            ("UD-IQ1_S", 21_272_334_624, 2),
        ];
        assert_eq!(overview(&versions), expected);
    }

    #[test]
    fn mlx_is_one_version_with_the_allowed_files() {
        let hit = hit(
            "lmstudio-community/Qwen3-VL-8B-Instruct-MLX-4bit",
            Format::Mlx,
        );
        let versions = versions_of(QWEN3_VL, &hit);
        assert_eq!(overview(&versions), [("4bit", 5_776_638_682, 16)]);
        assert_eq!(versions[0].name, "Qwen3-VL-8B-Instruct-MLX-4bit");
        assert!(!paths(&versions[0]).contains(&".gitattributes"));

        let model = ["config.json", "model.safetensors", "tokenizer.json"];
        let mut files = model.to_vec();
        files.extend([
            "modeling_qwen.py",
            "pytorch_model.bin",
            "weights.pt",
            "data.pkl",
            "run.sh",
            "picture.png",
            "compat/tokenizer.json",
            "other/config.json",
            "other/model.safetensors",
            "other/below/config.json",
        ]);
        let versions = versions_of(list(&files), &hit);
        let expected = [&model[..], &["compat/tokenizer.json"]].concat();
        assert_eq!(paths(&versions[0]), expected);

        for missing in model {
            let rest: Vec<&str> = model.into_iter().filter(|name| *name != missing).collect();
            assert_eq!(versions_of(list(&rest), &hit), [], "without {missing}");
        }
        let twice = [&model[..], &["Config.json"]].concat();
        assert_eq!(versions_of(list(&twice), &hit), []);
    }

    #[test]
    fn only_complete_versions_and_no_helper_files() {
        let versions = gguf(&[
            "M-Q8_0-00001-of-00003.gguf",
            "M-Q8_0-00003-of-00003.gguf",
            "M-Q6_K-00002-of-00002.gguf",
            "M-Q5_K_M.gguf.part",
            "M-Q4_K_M.GGUF",
            "mmproj-M-F16.gguf",
            "M.mmproj-Q8_0.gguf",
            "MTP/mtp-M-Q8_0.gguf",
            "imatrix-M.gguf",
            "M-imatrix.gguf",
            "M.safetensors",
            "README.md",
        ]);
        assert_eq!(overview(&versions), [("Q4_K_M", 100, 1)]);
    }

    #[test]
    fn large_and_small_files_have_different_checksums() {
        let sha256 = "8da08e4459fbeafd30851c831cbd48e1a8d931c469594d4178492ea2c0a9f655";
        let sha1 = "bfd36a94f2df33f9f99f0d3abcfce583b48684d6";
        let checksum = |more: Value| {
            let mut entry = json!({"type": "file", "path": "M-Q8_0.gguf", "size": 5});
            entry
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            let list = Value::from(vec![entry]).to_string();
            versions_of(list, &hit("a/b", Format::Gguf))[0].files[0].checksum
        };
        let large = checksum(json!({"oid": sha1, "lfs": {"oid": sha256, "size": 5}}));
        assert_eq!(large, parse_hex(sha256).map(Checksum::Sha256));
        assert!(matches!(
            large,
            Some(Checksum::Sha256([0x8d, 0xa0, .., 0x55]))
        ));
        let small = checksum(json!({"oid": sha1.to_uppercase()}));
        assert_eq!(small, parse_hex(sha1).map(Checksum::GitSha1));
        for strange in [
            json!({}),
            json!({"oid": 7}),
            json!({"oid": sha256}),
            json!({"oid": format!("+{}", &sha1[1..])}),
            json!({"oid": sha1, "lfs": {}}),
            json!({"oid": sha1, "lfs": {"oid": sha1}}),
        ] {
            assert_eq!(checksum(strange.clone()), None, "{strange}");
        }
    }

    /// In LM Studio's folder all of them would have the same path.
    #[test]
    fn of_equal_names_the_one_in_the_main_folder_counts() {
        let versions = gguf(&[
            "M-Q8_0.gguf",
            "old/m-q8_0.gguf",
            "a/M-Q4_0.gguf",
            "b/M-Q4_0.gguf",
            "b/M-Q2_K.gguf",
        ]);
        let found: Vec<Vec<&str>> = versions.iter().map(paths).collect();
        assert_eq!(found, [["b/M-Q2_K.gguf"], ["M-Q8_0.gguf"]]);
    }

    #[test]
    fn unsafe_paths_and_strange_entries_are_left_out() {
        let bad = [
            "../M-Q8_0.gguf",
            "a/../../M-Q8_0.gguf",
            "/etc/M-Q8_0.gguf",
            "a//M-Q8_0.gguf",
            "./M-Q8_0.gguf",
            "~/../M-Q8_0.gguf",
            ".hidden/M-Q8_0.gguf",
            ".M-Q8_0.gguf",
            "a\\M-Q8_0.gguf\n",
            "M-Q8_0\u{0}.gguf",
            "M\u{202e}-Q8_0.gguf",
            "M\u{1b}[2J-Q8_0.gguf",
            "",
        ];
        assert_eq!(gguf(&bad), []);

        let strange = json!([
            7,
            {"type": "file"},
            {"type": "file", "path": 3, "size": 1},
            {"type": "file", "path": "no-size-Q8_0.gguf"},
            {"type": "file", "path": "less-Q8_0.gguf", "size": -1},
            {"type": "file", "path": "endless-Q8_0.gguf", "size": u64::MAX},
            {"type": "directory", "path": "folder-Q8_0.gguf", "size": 0},
            {"type": "file", "path": "good-Q8_0.gguf", "size": 5, "new": {}},
        ]);
        let versions = versions_of(strange.to_string(), &hit("a/b", Format::Gguf));
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].name, "good-Q8_0");
    }

    #[test]
    fn all_pages_of_a_fixed_state() {
        let next =
            |cursor: &str| format!("<https://huggingface.co/x?cursor={cursor}>; rel=\"next\"");
        let server = FakeHuggingFace::start(move |path| {
            if path.contains("/endless/") {
                Reply::ok("[]").with("Link", next("again"))
            } else if path.ends_with("&cursor=2") {
                Reply::ok(list(&["M-Q8_0-00002-of-00002.gguf"]))
            } else {
                Reply::ok(list(&["M-Q8_0-00001-of-00002.gguf"])).with("Link", next("2"))
            }
        });
        let model = hit("a/b", Format::Gguf);
        let versions = client(&server).versions(&model).unwrap();
        assert_eq!(overview(&versions), [("Q8_0", 200, 2)]);
        let first = format!(
            "/api/models/a/b/tree/{}?recursive=true&limit=1000",
            model.sha
        );
        assert_eq!(server.paths(), [first.clone(), first + "&cursor=2"]);

        let endless = client(&server).versions(&hit("a/endless", Format::Gguf));
        assert!(matches!(endless, Err(HuggingFaceError::Unexpected(_))));
        assert_eq!(server.requests().len(), 2 + MAX_PAGES);
    }
}
