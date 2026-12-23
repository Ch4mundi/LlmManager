//! Reads the models of Ollama directly from its folder, so the list also works while Ollama is
//! not running.
//!
//! A manifest names the data files ("blobs") of a model by their checksum. Several models can use
//! the same blob. It then belongs to the first of them by id, see [`ModelFile::also_used_by`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::gguf::GgufInfo;
use crate::mlx::read_json;
use crate::model::{Format, Missing, Model, ModelFile, SharedFile, Source, Status};
use crate::scan::{Scan, UnassignedFile, walk};

#[derive(Deserialize)]
struct Manifest {
    config: Option<Layer>,
    #[serde(default)]
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
struct Layer {
    #[serde(rename = "mediaType", default)]
    media_type: String,
    digest: String,
    size: u64,
}

impl Layer {
    /// Path below the Ollama folder. `None` for anything but a checksum, so that a manifest can
    /// never point to a file elsewhere.
    fn blob(&self) -> Option<PathBuf> {
        let hash = self.digest.strip_prefix("sha256:")?;
        let valid = hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
        valid.then(|| Path::new("blobs").join(format!("sha256-{hash}")))
    }

    fn is_model(&self) -> bool {
        // "tensor" is used by models in safetensors format.
        ["model", "tensor"].iter().any(|kind| {
            self.media_type
                .strip_prefix("application/vnd.ollama.image.")
                .is_some_and(|found| found == *kind)
        })
    }
}

#[derive(Default, Deserialize)]
struct ImageConfig {
    model_format: Option<String>,
    model_family: Option<String>,
    file_type: Option<String>,
}

/// A manifest with the blobs it names and their expected sizes.
struct Listed {
    id: String,
    name: String,
    manifest_path: PathBuf,
    content: Result<Content, String>,
}

struct Content {
    blobs: BTreeMap<PathBuf, u64>,
    config: Option<PathBuf>,
    weights: Option<PathBuf>,
}

pub(crate) fn scan(root: &Path, scan: &mut Scan) {
    let mut files = walk(root, &mut scan.problems);
    scan.total_bytes += files.values().sum::<u64>();

    // In the order of the ids, because paths are sorted.
    let listed: Vec<Listed> = files
        .keys()
        .filter_map(|path| {
            let (id, name) = id_and_name(path)?;
            Some(Listed {
                id,
                name,
                manifest_path: path.clone(),
                content: read_manifest(&root.join(path)),
            })
        })
        .collect();

    let mut users: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for model in &listed {
        for path in model
            .content
            .iter()
            .flat_map(|content| content.blobs.keys())
        {
            users
                .entry(path.clone())
                .or_default()
                .push(model.id.clone());
        }
    }

    let mut assigned = BTreeSet::new();
    for model in listed {
        assigned.insert(model.manifest_path.clone());
        if let Ok(content) = &model.content {
            assigned.extend(content.blobs.keys().cloned());
        }
        scan.models.push(to_model(root, model, &files, &users));
    }

    files.retain(|path, _| !assigned.contains(path));
    scan.unassigned
        .extend(files.into_iter().map(|(path, size_bytes)| UnassignedFile {
            path: root.join(path),
            size_bytes,
        }));
}

/// `manifests/registry.ollama.ai/library/gemma4/12b` is `gemma4:12b`. Other publishers and
/// registries stay part of the name, like in `ollama list`.
fn id_and_name(path: &Path) -> Option<(String, String)> {
    let parts: Vec<&str> = path
        .iter()
        .map(|part| part.to_str())
        .collect::<Option<_>>()?;
    let ["manifests", registry, publisher, model, tag] = parts[..] else {
        return None;
    };
    let name = match (registry, publisher) {
        ("registry.ollama.ai", "library") => format!("{model}:{tag}"),
        ("registry.ollama.ai", _) => format!("{publisher}/{model}:{tag}"),
        _ => format!("{registry}/{publisher}/{model}:{tag}"),
    };
    let id = format!("ollama:{registry}/{publisher}/{model}/{tag}");
    (tag != ".DS_Store").then_some((id, name))
}

fn read_manifest(path: &Path) -> Result<Content, String> {
    let manifest: Manifest = read_json(path).map_err(|error| error.to_string())?;
    let mut content = Content {
        blobs: BTreeMap::new(),
        config: None,
        weights: None,
    };
    for layer in manifest.config.iter().chain(&manifest.layers) {
        let Some(blob) = layer.blob() else {
            return Err("the manifest contains an invalid checksum".to_owned());
        };
        if layer.is_model() && content.weights.is_none() {
            content.weights = Some(blob.clone());
        }
        content.blobs.insert(blob, layer.size);
    }
    content.config = manifest.config.as_ref().and_then(Layer::blob);
    Ok(content)
}

fn to_model(
    root: &Path,
    listed: Listed,
    on_disk: &BTreeMap<PathBuf, u64>,
    users: &BTreeMap<PathBuf, Vec<String>>,
) -> Model {
    let Listed {
        id,
        name,
        manifest_path,
        content,
    } = listed;
    let mut model = Model {
        id,
        name,
        source: Source::Ollama,
        format: Format::Gguf,
        files: Vec::new(),
        helpers: Vec::new(),
        shared: Vec::new(),
        size_bytes: 0,
        quantization: None,
        architecture: None,
        max_context: None,
        status: Status::Ready,
        lms_key: None,
        gguf: None,
        mlx: None,
    };

    match content {
        Ok(content) => describe(&mut model, root, &content, on_disk, users),
        Err(error) => {
            model.status = Status::Unreadable {
                file: root.join(&manifest_path),
                error,
            };
        }
    }
    model.files.push(ModelFile {
        size_bytes: on_disk.get(&manifest_path).copied().unwrap_or_default(),
        path: root.join(manifest_path),
        also_used_by: Vec::new(),
    });
    model.size_bytes = model.files.iter().map(|file| file.size_bytes).sum();
    model
}

fn describe(
    model: &mut Model,
    root: &Path,
    content: &Content,
    on_disk: &BTreeMap<PathBuf, u64>,
    users: &BTreeMap<PathBuf, Vec<String>>,
) {
    let mut missing_blobs = 0;
    // The model data first, then the small files.
    let mut blobs: Vec<_> = content.blobs.iter().collect();
    blobs.sort_by_key(|&(path, _)| (Some(path) != content.weights.as_ref(), path));
    for (blob, expected) in blobs {
        let Some(&size_bytes) = on_disk.get(blob) else {
            missing_blobs += 1;
            continue;
        };
        if size_bytes != *expected {
            missing_blobs += 1;
        }
        let path = root.join(blob);
        let users = users.get(blob).map(Vec::as_slice).unwrap_or_default();
        match users.split_first() {
            Some((owner, _)) if *owner != model.id => model.shared.push(SharedFile {
                path,
                size_bytes,
                owner: owner.clone(),
            }),
            others => model.files.push(ModelFile {
                path,
                size_bytes,
                also_used_by: others
                    .map(|(_, others)| others.to_vec())
                    .unwrap_or_default(),
            }),
        }
    }

    // A broken description is no reason to hide the model: the fields only stay unknown.
    let config: ImageConfig = content
        .config
        .as_ref()
        .and_then(|path| read_json(&root.join(path)).ok())
        .unwrap_or_default();
    if config.model_format.as_deref() == Some("safetensors") {
        model.format = Format::Mlx;
    }

    let mut missing = Vec::new();
    if content.weights.is_none() {
        missing.push(Missing::Weights);
    }
    if missing_blobs > 0 {
        missing.push(Missing::Blobs {
            count: missing_blobs,
        });
    }
    if !missing.is_empty() {
        model.status = Status::Incomplete { missing };
    } else if let (Format::Gguf, Some(weights)) = (model.format, &content.weights) {
        let file = root.join(weights);
        match GgufInfo::read(&file) {
            Ok(info) => model.gguf = Some(info),
            Err(error) => {
                let error = error.to_string();
                model.status = Status::Unreadable { file, error };
            }
        }
    }

    let info = model.gguf.as_ref();
    model.quantization = config
        .file_type
        .or_else(|| info.and_then(|info| info.quantization.clone()));
    model.architecture = config
        .model_family
        .or_else(|| info.and_then(|info| info.architecture.clone()));
    model.max_context = info.and_then(|info| info.context_length);
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::gguf::testing::GgufBuilder;
    use crate::model::Status;
    use crate::paths::Paths;
    use crate::scan::tests::assert_every_file_once;

    const LIBRARY: &str = "manifests/registry.ollama.ai/library";

    struct Disk {
        _root: tempfile::TempDir,
        paths: Paths,
    }

    impl Disk {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let paths = Paths::under(root.path());
            Self { _root: root, paths }
        }

        fn write(&self, path: &str, content: impl AsRef<[u8]>) {
            let path = self.paths.ollama_models.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        /// Writes a blob and returns its entry for a manifest.
        fn blob(&self, kind: &str, digit: char, content: &[u8]) -> String {
            let hash = digit.to_string().repeat(64);
            self.write(&format!("blobs/sha256-{hash}"), content);
            let size = content.len();
            format!(
                r#"{{"mediaType": "application/vnd.ollama.image.{kind}",
                    "digest": "sha256:{hash}", "size": {size}}}"#
            )
        }

