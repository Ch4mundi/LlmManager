//! The names that LM Studio gives to MLX models that are not from its own catalog, for example to
//! the ones that this app has downloaded. Without the name, nobody can load the model.
//!
//! There is no file with these names, only `lms ls --json`. It opens LM Studio if it does not run,
//! so it is only asked if something answers at the port. For the time after that, the names are
//! kept in `lm-studio-names.toml`. A name that is wrong by then does no harm: before a start, LM
//! Studio has to list it, see [`LmStudio::look_up`].

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::atomic_file;
use crate::lm_studio::LmStudio;
use crate::model::{Format, Model, Source, Status};
use crate::paths::Paths;
use crate::scan::remove_ambiguous_keys;

/// Name by folder, in lower case and below the model folder
type Names = BTreeMap<String, String>;

#[derive(Default, Serialize, Deserialize)]
struct NamesFile {
    #[serde(default)]
    names: Names,
}

pub(crate) fn give(paths: &Paths, lm_studio: &LmStudio, models: &mut [Model]) {
    let folders: Vec<Option<String>> = models.iter().map(unnamed_folder).collect();
    if folders.iter().all(Option::is_none) {
        return;
    }
    let known = load(paths);
    let listed = lm_studio.list();
    let names = match listed.and_then(|json| parse(&json, &paths.lmstudio_models)) {
        Some(mut names) => {
            names.retain(|folder, _| folders.contains(&Some(folder.clone())));
            if names != known {
                save(paths, &names);
            }
            names
        }
        None => known,
    };
    for (model, folder) in models.iter_mut().zip(folders) {
        if let Some(folder) = folder {
            model.lms_key = names.get(&folder).cloned();
        }
    }
    remove_ambiguous_keys(models);
}

/// The folder of a model that has no name yet
fn unnamed_folder(model: &Model) -> Option<String> {
    let is_unnamed = model.source == Source::LmStudio
        && model.format == Format::Mlx
        && model.status == Status::Ready
        && model.lms_key.is_none();
    let folder = model.id.strip_prefix("lmstudio:")?;
    is_unnamed.then(|| folder.to_lowercase())
}

/// `None` if this is no list of models. A name that several models have is left out, because `lms`
/// could load the wrong one.
fn parse(json: &[u8], root: &Path) -> Option<Names> {
    let list: Value = serde_json::from_slice(json).ok()?;
    let mut uses: HashMap<&str, usize> = HashMap::new();
    let mut names = Names::new();
    for model in list.as_array()? {
        let Some(name) = model["modelKey"].as_str() else {
            continue;
        };
        *uses.entry(name).or_default() += 1;
        let is_mlx = model["format"].as_str() == Some("safetensors");
        let Some(path) = model["path"].as_str().map(Path::new).filter(|_| is_mlx) else {
            continue;
        };
        let path = path.strip_prefix(root).unwrap_or(path);
        // LM Studio names the folder, but for GGUF models it is the file.
        let is_file = path.extension().is_some_and(|end| end == "safetensors");
        let folder = path.parent().filter(|_| is_file).unwrap_or(path);
        names.insert(folder.to_string_lossy().to_lowercase(), name.to_owned());
    }
    names.retain(|_, name| uses.get(name.as_str()) == Some(&1));
    Some(names)
}

/// Empty if there is nothing useful. LM Studio says it again.
fn load(paths: &Paths) -> Names {
    let text = fs::read_to_string(paths.lm_studio_names()).unwrap_or_default();
    toml::from_str::<NamesFile>(&text).unwrap_or_default().names
}

