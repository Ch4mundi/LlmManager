//! `downloads.toml`: every download with the blocks that are safe on the disk.
//!
//! A block is only written here after its content is on the disk. So whatever ends the app or the
//! Mac, the list can know less than there is, but never more. The same is true for the blocks that
//! were only half loaded when a download was paused.
//!
//! The list is not trusted when it is read: it decides which files are written and deleted, and
//! anybody can edit it. A list that is damaged or from a newer app is never replaced.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};

use super::place::Identity;
use super::{Id, Order};
use crate::atomic_file;
use crate::hugging_face::{Checksum, MAX_FILE_BYTES, RepoId, is_safe, parse_hex};
use crate::model::Format;

const VERSION: u32 = 1;
/// More than this would have to be kept in memory again and again.
const MAX_BLOCK_BYTES: u64 = 1 << 30;
/// Enough for the largest file with blocks of 1 MB. Without a limit, a wrong number in the list
/// could fill the memory.
const MAX_BLOCKS: u64 = 1 << 20;
/// Far more than any model has. The largest repository that was seen has 851.
const MAX_FILES: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JournalError {
    #[error("cannot read {}: {message}", path.display())]
    Read { path: PathBuf, message: String },
    #[error("{} is damaged: {message}", path.display())]
    Damaged { path: PathBuf, message: String },
    #[error(
        "{} was written by a newer version of LlmManager (format {found}, known is {VERSION})",
        path.display()
    )]
    NewerVersion { path: PathBuf, found: i64 },
}

/// How far a download has come. After a restart, this decides what may be done without a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    /// Nothing exists on the disk.
    New,
    /// There can be `.part` files.
    Begun,
    /// Everything is loaded and checked, and the files get their final names. Some may have them.
    Placing,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub id: Id,
    pub repo: RepoId,
    pub sha: String,
    pub format: Format,
    pub name: String,
    pub quantization: Option<String>,
    pub stage: Stage,
    /// See [`super::Downloads::settle`]
    pub is_settled: bool,
    /// Stays the same for the whole download, also if a later app uses other blocks.
    pub block_bytes: u64,
    /// The ones that this download has created, below the model folder
    pub folders: Vec<String>,
    /// In the order in which they are loaded
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileEntry {
    /// In the repository
    pub path: String,
    pub size_bytes: u64,
    pub checksum: Checksum,
    /// Numbers of the blocks that are safe on the disk
    pub blocks: BTreeSet<u64>,
    /// How many bytes from the start of a block are safe on the disk, for blocks that were not
    /// finished when the download was paused. Never empty or a whole block. The numbers stay true
    /// while the rest is loaded, because it only goes behind them.
    pub begun: BTreeMap<u64, u64>,
    /// The `.part` file that this download has created
    pub part: Option<Identity>,
}

/// Where a file goes, below the model folder
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    pub folder: String,
    pub name: String,
}

impl Place {
    pub fn path(&self) -> String {
        format!("{}/{}", self.folder, self.name)
    }
}

impl FileEntry {
    pub fn block_count(&self, block_bytes: u64) -> u64 {
        self.size_bytes.div_ceil(block_bytes)
    }

    pub fn block(&self, block: u64, block_bytes: u64) -> std::ops::Range<u64> {
        let start = block * block_bytes;
        start..(start + block_bytes).min(self.size_bytes)
    }

    pub fn loaded_bytes(&self, block_bytes: u64) -> u64 {
        let size = |block: &u64| {
            let range = self.block(*block, block_bytes);
            range.end - range.start
        };
        let begun: u64 = self.begun.values().sum();
        self.blocks.iter().map(size).sum::<u64>() + begun
    }

    /// Whether this can be noted in [`Self::begun`]. The number of the block must be a real one.
    fn is_unfinished(&self, block: u64, bytes: u64, block_bytes: u64) -> bool {
        let range = self.block(block, block_bytes);
        (1..range.end.saturating_sub(range.start)).contains(&bytes) && !self.blocks.contains(&block)
    }

    /// Notes how much of these blocks is on the disk. Leaves out what [`Entry::validate`] refuses,
    /// or nobody could read the list any more: a block can be whole here if it was written, but the
    /// disk has reported an error after that. It is loaded again.
    pub fn note_begun(&mut self, mut begun: BTreeMap<u64, u64>, block_bytes: u64) {
        begun.retain(|block, bytes| self.is_unfinished(*block, *bytes, block_bytes));
        self.begun.extend(begun);
    }