        fn manifest(&self, path: &str, config: &str, layers: &[&str]) {
            let layers = layers.join(",");
            self.write(
                path,
                format!(r#"{{"schemaVersion": 2, "config": {config}, "layers": [{layers}]}}"#),
            );
        }

        fn scan(&self) -> Scan {
            let scan = crate::scan::scan(&self.paths);
            assert_every_file_once(&scan, &self.paths.ollama_models);
            scan
        }
    }

    fn config(disk: &Disk) -> String {
        let content =
            br#"{"model_format": "gguf", "model_family": "gemma4", "file_type": "Q4_K_M"}"#;
        disk.blob("config", 'c', content)
    }

    #[test]
    fn complete_model() {
        let disk = Disk::new();
        let weights = GgufBuilder::model("test").build();
        let model = disk.blob("model", 'a', &weights);
        let license = disk.blob("license", '0', b"text");
        disk.manifest(
            &format!("{LIBRARY}/gemma4/12b"),
            &config(&disk),
            &[&license, &model],
        );
        let scan = disk.scan();
        let [model] = &scan.models[..] else { panic!() };
        assert_eq!(model.id, "ollama:registry.ollama.ai/library/gemma4/12b");
        assert_eq!(model.name, "gemma4:12b");
        assert_eq!(model.quantization.as_deref(), Some("Q4_K_M"));
        assert_eq!(model.architecture.as_deref(), Some("gemma4"));
        assert_eq!(model.max_context, Some(4096));
        assert_eq!(model.status, Status::Ready);
        assert!(!model.can_start());
        assert_eq!(model.files[0].size_bytes, weights.len() as u64);
        assert_eq!(model.files.len(), 4);
    }

