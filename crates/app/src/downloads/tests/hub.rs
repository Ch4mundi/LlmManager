//! A Hugging Face on this Mac whose files are small and can really be loaded.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use llm_core::download::Order;
use llm_core::hugging_face::{Checksum, RemoteFile, RepoId, Version};
use llm_core::model::Format;
use sha2::{Digest, Sha256};

use crate::find::tests::fake_hugging_face::{FakeHuggingFace, Reply};
use crate::find::tests::hub::{SHA, hit, list};
use crate::testing::{CONFIG, header};

/// Two versions of one model
pub const TINY: &str = "maker/Tiny-GGUF";
/// A version with two parts
pub const PARTS: &str = "maker/Parts-GGUF";
/// For LM Studio
pub const MLX: &str = "community/Tiny-MLX-4bit";

const SIZE: usize = 60_000;

struct Repo {
    id: &'static str,
    files: Vec<(&'static str, Vec<u8>)>,
}

pub struct World {
    repos: Vec<Repo>,
    /// So many bytes at once, with a break after them
    pub pace: Option<(usize, Duration)>,
    /// In place of all contents
    pub status: Option<u16>,
    /// The content is not what the list of files has announced.
    pub is_damaged: bool,
}

pub struct Hub {
    server: FakeHuggingFace,
    world: Arc<Mutex<World>>,
}

/// A complete model file with this size
fn gguf(numbers: &[(&str, u32)], size: usize) -> Vec<u8> {
    let mut content = header(numbers);
    assert!(content.len() < size);
    content.resize(size, 7);
    content
}

fn checksum(content: &[u8]) -> [u8; 32] {
    Sha256::digest(content).into()
}

impl Hub {
    pub fn start() -> Self {
        let part = |number| {
            let numbers = [
                ("split.no", number),
                ("split.count", 2),
                ("split.tensors.count", 82),
            ];
            gguf(&numbers, SIZE / 2)
        };
        let repos = vec![
            Repo {
                id: TINY,
                files: vec![
                    ("Tiny-Q8_0.gguf", gguf(&[], SIZE)),
                    ("Tiny-Q4_K_M.gguf", gguf(&[], SIZE / 2)),
                ],
            },
            Repo {
                id: PARTS,
                files: vec![
                    ("Q8_0/Parts-Q8_0-00001-of-00002.gguf", part(0)),
                    ("Q8_0/Parts-Q8_0-00002-of-00002.gguf", part(1)),
                ],
            },
            Repo {
                id: MLX,
                files: vec![
                    ("config.json", CONFIG.into()),
                    ("model.safetensors", vec![7; SIZE]),
                    ("tokenizer.json", "{}".into()),
                ],
            },
        ];
        let world = Arc::new(Mutex::new(World {
            repos,
            pace: None,
            status: None,
            is_damaged: false,
        }));
        let shared = Arc::clone(&world);
        let answer = move |request: &str| {
            let world = shared.lock().unwrap_or_else(PoisonError::into_inner);
            world.answer(request)
        };
        Self {
            server: FakeHuggingFace::with_headers(answer),
            world,
        }
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn address(&self) -> String {
        self.server.address().to_owned()
    }

    pub fn paths(&self) -> Vec<String> {
        self.server.paths()
    }

    /// The version with this name, as the Find screen would order it
    pub fn order(&self, repo: &str, name: &str) -> Order {
        let world = self.world();
        let found = world.repos.iter().find(|other| other.id == repo).unwrap();
        let is_mlx = repo == MLX;
        let files = found.files.iter();
        let files = files.filter(|(path, _)| is_mlx || path.contains(name));
        let files = files.map(|(path, content)| RemoteFile {
            path: (*path).to_owned(),
            size_bytes: content.len() as u64,
            checksum: Some(Checksum::Sha256(checksum(content))),
        });
        Order {
            repo: RepoId::parse(repo).unwrap(),
            sha: SHA.to_owned(),
            format: if is_mlx { Format::Mlx } else { Format::Gguf },
            version: Version {
                name: name.to_owned(),
                quantization: name.split_once('-').map(|(_, end)| end.to_owned()),
                files: files.collect(),
            },
        }
    }
}

impl World {
    fn answer(&self, request: &str) -> Reply {
        let path = request.split(' ').nth(1).unwrap();
        let path = path.split('?').next().unwrap();
        if path == "/api/models" {
            let hits: Vec<String> = self.repos.iter().map(Repo::hit).collect();
            return list(&hits);
        }
        if let Some(rest) = path.strip_prefix("/api/models/") {
            let repo = self.repos.iter().find(|repo| rest.starts_with(repo.id));
            return Reply::ok(repo.unwrap().list());
        }
        if !path.starts_with("/cdn/") {
            return Reply::redirect(format!("/cdn{path}"));
        }
        if let Some(status) = self.status {
            return Reply::status(status);
        }
        let (repo, file) = path.split_once(&format!("/resolve/{SHA}/")).unwrap();
        let repo = self.repos.iter().find(|other| repo.ends_with(other.id));
        let files = &repo.unwrap().files;
        let (_, content) = files.iter().find(|(path, _)| *path == file).unwrap();
        self.piece(request, content)
    }

    fn piece(&self, request: &str, content: &[u8]) -> Reply {
        let mut lines = request.lines();
        let range = lines.find_map(|line| line.strip_prefix("range: bytes="));
        let Some((first, last)) = range.and_then(|range| range.split_once('-')) else {
            return Reply::ok(content);
        };
        let first: usize = first.parse().unwrap();
        let last = last.parse().map_or(content.len(), |last: usize| last + 1);
        let last = last.min(content.len());
        let mut body = content[first..last].to_vec();
        if self.is_damaged {
            body.fill(0);
        }
        let range = format!("bytes {first}-{}/{}", last - 1, content.len());
        Reply {
            status: 206,
            pace: self.pace,
            ..Reply::ok(body).with("Content-Range", range)
        }
    }
}

impl Repo {
    fn hit(&self) -> String {
        let tags = if self.id == MLX {
            r#""mlx", "safetensors""#
        } else {
            r#""gguf""#
        };
        hit(self.id, &format!(r#", "tags": [{tags}], "gated": false"#))
    }

    fn list(&self) -> String {
        let files = self.files.iter().map(|(path, content)| {
            let digits = checksum(content).map(|byte| format!("{byte:02x}")).concat();
            format!(
                r#"{{"type": "file", "path": "{path}", "size": {}, "oid": "", "lfs": {{"oid": "{digits}"}}}}"#,
                content.len()
            )
        });
        format!("[{}]", files.collect::<Vec<_>>().join(","))
    }
}