    /// Nothing of it is on the disk any more.
    pub fn forget_content(&mut self) {
        self.blocks.clear();
        self.begun.clear();
    }
}

impl Entry {
    /// Checks everything again that could lead to another file or make a number too large.
    pub fn new(id: Id, order: &Order, block_bytes: u64) -> Result<Self, String> {
        let mut files = Vec::new();
        for file in &order.version.files {
            let checksum = file.checksum.ok_or("a file has no checksum")?;
            files.push(FileEntry {
                path: file.path.clone(),
                size_bytes: file.size_bytes,
                checksum,
                blocks: BTreeSet::new(),
                begun: BTreeMap::new(),
                part: None,
            });
        }
        if order.format == Format::Mlx {
            // The first file shows the scanner what is being loaded here.
            files.sort_by_key(|file| file.path != "config.json");
        }
        let entry = Self {
            id,
            repo: order.repo.clone(),
            sha: order.sha.clone(),
            format: order.format,
            name: order.version.name.clone(),
            quantization: order.version.quantization.clone(),
            stage: Stage::New,
            is_settled: false,
            block_bytes,
            folders: Vec::new(),
            files,
        };
        entry.validate()?;
        Ok(entry)
    }

    fn validate(&self) -> Result<(), String> {
        if self.sha.len() != 40 || !self.sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("the state of the repository is not valid".to_owned());
        }
        if !(1..=MAX_BLOCK_BYTES).contains(&self.block_bytes) {
            return Err("the size of the blocks is not valid".to_owned());
        }
        if !(1..=MAX_FILES).contains(&self.files.len()) {
            return Err("the number of files is not valid".to_owned());
        }
        let mut names = HashSet::new();
        for file in &self.files {
            let has_part_name = file.path.to_ascii_lowercase().ends_with(".part");
            if !is_safe(&file.path) || has_part_name {
                return Err("the path of a file is not valid".to_owned());
            }
            if file.size_bytes > MAX_FILE_BYTES {
                return Err("a file is too large".to_owned());
            }
            if !names.insert(self.place(file).path().to_ascii_lowercase()) {
                return Err("two files have the same name".to_owned());
            }
            let count = file.block_count(self.block_bytes);
            if count > MAX_BLOCKS {
                return Err("a file has too many blocks".to_owned());
            }
            if file.blocks.last().is_some_and(|last| *last >= count) {
                return Err("there are more blocks than the file has".to_owned());
            }
            let is_possible =
                |(block, bytes): (&u64, &u64)| file.is_unfinished(*block, *bytes, self.block_bytes);
            // The number of the block first, because a wrong one could lead to an overflow.
            let has_block = file
                .begun
                .last_key_value()
                .is_none_or(|(last, _)| *last < count);
            if !has_block || !file.begun.iter().all(is_possible) {
                return Err("the unfinished blocks of a file are not valid".to_owned());
            }
        }
        let known = self.all_folders();
        if !self.folders.iter().all(|folder| known.contains(folder)) {
            return Err("a folder does not belong to the download".to_owned());
        }
        Ok(())
    }

    /// GGUF files go directly into the folder of the repository, also if they are in a folder there:
    /// LM Studio would take its name for the name of the model.
    pub fn place(&self, file: &FileEntry) -> Place {
        let (folder, name) = match file.path.rsplit_once('/') {
            Some((folder, name)) => (Some(folder), name),
            None => (None, file.path.as_str()),
        };
        let repo = self.repo.to_string();
        Place {
            folder: match folder {
                Some(folder) if self.format == Format::Mlx => format!("{repo}/{folder}"),
                _ => repo,
            },
            name: name.to_owned(),
        }
    }

    /// Every folder that is needed, from the outside to the inside
    pub fn all_folders(&self) -> BTreeSet<String> {
        let mut folders = BTreeSet::new();
        for file in &self.files {
            let folder = self.place(file).folder;
            let ends = folder.match_indices('/').map(|(end, _)| end);
            folders.extend(ends.map(|end| folder[..end].to_owned()));
            folders.insert(folder);
        }
        folders
    }

    pub fn size_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size_bytes).sum()
    }

    pub fn loaded_bytes(&self) -> u64 {
        let files = self.files.iter();
        files.map(|file| file.loaded_bytes(self.block_bytes)).sum()
    }

    pub fn rest_bytes(&self) -> u64 {
        self.size_bytes() - self.loaded_bytes()
    }
}