    #[test]
    fn shared_blobs_belong_to_the_first_model() {
        let disk = Disk::new();
        let weights = disk.blob("model", 'a', &GgufBuilder::model("test").build());
        let own = disk.blob("params", 'b', b"{}");
        let config = config(&disk);
        disk.manifest(&format!("{LIBRARY}/m/1"), &config, &[&weights]);
        disk.manifest(&format!("{LIBRARY}/m/2"), &config, &[&weights, &own]);
        disk.manifest("manifests/hf.co/user/m/Q4", &config, &[&weights]);
        let scan = disk.scan();
        let names: Vec<&str> = scan.models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["hf.co/user/m:Q4", "m:1", "m:2"]);

        let [first, second, third] = &scan.models[..] else {
            panic!()
        };
        assert_eq!(
            first.files[0].also_used_by,
            [second.id.clone(), third.id.clone()]
        );
        assert!(first.shared.is_empty());
        assert_eq!(second.shared.len(), 2);
        // The size of all layers, no matter which model they belong to
        let manifest = |model: &Model| model.files.last().unwrap().size_bytes;
        assert_eq!(
            first.total_bytes() - manifest(first),
            second.total_bytes() - manifest(second)
        );
    }

    #[test]
    fn missing_and_damaged_data() {
        let disk = Disk::new();
        let config = config(&disk);
        let weights = disk.blob("model", 'a', b"not a GGUF file");
        let gone = weights.replace(&"a".repeat(64), &"d".repeat(64));
        let short = weights.replace("\"size\": 15", "\"size\": 16");
        disk.manifest(&format!("{LIBRARY}/m/damaged"), &config, &[&weights]);
        disk.manifest(&format!("{LIBRARY}/m/gone"), &config, &[&gone]);
        disk.manifest(&format!("{LIBRARY}/m/none"), &config, &[]);
        disk.manifest(&format!("{LIBRARY}/m/short"), &config, &[&short]);
        disk.write(&format!("{LIBRARY}/m/unreadable"), "{");
        let scan = disk.scan();
        let [damaged, gone, none, short, unreadable] = &scan.models[..] else {
            panic!()
        };
        let missing = |missing| Status::Incomplete {
            missing: vec![missing],
        };
        assert!(matches!(damaged.status, Status::Unreadable { .. }));
        assert_eq!(gone.status, missing(Missing::Blobs { count: 1 }));
        assert_eq!(none.status, missing(Missing::Weights));
        assert_eq!(short.status, missing(Missing::Blobs { count: 1 }));
        assert!(matches!(unreadable.status, Status::Unreadable { .. }));
    }

    #[test]
    fn a_manifest_cannot_point_outside_the_folder() {
        for digest in [
            "sha256:../../../secret",
            "sha256:",
            "../x",
            "sha256:/etc/hosts",
        ] {
            let disk = Disk::new();
            let layer = format!(r#"{{"digest": "{digest}", "size": 1}}"#);
            disk.manifest(&format!("{LIBRARY}/m/1"), &layer, &[]);
            let scan = disk.scan();
            assert!(matches!(scan.models[0].status, Status::Unreadable { .. }));
            assert_eq!(scan.models[0].files.len(), 1);
        }
    }

    #[test]
    fn unused_blobs_are_unassigned() {
        let disk = Disk::new();
        disk.write("blobs/sha256-123-partial", "unfinished download");
        disk.write("manifests/.DS_Store", "x");
        let scan = disk.scan();
        assert!(scan.models.is_empty());
        assert_eq!(scan.unassigned.len(), 2);
    }
}