fn save(paths: &Paths, names: &Names) {
    let file = NamesFile {
        names: names.clone(),
    };
    if let Ok(text) = toml::to_string(&file) {
        // If this fails, only the next time without LM Studio has no names.
        let _ = atomic_file::write(&paths.lm_studio_names(), text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_lm_studio::{FakeLmStudio, FakeModel};
    use crate::lm_studio::Timing;
    use crate::scan::scan;

    const FOLDER: &str = "community/Gemma-4-MLX-4bit";

    /// Two MLX models without a manifest, and one with it
    fn home() -> (tempfile::TempDir, Paths) {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        for folder in [FOLDER, "community/Other-4bit", "maker/Hub-4bit"] {
            let folder = paths.lmstudio_models.join(folder);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("config.json"), r#"{"model_type": "gemma4"}"#).unwrap();
            fs::write(folder.join("tokenizer.json"), "{}").unwrap();
            let header = br#"{}"#;
            let length = (header.len() as u64).to_le_bytes();
            let weights = [&length[..], header].concat();
            fs::write(folder.join("model.safetensors"), weights).unwrap();
        }
        let manifest = paths.lmstudio_hub.join("models/maker/hub/manifest.json");
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        let text = r#"{"owner": "maker", "name": "hub", "dependencies": [{"purpose": "baseModel",
            "sources": [{"user": "maker", "repo": "Hub-4bit"}]}]}"#;
        fs::write(manifest, text).unwrap();
        (root, paths)
    }

    fn model(key: &str, path: &str) -> FakeModel {
        FakeModel::new(key, "mlx", path)
    }

    #[test]
    fn names_from_lm_studio() {
        let (root, paths) = home();
        let fake = FakeLmStudio::install(root.path(), Vec::new());
        let lm_studio = LmStudio::new(fake.lms.clone(), fake.port, Timing::default());
        let names = || {
            let mut models = scan(&paths).models;
            give(&paths, &lm_studio, &mut models);
            let names = models.into_iter().map(|model| model.lms_key);
            names.map(Option::unwrap_or_default).collect::<Vec<_>>()
        };
        // `lms` would open LM Studio, so it is not asked.
        fake.outside(|world| world.runs = false);
        assert_eq!(names(), ["", "", "maker/hub"]);
        assert!(fake.world().calls.is_empty());

        fake.outside(|world| world.runs = true);
        fake.world().models = vec![
            model("gemma-4", &FOLDER.to_uppercase()),
            model("other@4bit", "community/other-4bit/model.safetensors"),
            model("maker/hub", "maker/hub"),
        ];
        let both = ["gemma-4", "other@4bit", "maker/hub"];
        assert_eq!(names(), both);
        assert_eq!(fake.world().calls, ["ls --json"]);

        // Still known without LM Studio
        fake.outside(|world| world.runs = false);
        assert_eq!(names(), both);
        assert_eq!(fake.world().calls.len(), 1);

        // LM Studio is right, whatever is in the file. The same name twice is of no use.
        fake.outside(|world| world.runs = true);
        fake.world().models = vec![
            model("gemma-4", FOLDER),
            model("gemma-4", "somebody/Gemma-4-GGUF/gemma-4.gguf"),
            model("renamed", "community/Other-4bit"),
        ];
        assert_eq!(names(), ["", "renamed", "maker/hub"]);
        fs::write(paths.lm_studio_names(), "damaged").unwrap();
        assert_eq!(names(), ["", "renamed", "maker/hub"]);

        // The one from the catalog has the same name.
        fake.world().models = vec![model("maker/hub", FOLDER)];
        assert_eq!(names(), ["", "", ""]);
    }

    #[test]
    fn only_a_list_counts() {
        let root = Path::new("/models");
        for text in ["", "{}", "[1", "null", "Error: no server"] {
            assert_eq!(parse(text.as_bytes(), root), None, "{text}");
        }
        assert_eq!(parse(b"[]", root), Some(Names::new()));
        let odd =
            br#"[1, {}, {"modelKey": "a"}, {"modelKey": "b", "format": "gguf", "path": "x/y"},
            {"modelKey": "c", "format": "safetensors", "path": "/models/X/Y"}]"#;
        let expected = Names::from([("x/y".to_owned(), "c".to_owned())]);
        assert_eq!(parse(odd, root), Some(expected));
    }
}