/// The file as it is stored
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListFile {
    version: u32,
    #[serde(default)]
    downloads: Vec<DownloadFile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DownloadFile {
    id: u64,
    repo: String,
    sha: String,
    format: Format,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    quantization: Option<String>,
    stage: Stage,
    /// Is not in lists from before 2026-12-25.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    settled: bool,
    block_bytes: u64,
    folders: Vec<String>,
    files: Vec<PartFile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartFile {
    path: String,
    size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    git_sha1: Option<String>,
    /// `0-16 19`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    blocks: String,
    /// `17:1048576 18:65536`, the number of a block and how many bytes of it there are. Is not in
    /// lists from before 2026-12-25.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    begun: String,
    /// Inode and time of creation of the `.part` file
    #[serde(skip_serializing_if = "Option::is_none")]
    part: Option<String>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn write_blocks(blocks: &BTreeSet<u64>) -> String {
    let mut text = String::new();
    let mut blocks = blocks.iter().copied().peekable();
    while let Some(first) = blocks.next() {
        let mut last = first;
        while let Some(next) = blocks.next_if_eq(&(last + 1)) {
            last = next;
        }
        let space = if text.is_empty() { "" } else { " " };
        let _ = match first == last {
            true => write!(text, "{space}{first}"),
            false => write!(text, "{space}{first}-{last}"),
        };
    }
    text
}

/// `count` is the number of blocks that the file has.
fn read_blocks(text: &str, count: u64) -> Option<BTreeSet<u64>> {
    let mut blocks = BTreeSet::new();
    for part in text.split_whitespace() {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let (first, last): (u64, u64) = (first.parse().ok()?, last.parse().ok()?);
        if first > last || last >= count {
            return None;
        }
        blocks.extend(first..=last);
    }
    Some(blocks)
}

fn write_begun(begun: &BTreeMap<u64, u64>) -> String {
    let begun = begun
        .iter()
        .map(|(block, bytes)| format!("{block}:{bytes}"));
    begun.collect::<Vec<_>>().join(" ")
}

/// [`Entry::validate`] checks the numbers.
fn read_begun(text: &str) -> Option<BTreeMap<u64, u64>> {
    let mut begun = BTreeMap::new();
    for part in text.split_whitespace() {
        let (block, bytes) = part.split_once(':')?;
        begun.insert(block.parse().ok()?, bytes.parse().ok()?);
    }
    Some(begun)
}

impl From<&FileEntry> for PartFile {
    fn from(file: &FileEntry) -> Self {
        let (sha256, git_sha1) = match file.checksum {
            Checksum::Sha256(bytes) => (Some(hex(&bytes)), None),
            Checksum::GitSha1(bytes) => (None, Some(hex(&bytes))),
        };
        let part = file
            .part
            .map(|part| format!("{} {}", part.inode, part.created));
        Self {
            path: file.path.clone(),
            size: file.size_bytes,
            sha256,
            git_sha1,
            blocks: write_blocks(&file.blocks),
            begun: write_begun(&file.begun),
            part,
        }
    }
}

impl PartFile {
    fn into_entry(self, block_bytes: u64) -> Option<FileEntry> {
        let checksum = match (&self.sha256, &self.git_sha1) {
            (Some(hash), None) => Checksum::Sha256(parse_hex(hash)?),
            (None, Some(hash)) => Checksum::GitSha1(parse_hex(hash)?),
            _ => return None,
        };
        let part = match &self.part {
            Some(part) => {
                let (inode, created) = part.split_once(' ')?;
                Some(Identity {
                    inode: inode.parse().ok()?,
                    created: created.parse().ok()?,
                })
            }
            None => None,
        };
        let count = self.size.div_ceil(block_bytes.max(1));
        if count > MAX_BLOCKS {
            return None;
        }
        Some(FileEntry {
            checksum,
            blocks: read_blocks(&self.blocks, count)?,
            begun: read_begun(&self.begun)?,
            part,
            path: self.path,
            size_bytes: self.size,
        })
    }
}

impl From<&Entry> for DownloadFile {
    fn from(entry: &Entry) -> Self {
        Self {
            id: entry.id.0,
            repo: entry.repo.to_string(),
            sha: entry.sha.clone(),
            format: entry.format,
            name: entry.name.clone(),
            quantization: entry.quantization.clone(),
            stage: entry.stage,
            settled: entry.is_settled,
            block_bytes: entry.block_bytes,
            folders: entry.folders.clone(),
            files: entry.files.iter().map(PartFile::from).collect(),
        }
    }
}

impl TryFrom<DownloadFile> for Entry {
    type Error = String;

    fn try_from(file: DownloadFile) -> Result<Self, String> {
        let repo = RepoId::parse(&file.repo).ok_or("the name of a repository is not valid")?;
        let files = file.files.into_iter();
        let files = files.map(|part| part.into_entry(file.block_bytes));
        let files: Option<Vec<FileEntry>> = files.collect();
        let entry = Self {
            id: Id(file.id),
            repo,
            sha: file.sha,
            format: file.format,
            name: file.name,
            quantization: file.quantization,
            stage: file.stage,
            is_settled: file.settled,
            block_bytes: file.block_bytes,
            folders: file.folders,
            files: files.ok_or("the description of a file is not valid")?,
        };
        entry.validate()?;
        Ok(entry)
    }
}

/// The list in memory, which is always at least as new as the one in the file
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Journal {
    path: PathBuf,
    /// In the order of the user
    pub entries: Vec<Entry>,
}

impl Journal {
    /// Empty if there is no file yet.
    pub fn load(path: &Path) -> Result<Self, JournalError> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    path: path.to_owned(),
                    entries: Vec::new(),
                });
            }
            Err(error) => {
                return Err(JournalError::Read {
                    path: path.to_owned(),
                    message: error.to_string(),
                });
            }
        };
        let damaged = |message: String| JournalError::Damaged {
            path: path.to_owned(),
            message,
        };
        let text = str::from_utf8(&bytes).map_err(|error| damaged(error.to_string()))?;
        let table: toml::Table = text
            .parse()
            .map_err(|error: toml::de::Error| damaged(error.to_string()))?;
        // Before anything else: other fields may have another meaning in a newer version.
        match table.get("version").and_then(toml::Value::as_integer) {
            Some(found) if found > i64::from(VERSION) => {
                return Err(JournalError::NewerVersion {
                    path: path.to_owned(),
                    found,
                });
            }
            Some(found) if found == i64::from(VERSION) => {}
            _ => return Err(damaged("the version is missing or wrong".to_owned())),
        }
        let file: ListFile = toml::from_str(text).map_err(|error| damaged(error.to_string()))?;
        let entries = file.downloads.into_iter().map(Entry::try_from);
        let entries: Vec<Entry> = entries.collect::<Result<_, _>>().map_err(damaged)?;
        let ids: HashSet<Id> = entries.iter().map(|entry| entry.id).collect();
        if ids.len() != entries.len() {
            return Err(damaged("two downloads have the same number".to_owned()));
        }
        Ok(Self {
            path: path.to_owned(),
            entries,
        })
    }

    pub fn save(&self) -> io::Result<()> {
        let file = ListFile {
            version: VERSION,
            downloads: self.entries.iter().map(DownloadFile::from).collect(),
        };
        let text = toml::to_string(&file).map_err(io::Error::other)?;
        atomic_file::write(&self.path, text.as_bytes())
    }

    pub fn get(&self, id: Id) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn get_mut(&mut self, id: Id) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    pub fn next_id(&self) -> Id {
        let ids = self.entries.iter().map(|entry| entry.id.0);
        Id(ids.max().map_or(1, |id| id.saturating_add(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hugging_face::{RemoteFile, Version};

    const SHA: &str = "a483e9e6cbd595906af30beda3187c2663a1118c";

    fn order(format: Format, paths: &[&str]) -> Order {
        let files = paths.iter().map(|path| RemoteFile {
            path: (*path).to_owned(),
            size_bytes: 45_000,
            checksum: Some(Checksum::GitSha1([7; 20])),
        });
        Order {
            repo: RepoId::parse("maker/Model").unwrap(),
            sha: SHA.to_owned(),
            format,
            version: Version {
                name: "Model-Q8_0".to_owned(),
                quantization: None,
                files: files.collect(),
            },
        }
    }

    fn entry(id: u64, format: Format, paths: &[&str]) -> Entry {
        Entry::new(Id(id), &order(format, paths), 10_000).unwrap()
    }

    fn journal() -> (tempfile::TempDir, Journal) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("downloads.toml");
        let mut first = entry(3, Format::Gguf, &["Q8/M-Q8_0.gguf"]);
        first.stage = Stage::Begun;
        first.quantization = Some("Q8_0".to_owned());
        first.folders = vec!["maker/Model".to_owned()];
        first.files[0].checksum = Checksum::Sha256([0xab; 32]);
        first.files[0].blocks = BTreeSet::from([0, 1, 2]);
        first.files[0].begun = BTreeMap::from([(3, 1700), (4, 4999)]);
        first.files[0].part = Some(Identity {
            inode: 59_010_135,
            created: 1_798_157_227_299_893_948,
        });
        let entries = vec![first, entry(1, Format::Mlx, &["a/b.json", "config.json"])];
        (folder, Journal { path, entries })
    }

    #[test]
    fn the_list_comes_back_as_it_was() {
        let (_folder, journal) = journal();
        let empty = Journal::load(&journal.path).unwrap();
        assert!(empty.entries.is_empty() && empty.next_id() == Id(1));
        journal.save().unwrap();
        assert_eq!(Journal::load(&journal.path).unwrap(), journal);
        assert_eq!(journal.next_id(), Id(4));
        let text = fs::read_to_string(&journal.path).unwrap();
        for line in [
            "version = 1",
            "blocks = \"0-2\"",
            "begun = \"3:1700 4:4999\"",
            "part = \"59010135 1798157227299893948\"",
            "git_sha1 = \"0707070707070707070707070707070707070707\"",
        ] {
            assert!(
                text.lines().any(|known| known == line),
                "{line} is not in {text}"
            );
        }
    }

    /// Whatever a job has left behind, the list can be read afterwards.
    #[test]
    fn only_unfinished_blocks_are_noted() {
        let (_folder, mut journal) = journal();
        let file = &mut journal.entries[0].files[0];
        // 0 is finished, 3 has more now, and 4 was written completely, but is not safe.
        file.note_begun(BTreeMap::from([(0, 5), (3, 1800), (4, 5000)]), 10_000);
        assert_eq!(file.begun, BTreeMap::from([(3, 1800), (4, 4999)]));
        file.begun.clear();
        file.note_begun(BTreeMap::from([(3, 0), (4, 5000)]), 10_000);
        assert!(file.begun.is_empty());
        journal.save().unwrap();
        assert_eq!(Journal::load(&journal.path).unwrap(), journal);
    }

    /// Written before there were unfinished blocks and [`super::super::Downloads::settle`]
    #[test]
    fn an_old_list() {
        let (_folder, mut journal) = journal();
        journal.entries[0].files[0].begun.clear();
        journal.save().unwrap();
        let text = fs::read_to_string(&journal.path).unwrap();
        assert!(!text.contains("begun = ") && !text.contains("settled"));
        assert_eq!(Journal::load(&journal.path).unwrap(), journal);
    }

    #[test]
    fn blocks_as_text() {
        let read = |text: &str| read_blocks(text, 100).map(|blocks| write_blocks(&blocks));
        for text in ["", "0", "0-99", "3 5-7 99"] {
            assert_eq!(read(text).as_deref(), Some(text));
        }
        assert_eq!(read("5 1 2 3-4").as_deref(), Some("1-5"));
        for text in [
            "100",
            "0-100",
            "7-5",
            "-1",
            "1-",
            "x",
            "0-18446744073709551615",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[test]
    fn nothing_in_the_file_is_trusted() {
        let (_folder, journal) = journal();
        journal.save().unwrap();
        let good = fs::read_to_string(&journal.path).unwrap();
        let load = |text: &str| {
            fs::write(&journal.path, text).unwrap();
            let result = Journal::load(&journal.path);
            assert_eq!(fs::read_to_string(&journal.path).unwrap(), text);
            result
        };
        let newer = load(&good.replace("version = 1", "version = 2\nnew = true"));
        assert!(matches!(
            newer,
            Err(JournalError::NewerVersion { found: 2, .. })
        ));

        for (from, to) in [
            ("version = 1", "version = 0"),
            ("version = 1", ""),
            ("version = 1", "version = \"1\""),
            ("version = 1", "version = 1\nunknown = 1"),
            ("id = 3", "id = 1"),
            ("id = 3", "id = -3"),
            ("maker/Model\"\nsha", "../Model\"\nsha"),
            ("maker/Model\"\nsha", "maker\"\nsha"),
            (SHA, "main"),
            (SHA, "../../../../../../../../../../../../etc"),
            ("\"begun\"", "\"other\""),
            ("maker/Model\"\nsha", "maker/.Model\"\nsha"),
            ("block_bytes = 10000", "block_bytes = 0"),
            ("block_bytes = 10000", "block_bytes = 9000000000000"),
            ("[\"maker/Model\"]", "[\"maker/Other\"]"),
            ("[\"maker/Model\"]", "[\"..\"]"),
            ("Q8/M-Q8_0.gguf", "../M-Q8_0.gguf"),
            ("Q8/M-Q8_0.gguf", "/etc/hosts"),
            ("Q8/M-Q8_0.gguf", ".hidden"),
            ("Q8/M-Q8_0.gguf", "M.gguf.part"),
            ("a/b.json", "Config.json"),
            ("a/b.json", "a/../../b.json"),
            ("size = 45000", "size = -1"),
            ("size = 45000", "size = 9000000000000000"),
            ("0-2", "0-5"),
            ("0-2", "2-1"),
            ("3:1700", "2:1700"),
            ("3:1700", "3:0"),
            ("3:1700", "3:10000"),
            ("3:1700", "3:18446744073709551615"),
            ("3:1700", "3"),
            ("3:1700", "3:-1"),
            ("4:4999", "4:5000"),
            ("4:4999", "5:1"),
            ("4:4999", "18446744073709551615:1"),
            ("59010135 1798157227299893948", "59010135"),
            ("abab", "zzzz"),
            ("git_sha1 = \"07", "git_sha1 = \"0707"),
            ("git_sha1", "sha256"),
        ] {
            let text = good.replacen(from, to, 1);
            assert_ne!(text, good, "{from}");
            let result = load(&text);
            assert!(
                matches!(result, Err(JournalError::Damaged { .. })),
                "{to}: {result:?}"
            );
        }
        assert!(load("\u{0}").is_err());
        // Must not fill the memory before it is refused
        let endless = good
            .replacen("size = 45000", "size = 9000000000000000000", 1)
            .replacen("block_bytes = 10000", "block_bytes = 1", 1)
            .replacen("0-2", "0-8999999999999999999", 1);
        assert!(load(&endless).is_err());
        assert_eq!(load(&good), Ok(journal.clone()));
    }

    #[test]
    fn where_files_go() {
        let places = |format, paths: &[&str]| -> Vec<String> {
            let entry = entry(1, format, paths);
            let places = entry.files.iter().map(|file| entry.place(file).path());
            places.collect()
        };
        assert_eq!(
            places(Format::Gguf, &["Q8/deep/M.gguf"]),
            ["maker/Model/M.gguf"]
        );
        let mlx = ["a/b/c.json", "config.json", "x.json"];
        let expected = [
            "maker/Model/config.json",
            "maker/Model/a/b/c.json",
            "maker/Model/x.json",
        ];
        assert_eq!(places(Format::Mlx, &mlx), expected);
        let folders = entry(1, Format::Mlx, &mlx).all_folders();
        let expected = ["maker", "maker/Model", "maker/Model/a", "maker/Model/a/b"];
        assert_eq!(folders.into_iter().collect::<Vec<_>>(), expected);

        // In the model folder, both would be the same file.
        let twice = order(Format::Gguf, &["a/M.gguf", "b/m.gguf"]);
        assert!(Entry::new(Id(1), &twice, 10_000).is_err());
        assert!(Entry::new(Id(1), &order(Format::Gguf, &[]), 10_000).is_err());
        assert!(Entry::new(Id(1), &order(Format::Gguf, &["../M.gguf"]), 10_000).is_err());
    }

    #[test]
    fn sizes_of_blocks() {
        let mut entry = entry(1, Format::Gguf, &["M.gguf"]);
        let file = &mut entry.files[0];
        assert_eq!(file.block_count(10_000), 5);
        assert_eq!(file.block(4, 10_000), 40_000..45_000);
        file.blocks = BTreeSet::from([1, 4]);
        assert_eq!((entry.loaded_bytes(), entry.rest_bytes()), (15_000, 30_000));
        entry.files[0].begun = BTreeMap::from([(0, 700), (3, 1)]);
        assert_eq!((entry.loaded_bytes(), entry.rest_bytes()), (15_701, 29_299));
    }
}
