use std::collections::BTreeMap;
use std::fs::FileTimes;
use std::os::unix::fs::symlink;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;
use crate::atomic_file::tests::full_disk_for;
use crate::fake_launchd::{FakeLaunchd, Run, free_port};
use crate::fake_lm_studio::{Cancelled, FakeLmStudio, FakeModel, Load};
use crate::fake_ollama::{Delete, FakeOllama, Serve};
use crate::fake_splash::FakeSplash;
use crate::gguf::testing::GgufBuilder;
use crate::llama_server::{self, LlamaServer};
use crate::lm_studio::{self, LmStudio};
use crate::mlx::tests::weights;
use crate::registry::{Entry, Runner};
use crate::scan::tests::assert_every_file_once;
use crate::splash::{self, Splash};
use crate::system::Memory;

const CONFIG: &str = r#"{"model_type": "test", "max_position_embeddings": 4096}"#;
const LIBRARY: &str = "manifests/registry.ollama.ai/library";
const POLL: Duration = Duration::from_millis(5);

/// A Mac with models, a list, and programs that only pretend. Its Trash is a folder of the test.
struct Desk {
    paths: Paths,
    launchd: FakeLaunchd,
    studio: FakeLmStudio,
    ollama: FakeOllama,
    remover: Remover,
    /// Programs that run, by their paths
    programs: Arc<Mutex<Vec<PathBuf>>>,
    /// So many more files go into the Trash. After that, macOS refuses it.
    room: Arc<AtomicUsize>,
    /// Happens when the next file is on its way into the Trash
    meanwhile: Arc<Mutex<Option<Event>>>,
    _root: tempfile::TempDir,
}

type Event = Box<dyn FnOnce() + Send>;
/// Everything by its path, with the content of files
type Files = BTreeMap<String, Option<Vec<u8>>>;

impl Desk {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        // The folder for temporary files is behind a link, and paths are compared here.
        let home = root.path().canonicalize().unwrap();
        let paths = Paths::under(&home);
        assert_not_real(&paths);
        for folder in [&paths.scripts, &paths.app_support, &paths.lmstudio_models] {
            fs::create_dir_all(folder).unwrap();
        }
        let launchd = FakeLaunchd::install(
            &home,
            &paths.llama_serve(),
            &paths.launch_agents,
            &paths.selected_file(),
        );
        let studio = FakeLmStudio::install(&home, Vec::new());
        let ollama = FakeOllama::install(&paths.ollama);
        let timing = llama_server::Timing {
            poll: POLL,
            stop_poll: POLL,
            ..llama_server::Timing::default()
        };
        let llama = LlamaServer::new(
            paths.clone(),
            launchd.launchctl.clone(),
            launchd.port,
            timing,
        );
        let timing = lm_studio::Timing {
            poll: POLL,
            late: Duration::from_secs(5),
            ..lm_studio::Timing::default()
        };
        let lm_studio = LmStudio::new(studio.lms.clone(), studio.port, timing);
        let memory = Memory::new(Default::default);
        let splash = Splash::new(
            paths.clone(),
            launchd.launchctl.clone(),
            free_port(),
            splash::Timing::default(),
        );
        let ollama_port = studio.ollama_port;
        let control = Control::new(paths.clone(), llama, lm_studio, splash, ollama_port, memory);

        let programs: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
        let running = Running::new({
            let programs = Arc::clone(&programs);
            move || programs.lock().unwrap().clone()
        });
        let room = Arc::new(AtomicUsize::new(usize::MAX));
        let meanwhile: Arc<Mutex<Option<Event>>> = Arc::default();
        let trash = Trash::new({
            let (folder, room, meanwhile) = (home.join(".Trash"), room.clone(), meanwhile.clone());
            move |path| {
                if let Some(event) = meanwhile.lock().unwrap().take() {
                    event();
                }
                if room.load(Ordering::Relaxed) == 0 {
                    return Err(io::Error::other("no room in the Trash"));
                }
                room.fetch_sub(1, Ordering::Relaxed);
                move_into(&folder, path)
            }
        });
        let timing = Timing {
            poll: POLL,
            ready: Duration::from_secs(20),
            ..Timing::default()
        };
        Self {
            remover: Remover::new(control, trash, running, timing),
            paths,
            launchd,
            studio,
            ollama,
            programs,
            room,
            meanwhile,
            _root: root,
        }
    }

    /// Three GGUF models: `a` has a folder of its own, `b` and `c` share one, and `b` has two entries.
    /// The user has written comments into the list. `a` is the default.
    fn with_list() -> Self {
        let desk = Self::new();
        desk.gguf("maker/a-GGUF/a-Q4_K_M.gguf")
            .write("maker/a-GGUF/README.md", "about a")
            .gguf("maker/b-GGUF/b-Q4_K_M.gguf")
            .gguf("maker/b-GGUF/c-Q4_K_M.gguf");
        desk.list(
            "a",
            &[
                ("a", "maker/a-GGUF/a-Q4_K_M.gguf"),
                ("b", "maker/b-GGUF/b-Q4_K_M.gguf"),
                ("c", "maker/b-GGUF/c-Q4_K_M.gguf"),
                ("b-fast", "maker/b-GGUF/b-Q4_K_M.gguf"),
            ],
        );
        desk
    }

    fn path(&self, path: &str) -> PathBuf {
        self.paths.lmstudio_models.join(path)
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) -> &Self {
        write(&self.path(path), content);
        self
    }

    fn gguf(&self, path: &str) -> &Self {
        self.write(path, GgufBuilder::model("test").build())
    }

    fn mlx(&self, folder: &str) -> &Self {
        self.write(&format!("{folder}/config.json"), CONFIG)
            .write(&format!("{folder}/tokenizer.json"), "{}")
            .write(&format!("{folder}/model.safetensors"), weights(10))
    }

    /// The list as a person could have written it, and the one of the terminal commands
    fn list(&self, default: &str, entries: &[(&str, &str)]) {
        let mut text = format!("# My models\nversion = 1\ndefault = \"{default}\" # the best\n");
        for (key, file) in entries {
            let file = self.path(file);
            text += &format!(
                "\n# About {key}\n[[models]]\nkey = \"{key}\"\nrunner = \"llama_cpp\"\n\
                 file = {file:?}\nalias   =   \"{key}-alias\"\ncontext = 65536\n\
                 extra_flags = [\"--temp\", \"1.0\"] # for {key}\nnotes = \"Note on {key}\"\n"
            );
            let mut world = self.launchd.world();
            world.aliases.insert((*key).into(), format!("{key}-alias"));
            world.files.insert((*key).into(), file);
        }
        fs::write(self.paths.models_file(), text).unwrap();
        // The user has agreed that the app writes it.
        let _ = fs::remove_file(self.paths.zsh_list());
        let look = zsh_sync::look(&self.paths).unwrap();
        zsh_sync::write(&self.paths, &look).unwrap();
        self.select(default);
    }

    fn select(&self, key: &str) {
        write(&self.paths.selected_file(), format!("{key}\n"));
    }

    fn selected(&self) -> String {
        let text = fs::read_to_string(self.paths.selected_file()).unwrap();
        text.trim_end().to_owned()
    }

    fn registry(&self) -> Registry {
        Registry::load(&self.paths).unwrap().unwrap()
    }

    fn keys(&self) -> Vec<String> {
        let entries = self.registry().entries.into_iter();
        entries.map(|entry| entry.key).collect()
    }

    fn change_entry(&self, key: &str, change: impl FnOnce(&mut Entry)) {
        let before = self.registry().get(key).unwrap().clone();
        let mut after = before.clone();
        change(&mut after);
        let edit = Edit::Change {
            before,
            after,
            is_default: false,
        };
        self.remover.control.edit(&edit).unwrap();
    }

    fn scan(&self) -> Scan {
        let scan = scan(&self.paths);
        for problem in &scan.problems {
            assert!(matches!(problem, crate::scan::Problem::Ignored { .. }));
        }
        scan
    }

    fn names(&self) -> Vec<String> {
        self.scan()
            .models
            .into_iter()
            .map(|model| model.name)
            .collect()
    }

    fn target(&self, name: &str) -> Target {
        let models = self.scan().models;
        let model = models.into_iter().find(|model| model.name == name);
        Target::Model(model.unwrap_or_else(|| panic!("{name} is not there")).id)
    }

    fn plan(&self, name: &str) -> Plan {
        self.remover.plan(&self.target(name)).unwrap()
    }

    fn obstacles(&self, name: &str) -> Vec<Obstacle> {
        let before = self.everything();
        let plan = self.plan(name);
        if !plan.is_possible() {
            // The same answer if somebody tries it nevertheless
            let agreed = Plan {
                obstacles: Vec::new(),
                ..plan.clone()
            };
            let outcome = self.remover.remove(&agreed, &Cancel::default());
            match outcome {
                Ok(Outcome::Changed(Some(new))) => assert_eq!(new.obstacles, plan.obstacles),
                Err(failure) => assert_eq!(failure.why, Why::Busy),
                other => panic!("{other:?}"),
            }
        }
        assert_same(&self.everything(), &before);
        plan.obstacles
    }

    fn try_to_remove(&self, name: &str) -> Result<Outcome, Failure> {
        let plan = self.plan(name);
        assert_eq!(plan.obstacles, []);
        self.remover.remove(&plan, &Cancel::default())
    }

    fn remove(&self, name: &str) -> Removed {
        self.remove_plan(&self.plan(name))
    }

    fn remove_plan(&self, plan: &Plan) -> Removed {
        match self.remover.remove(plan, &Cancel::default()) {
            Ok(Outcome::Done(removed)) => *removed,
            other => panic!("{other:?}"),
        }
    }

    /// Every file and folder of the home folder with its content, without what only belongs to the
    /// app and the test
    fn everything(&self) -> Files {
        let mut found = BTreeMap::new();
        list(&self.paths.home, &self.paths.home, &mut found);
        found.retain(|path, _| {
            // The names that LM Studio has given to models are only kept for later.
            let is_of_app = path.ends_with(".lock") || path.ends_with("/lm-studio-names.toml");
            !is_of_app && !path.starts_with("Library/Logs")
        });
        found
    }

    /// The same without the Trash, which may keep an empty folder
    fn outside_trash(&self) -> Files {
        let mut found = self.everything();
        found.retain(|path, _| !path.starts_with(".Trash"));
        found
    }

    fn in_trash(&self) -> Vec<String> {
        let paths = self.everything().into_iter();
        let files =
            paths.filter(|(path, content)| path.starts_with(".Trash/") && content.is_some());
        files.map(|(path, _)| path[7..].to_owned()).collect()
    }

    fn left(&self) -> Vec<String> {
        let folder = ".lmstudio/models/";
        let paths = self.everything().into_keys();
        let paths = paths.filter_map(|path| path.strip_prefix(folder).map(str::to_owned));
        paths.collect()
    }

    fn blob(&self, kind: &str, digit: char, content: &[u8]) -> String {
        let hash = digit.to_string().repeat(64);
        let path = format!("blobs/sha256-{hash}");
        write(&self.paths.ollama_models.join(path), content);
        let size = content.len();
        format!(
            r#"{{"mediaType": "application/vnd.ollama.image.{kind}", "digest": "sha256:{hash}",
                "size": {size}}}"#
        )
    }

    fn manifest(&self, name: &str, layers: &[&str]) {
        let config = self.blob("config", 'c', br#"{"model_format": "gguf"}"#);
        let path = self.paths.ollama_models.join(LIBRARY).join(name);
        let layers = layers.join(",");
        write(
            &path,
            format!(r#"{{"config": {config}, "layers": [{layers}]}}"#),
        );
    }

    /// `one:x` and `two:x` with the same weights, and `own:x` with others
    fn with_ollama() -> Self {
        let desk = Self::new();
        let weights = GgufBuilder::model("test").build();
        let shared = desk.blob("model", 'a', &weights);
        let own = desk.blob("model", 'b', &[&weights[..], b"more"].concat());
        let text = desk.blob("license", '1', b"text");
        desk.manifest("one/x", &[&shared]);
        desk.manifest("two/x", &[&shared, &text]);
        desk.manifest("own/x", &[&own]);
        desk
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        // Whatever a test does, no Ollama of the app is left.
        assert!(std::thread::panicking() || !self.ollama.is_running());
    }
}

/// Nothing here may ever reach the files of whoever runs the tests.
fn assert_not_real(paths: &Paths) {
    crate::zsh_sync::tests::assert_not_real_folders(paths);
}

fn write(path: &Path, content: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Like macOS: if the name is taken, the new one gets another.
fn move_into(folder: &Path, path: &Path) -> io::Result<PathBuf> {
    assert!(
        path.starts_with(folder.parent().unwrap()),
        "{}",
        path.display()
    );
    fs::create_dir_all(folder)?;
    let name = path.file_name().unwrap().to_str().unwrap();
    let names = (1..).map(|number| match number {
        1 => name.to_owned(),
        _ => format!("{name} {number}"),
    });
    let mut places = names.map(|name| folder.join(name));
    let place = places.find(|place| !place.exists()).unwrap();
    fs::rename(path, &place)?;
    Ok(place)
}

fn list(root: &Path, folder: &Path, found: &mut Files) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let kind = fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_dir() {
            found.insert(name, None);
            list(root, &path, found);
        } else if kind.is_symlink() {
            let target = fs::read_link(&path).unwrap();
            found.insert(name, Some(target.to_str().unwrap().into()));
        } else {
            found.insert(name, Some(fs::read(&path).unwrap()));
        }
    }
}

/// Says what is different, and not everything that is there.
fn assert_same(now: &Files, before: &Files) {
    let paths = now.keys().chain(before.keys());
    let text = |files: &Files, path| {
        let content = files.get(path).cloned();
        content.map(|content| content.map(|content| String::from_utf8_lossy(&content).into_owned()))
    };
    let different = paths.filter(|path| now.get(*path) != before.get(*path));
    let different = different.map(|path| (path, text(now, path), text(before, path)));
    let different: Vec<_> = different.collect();
    assert!(different.is_empty(), "now and before: {different:#?}");
}

fn long_ago(path: &Path) {
    let time = SystemTime::now() - Duration::from_secs(11 * 60);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_times(FileTimes::new().set_modified(time)).unwrap();
}

fn files(plan: &Plan) -> Vec<&str> {
    let names = plan.files.iter().map(|file| file.path.file_name().unwrap());
    names.map(|name| name.to_str().unwrap()).collect()
}

#[test]
fn a_model_with_two_entries_goes_and_comes_back() {
    let desk = Desk::with_list();
    desk.select("b-fast");
    let before = desk.outside_trash();
    let plan = desk.plan("b");
    assert_eq!(plan.obstacles, []);
    assert_eq!(files(&plan), ["b-Q4_K_M.gguf"]);
    let keys: Vec<&str> = plan
        .entries
        .iter()
        .map(|entry| entry.key.as_str())
        .collect();
    assert_eq!(keys, ["b", "b-fast"]);
    assert!(!plan.is_final());
    // A plan changes nothing.
    assert_same(&desk.outside_trash(), &before);

    let removed = desk.remove_plan(&plan);
    assert_eq!(removed.space, Space::InTrash(plan.size_bytes()));
    assert_eq!(removed.terminal, Some(Terminal::Written));
    assert_eq!(desk.in_trash(), ["b-Q4_K_M.gguf"]);
    assert_eq!(desk.names(), ["a", "c"]);
    assert_eq!(desk.keys(), ["a", "c"]);
    // The last used model was this one.
    assert_eq!(desk.selected(), "a");
    let zsh = fs::read_to_string(desk.paths.zsh_list()).unwrap();
    assert!(
        zsh.contains("c-Q4_K_M") && !zsh.contains("b-Q4_K_M"),
        "{zsh}"
    );
    let text = fs::read_to_string(desk.paths.models_file()).unwrap();
    assert!(
        text.contains("# for c\n") && !text.contains("# for b\n"),
        "{text}"
    );

    let undo = removed.undo.unwrap();
    let places: Vec<&Path> = undo.places().collect();
    assert_eq!(places, [desk.paths.home.join(".Trash/b-Q4_K_M.gguf")]);
    let undone = desk.remover.undo(&undo).unwrap();
    assert_eq!(undone.terminal, Some(Terminal::Written));
    // Byte for byte, also the comments of the user
    assert_same(&desk.outside_trash(), &before);
    assert_eq!(desk.in_trash(), [""; 0]);

    // Once more, as often as wanted
    let undo = desk.remove("b").undo.unwrap();
    desk.remover.undo(&undo).unwrap();
    assert_same(&desk.outside_trash(), &before);
}

#[test]
fn a_folder_goes_as_a_whole_if_everything_in_it_belongs_to_the_model() {
    let desk = Desk::with_list();
    desk.mlx("maker/M-MLX")
        .write("maker/M-MLX/README.md", "about M")
        .write("maker/M-MLX/.DS_Store", "finder")
        .write("maker/M-MLX/deep/notes.txt", "notes")
        .mlx("alone/N-MLX-4bit")
        .write("alone/.DS_Store", "seen");
    fs::create_dir(desk.path("maker/M-MLX/empty")).unwrap();
    let before = desk.outside_trash();

    let plan = desk.plan("M-MLX");
    // The Finder writes its file whenever it wants to.
    assert_eq!(plan.files.len(), 5);
    let removed = desk.remove_plan(&plan);
    assert!(!desk.path("maker/M-MLX").exists());
    assert_eq!(removed.undo.as_ref().unwrap().places().count(), 1);
    assert!(desk.paths.home.join(".Trash/M-MLX/empty").is_dir());
    assert_eq!(removed.terminal, None);

    // The folder of the publisher goes too if nothing is left in it, but never into the Trash.
    let other = desk.remove("N-MLX-4bit");
    assert!(!desk.path("alone").exists());
    assert!(desk.paths.home.join(".Trash/N-MLX-4bit").is_dir());
    assert!(!desk.paths.home.join(".Trash/alone").exists());
    assert_eq!(desk.names(), ["a", "b", "c"]);

    desk.remover.undo(&other.undo.unwrap()).unwrap();
    desk.remover.undo(&removed.undo.unwrap()).unwrap();
    assert_same(&desk.outside_trash(), &before);
}

#[test]
fn the_model_folder_itself_always_stays() {
    let desk = Desk::new();
    // Not in the usual folders
    desk.gguf("loose.gguf").gguf("maker/single.gguf");
    let before = desk.outside_trash();
    let one = desk.remove("single");
    let other = desk.remove("loose");
    assert_eq!(desk.left(), [""; 0]);
    assert!(desk.paths.lmstudio_models.is_dir());
    assert_eq!(desk.in_trash(), ["loose.gguf", "single.gguf"]);
    for removed in [one, other] {
        desk.remover.undo(&removed.undo.unwrap()).unwrap();
    }
    assert_same(&desk.outside_trash(), &before);
}

#[test]
fn all_parts_and_only_its_own_helpers_go() {
    let desk = Desk::new();
    for part in 1..=3 {
        desk.gguf(&format!(
            "maker/big-GGUF/big-Q4_K_M-0000{part}-of-00003.gguf"
        ));
    }
    // Both use the projector. The first one owns it.
    desk.gguf("maker/two-GGUF/two-Q4_K_M.gguf")
        .gguf("maker/two-GGUF/two-Q8_0.gguf")
        .gguf("maker/two-GGUF/mmproj-two-f16.gguf")
        .write("maker/two-GGUF/README.md", "about both")
        .write("maker/two-GGUF/original.bin", "belongs to nobody");
    let before = desk.outside_trash();

    let big = desk.remove("big");
    assert_eq!(big.plan.files.len(), 3);
    assert!(!desk.path("maker/big-GGUF").exists());

    let scan = desk.scan();
    let first = scan
        .models
        .iter()
        .find(|model| model.name == "two")
        .unwrap();
    assert_eq!(first.quantization.as_deref(), Some("Q4_K_M"));
    let first = desk.remover.plan(&Target::Model(first.id.clone())).unwrap();
    assert_eq!(files(&first), ["two-Q4_K_M.gguf"]);
    let stays: Vec<_> = first.stays.iter().map(|file| &file.needed_by).collect();
    assert_eq!(stays, [&["two Q8_0"], &["two Q8_0"]]);
    let first = desk.remove_plan(&first);
    let left = [
        "maker",
        "maker/two-GGUF",
        "maker/two-GGUF/README.md",
        "maker/two-GGUF/mmproj-two-f16.gguf",
        "maker/two-GGUF/original.bin",
        "maker/two-GGUF/two-Q8_0.gguf",
    ];
    assert_eq!(desk.left(), left);

    // Now they are only needed by the second one. The unknown file is not.
    assert_every_file_once(&desk.scan(), &desk.paths.lmstudio_models);
    let second = desk.remove("two");
    assert_eq!(second.plan.files.len(), 3);
    assert_eq!(second.plan.stays, []);
    let left = ["maker", "maker/two-GGUF", "maker/two-GGUF/original.bin"];
    assert_eq!(desk.left(), left);

    for removed in [second, first, big] {
        desk.remover.undo(&removed.undo.unwrap()).unwrap();
    }
    assert_same(&desk.outside_trash(), &before);
}

#[test]
fn files_that_belong_to_no_model() {
    let desk = Desk::new();
    desk.gguf("maker/two-GGUF/two-Q4_K_M.gguf")
        .write("maker/two-GGUF/original.bin", "belongs to nobody")
        .write("old/weights/pytorch_model-1.bin", "one")
        .write("old/weights/pytorch_model-2.bin", "two!");
    let before = desk.outside_trash();
    let target = |paths: &[&str]| Target::Files(paths.iter().map(|path| desk.path(path)).collect());

    let plan = desk.remover.plan(&target(&["maker/two-GGUF/original.bin"]));
    let plan = plan.unwrap();
    assert_eq!(
        (plan.name.as_str(), plan.size_bytes()),
        ("original.bin", 17)
    );
    let one = desk.remove_plan(&plan);
    assert_eq!(desk.names(), ["two"]);

    let both = target(&[
        "old/weights/pytorch_model-1.bin",
        "old/weights/pytorch_model-2.bin",
    ]);
    let plan = desk.remover.plan(&both).unwrap();
    assert_eq!((plan.name.as_str(), plan.size_bytes()), ("weights", 7));
    let two = desk.remove_plan(&plan);
    assert!(!desk.path("old").exists());
    assert_eq!(desk.scan().unassigned, []);
    // There is nothing to delete any more.
    assert_eq!(desk.remover.plan(&both), None);
    let again = desk.remover.remove(&plan, &Cancel::default());
    assert_eq!(again, Ok(Outcome::Changed(None)));

    for removed in [two, one] {
        desk.remover.undo(&removed.undo.unwrap()).unwrap();
    }
    assert_same(&desk.outside_trash(), &before);

    // A file of a model is not one of them, and neither is anything elsewhere.
    assert_eq!(
        desk.remover
            .plan(&target(&["maker/two-GGUF/two-Q4_K_M.gguf"])),
        None
    );
    let outside = desk.paths.models_file();
    write(&outside, "version = 1\n");
    assert_eq!(desk.remover.plan(&Target::Files(vec![outside])), None);
    assert_eq!(desk.remover.plan(&Target::Files(Vec::new())), None);
}

#[test]
fn the_default_model_stays() {
    let desk = Desk::with_list();
    let default = |key: &str, is_only| Obstacle::Default {
        key: key.to_owned(),
        is_only,
    };
    assert_eq!(desk.obstacles("a"), [default("a", false)]);
    // With another default, it can go.
    let edit = Edit::MakeDefault("b-fast".to_owned());
    desk.remover.control.edit(&edit).unwrap();
    assert_eq!(desk.obstacles("a"), []);
    assert_eq!(desk.obstacles("b"), [default("b-fast", false)]);

    desk.list("a", &[("a", "maker/a-GGUF/a-Q4_K_M.gguf")]);
    assert_eq!(desk.obstacles("a"), [default("a", true)]);
}

#[test]
fn a_model_in_any_splash_stays() {
    let desk = Desk::with_list();
    desk.change_entry("b-fast", |entry| {
        let file = desk.path("maker/b-GGUF/b-Q4_K_M.gguf");
        entry.runner = Runner::Splash { file };
    });
    // The entry goes with the file that it starts.
    let keys: Vec<String> = (desk.plan("b").entries.iter())
        .map(|entry| entry.key.clone())
        .collect();
    assert_eq!(keys, ["b", "b-fast"]);
    assert_eq!(desk.obstacles("b"), []);

    let paths = &desk.paths;
    let fake = FakeSplash::install(&paths.home, &paths.splash_runtime(), &paths.splash_log());
    // It has just started and does not say what it uses.
    let running = fake.foreign(fake.port);
    for name in ["b", "c"] {
        let unclear = Obstacle::Unclear(Holder::Splash);
        assert_eq!(desk.obstacles(name), [unclear]);
    }
    drop(running);
    assert_eq!(desk.obstacles("b"), []);

    // Whatever its name is, and on whatever port: the file counts.
    let file = desk.path("maker/b-GGUF/b-Q4_K_M.gguf");
    let link = desk.path("maker/another-name.gguf");
    symlink(&file, &link).unwrap();
    for file in [&file, &link] {
        fake.world().set_files(&[file]);
        let running = fake.foreign_with(fake.port, "local/something");
        assert_eq!(desk.obstacles("b"), [Obstacle::Runs(Holder::Splash)]);
        assert_eq!(desk.obstacles("c"), []);
        // A second one that does not say it yet can have any of them.
        fake.world().set_files(&[]);
        let second = fake.foreign(free_port());
        assert_eq!(desk.obstacles("c"), [Obstacle::Unclear(Holder::Splash)]);
        drop(second);
        // The folder of the model stays, but it does not count any more.
        drop(running);
        assert_eq!(desk.obstacles("b"), []);
    }
}

#[test]
fn a_model_in_llama_server_stays() {
    let desk = Desk::with_list();
    let holder = Holder::LlamaServer;
    desk.launchd.outside(|world| {
        world.run = Run::Loads(0);
        world.llm_start("b-fast");
    });
    assert_eq!(desk.obstacles("b"), [Obstacle::Runs(holder)]);
    assert_eq!(desk.obstacles("c"), []);
    // The file counts, not the key: the entry can have another file since the start.
    desk.change_entry("b-fast", |entry| {
        let file = desk.path("maker/b-GGUF/c-Q4_K_M.gguf");
        entry.runner = Runner::LlamaCpp { file };
    });
    assert_eq!(desk.obstacles("b"), [Obstacle::Runs(holder)]);

    // Without the file, only the entry can tell it, and without an entry nobody can.
    desk.launchd.outside(|world| {
        world.files.clear();
        world.llm_start("c");
    });
    assert_eq!(desk.obstacles("c"), [Obstacle::Runs(holder)]);
    assert_eq!(desk.obstacles("b"), []);
    desk.launchd.outside(|world| {
        world.aliases.insert("unknown".into(), "unknown".into());
        world.llm_start("unknown");
    });
    assert_eq!(desk.obstacles("b"), [Obstacle::Unclear(holder)]);

    desk.launchd.outside(|world| {
        world.run = Run::Never;
        world.llm_start("b");
    });
    assert_eq!(desk.obstacles("b"), [Obstacle::Loads(holder)]);
    assert_eq!(desk.obstacles("c"), []);

    // After a crash, launchd starts it again.
    desk.launchd.outside(|world| {
        world.run = Run::Loads(0);
        world.llm_start("b");
        world.llm_stop();
        world.wait_status = 6;
    });
    assert_eq!(desk.obstacles("b"), [Obstacle::Loads(holder)]);

    desk.launchd.outside(|world| world.wait_status = 0);
    assert_eq!(desk.obstacles("b"), []);
    // Another program on the port could have any file.
    let other = desk.launchd.other_program();
    assert_eq!(desk.obstacles("b"), [Obstacle::Unclear(holder)]);
    drop(other);
    // Without a LaunchAgent, there is no server.
    fs::remove_dir_all(&desk.paths.launch_agents).unwrap();
    assert_eq!(desk.obstacles("b"), []);
}

/// A model as LM Studio describes it
fn in_studio(desk: &Desk, name: &str, key: &str, format: &'static str) -> FakeModel {
    let models = desk.scan().models;
    let model = models.iter().find(|model| model.name == name).unwrap();
    FakeModel {
        publisher: "Maker".to_owned(),
        size_bytes: model.size_bytes,
        ..FakeModel::new(key, format, model.location().unwrap().to_str().unwrap())
    }
}

#[test]
fn a_model_in_lm_studio_stays() {
    let desk = Desk::with_list();
    desk.mlx("maker/M-MLX")
        .write("maker/M-MLX/README.md", "makes the size different");
    let holder = Holder::LmStudio;
    let models = [
        in_studio(&desk, "M-MLX", "m-mlx", "mlx"),
        in_studio(&desk, "a", "a-gguf", "gguf"),
    ];
    desk.studio.world().models = models.into();
    assert_eq!(desk.obstacles("M-MLX"), []);
    desk.studio.world().load("m-mlx", "anything", None);
    assert_eq!(desk.obstacles("M-MLX"), [Obstacle::Runs(holder)]);
    assert_eq!(desk.obstacles("b"), []);

    // LM Studio names no file. If it is none of the known models, it could be any of this publisher.
    desk.studio.outside(|world| {
        world.models[0].size_bytes += 1;
        world.models[0].path = "elsewhere".to_owned();
    });
    assert_eq!(desk.obstacles("b"), [Obstacle::Unclear(holder)]);
    desk.studio.world().models[0].publisher = "somebody".to_owned();
    assert_eq!(desk.obstacles("b"), []);

    // Something that is no answer
    desk.studio.world().answer = Some((401, String::new()));
    assert_eq!(desk.obstacles("b"), [Obstacle::Unclear(holder)]);
    desk.studio.world().answer = None;
    // Without its server, only LM Studio itself knows what is loaded.
    desk.studio.outside(|world| world.runs = false);
    assert_eq!(desk.obstacles("b"), []);
    let home = desk.paths.home.clone();
    for (program, is_unclear) in [
        (
            "/Applications/LM Studio.app/Contents/MacOS/LM Studio".into(),
            true,
        ),
        (home.join(".lmstudio/llmster/llmster"), true),
        (home.join(".lmstudio/bin/lms"), false),
        ("/Applications/Other.app/Contents/MacOS/Other".into(), false),
    ] {
        *desk.programs.lock().unwrap() = vec![program];
        let expected = is_unclear.then_some(Obstacle::Unclear(holder));
        assert_eq!(desk.obstacles("b"), Vec::from_iter(expected));
    }
}

#[test]
fn a_cancelled_load_in_lm_studio_may_still_come() {
    let desk = Desk::with_list();
    desk.mlx("maker/M-MLX").mlx("maker/N-MLX");
    let models = ["M-MLX", "N-MLX"].map(|name| in_studio(&desk, name, name, "mlx"));
    desk.studio.outside(|world| {
        world.models = models.into();
        world.load = Load::Never;
        world.cancelled = Cancelled::GoesOn(1_000);
    });
    // The names come from LM Studio.
    let entries = ["M-MLX", "N-MLX"].map(|key| Entry::for_lm_studio(key, 4096, &[]));
    for entry in &entries {
        Registry::remember(&desk.paths, entry).unwrap();
    }
    assert_eq!(desk.plan("M-MLX").entries, entries[..1]);

    let (control, cancel) = (desk.remover.control.clone(), Cancel::default());
    std::thread::scope(|scope| {
        let load = scope.spawn(|| control.start(&entries[0], &[], &cancel, &|_| {}));
        while !desk
            .studio
            .world()
            .calls
            .iter()
            .any(|call| call.starts_with("load"))
        {
            std::thread::sleep(POLL);
        }
        cancel.cancel();
        load.join().unwrap().unwrap();
    });
    assert_eq!(
        desk.plan("M-MLX").obstacles,
        [Obstacle::Loads(Holder::LmStudio)]
    );
    assert_eq!(desk.plan("N-MLX").obstacles, []);
}

#[test]
fn nothing_goes_during_a_test_or_a_start() {
    let desk = Desk::with_list();
    let trial = desk.remover.control.lock_trial().unwrap();
    assert_eq!(desk.obstacles("b"), [Obstacle::Test]);
    drop(trial);
    let start = crate::control::lock(&desk.paths).unwrap();
    assert_eq!(desk.obstacles("b"), [Obstacle::Busy]);
    drop(start);
    assert_eq!(desk.obstacles("b"), []);
}

#[test]
fn files_of_a_download_stay() {
    let desk = Desk::with_list();
    let partial = desk.path("maker/d-GGUF/downloading_d-Q4_K_M.gguf.part");
    write(&partial, "half");
    assert_eq!(desk.obstacles("d"), [Obstacle::StillLoading]);
    long_ago(&partial);
    assert_eq!(desk.obstacles("d"), []);

    // An incomplete model may be loaded by a program that uses the names from the start.
    desk.gguf("maker/e-GGUF/e-Q4_K_M-00001-of-00002.gguf");
    let part = desk.path("maker/e-GGUF/e-Q4_K_M-00001-of-00002.gguf");
    assert_eq!(desk.obstacles("e"), [Obstacle::StillLoading]);
    long_ago(&part);
    assert_eq!(desk.obstacles("e"), []);

    // The app has a list of its own downloads.
    let list = |stage: &str| {
        format!(
            "version = 1\n[[downloads]]\nid = 1\nrepo = \"Maker/D-GGUF\"\nsha = \"{}\"\n\
             format = \"gguf\"\nname = \"d\"\nstage = \"{stage}\"\nblock_bytes = 1000\n\
             folders = [\"Maker/D-GGUF\"]\n[[downloads.files]]\npath = \"d-Q8_0.gguf\"\nsize = 5000\n\
             sha256 = \"{}\"\n",
            "a".repeat(40),
            "b".repeat(64),
        )
    };
    let own = desk.path("maker/d-GGUF/d-Q8_0.gguf.part");
    write(&own, "half");
    long_ago(&own);
    fs::write(desk.paths.downloads_file(), list("begun")).unwrap();
    let models = desk.scan().models;
    let own = models
        .iter()
        .find(|model| model.id.contains("Q8_0"))
        .unwrap();
    let own = Target::Model(own.id.clone());
    let obstacles = || desk.remover.plan(&own).unwrap().obstacles;
    assert_eq!(obstacles(), [Obstacle::Download]);
    // The other file of the same folder may go, but not the folder.
    let other = models
        .iter()
        .find(|model| model.id.contains("d-Q4_K_M"))
        .unwrap();
    let other = desk.remover.plan(&Target::Model(other.id.clone())).unwrap();
    let removed = desk.remove_plan(&other);
    assert!(desk.path("maker/d-GGUF/d-Q8_0.gguf.part").exists());
    desk.remover.undo(&removed.undo.unwrap()).unwrap();

    fs::write(desk.paths.downloads_file(), list("done")).unwrap();
    assert_eq!(obstacles(), []);
    // Nobody can say whose it is.
    fs::write(desk.paths.downloads_file(), "version = 7\n").unwrap();
    assert_eq!(obstacles(), [Obstacle::Download]);
    assert_eq!(desk.obstacles("b"), []);
}

#[test]
fn a_folder_of_a_download_stays() {
    let desk = Desk::new();
    desk.gguf("maker/d-GGUF/d-Q4_K_M.gguf");
    let list = format!(
        "version = 1\n[[downloads]]\nid = 1\nrepo = \"maker/D-GGUF\"\nsha = \"{}\"\n\
         format = \"gguf\"\nname = \"d\"\nstage = \"begun\"\nblock_bytes = 1000\n\
         folders = [\"maker/D-GGUF\"]\n[[downloads.files]]\npath = \"d-Q8_0.gguf\"\nsize = 5000\n\
         sha256 = \"{}\"\n",
        "a".repeat(40),
        "b".repeat(64),
    );
    fs::write(desk.paths.downloads_file(), list).unwrap();
    desk.remove("d");
    // The download has not begun with its first file yet, but it has created the folder.
    assert_eq!(desk.left(), ["maker", "maker/d-GGUF"]);
}

#[test]
fn a_file_in_the_flags_of_another_entry_stays() {
    let desk = Desk::with_list();
    desk.gguf("maker/b-GGUF/mtp-b.gguf");
    let draft = desk.path("maker/b-GGUF/mtp-b.gguf");
    assert_eq!(files(&desk.plan("b")), ["b-Q4_K_M.gguf", "mtp-b.gguf"]);
    let named = |key: &str| Obstacle::NamedBy {
        key: key.to_owned(),
        file: draft.clone(),
    };
    let path = draft.to_str().unwrap();
    for flags in [
        vec!["-md".to_owned(), path.to_owned()],
        vec![format!("--mmproj={path}")],
        vec!["--lora".to_owned(), format!("/other.gguf,{path}")],
        vec!["--lora-scaled".to_owned(), format!("{path}:0.5")],
        // The disk ignores the case.
        vec!["--unknown".to_owned(), path.replace("mtp-b", "MTP-B")],
    ] {
        desk.change_entry("c", |entry| entry.extra_flags = flags.clone());
        assert_eq!(desk.obstacles("b"), [named("c")], "{flags:?}");
    }
    // Over a link
    let link = desk.paths.home.join("link.gguf");
    symlink(&draft, &link).unwrap();
    let flag = link.to_str().unwrap().to_owned();
    desk.change_entry("c", |entry| {
        entry.extra_flags = vec!["-md".to_owned(), flag]
    });
    assert_eq!(desk.obstacles("b"), [named("c")]);

    desk.change_entry("c", |entry| entry.extra_flags.clear());
    // Its own entries go with it, so their flags do not count.
    desk.change_entry("b", |entry| {
        entry.extra_flags = vec!["-md".to_owned(), path.to_owned()];
    });
    assert_eq!(desk.obstacles("b"), []);
    // Another entry that starts the draft model itself
    desk.change_entry("c", |entry| {
        entry.runner = Runner::LlamaCpp {
            file: draft.clone(),
        };
    });
    assert_eq!(desk.obstacles("b"), [named("c")]);
}

#[test]
fn without_a_readable_list_nothing_goes() {
    let desk = Desk::with_list();
    fs::write(desk.paths.models_file(), "version = 1\nmodels = 5\n").unwrap();
    assert!(matches!(&desk.obstacles("b")[..], [Obstacle::NoList(_)]));
    // The list of the terminal commands was never read.
    fs::remove_file(desk.paths.models_file()).unwrap();
    assert!(matches!(&desk.obstacles("b")[..], [Obstacle::NoList(_)]));
    fs::remove_file(desk.paths.zsh_list()).unwrap();
    assert_eq!(desk.obstacles("b"), []);
}

#[test]
fn a_changed_plan_needs_a_new_answer() {
    let desk = Desk::with_list();
    let agreed = desk.plan("b");
    let changed = |change: &dyn Fn()| {
        change();
        let before = desk.everything();
        let outcome = desk.remover.remove(&agreed, &Cancel::default());
        assert_same(&desk.everything(), &before);
        let Ok(Outcome::Changed(new)) = outcome else {
            panic!("{outcome:?}");
        };
        new
    };
    // Another file, another size, another entry, another value of an entry
    let new = changed(&|| {
        desk.gguf("maker/b-GGUF/mtp-b.gguf");
    });
    let new = new.unwrap();
    assert_eq!(files(&new), ["b-Q4_K_M.gguf", "mtp-b.gguf"]);
    fs::remove_file(desk.path("maker/b-GGUF/mtp-b.gguf")).unwrap();
    let file = desk.path("maker/b-GGUF/b-Q4_K_M.gguf");
    let content = fs::read(&file).unwrap();
    let new = changed(&|| fs::write(&file, [&content[..], b"!"].concat()).unwrap()).unwrap();
    assert_eq!(new.size_bytes(), agreed.size_bytes() + 1);
    fs::write(&file, &content).unwrap();
    let new = changed(&|| desk.change_entry("b", |entry| entry.context = 1)).unwrap();
    assert_eq!(new.entries[0].context, 1);
    desk.change_entry("b", |entry| entry.context = 65_536);
    // Another model needs it now.
    let new = changed(&|| {
        let flags = vec!["-md".to_owned(), file.to_str().unwrap().to_owned()];
        desk.change_entry("c", |entry| entry.extra_flags = flags);
    });
    assert_eq!(new.unwrap().obstacles.len(), 1);
    desk.change_entry("c", |entry| entry.extra_flags.clear());
    // What the Finder does is no change.
    desk.write("maker/b-GGUF/.DS_Store", "seen");
    let agreed_again = desk.plan("b");
    assert_eq!(agreed_again, agreed);

    assert_eq!(changed(&|| fs::remove_file(&file).unwrap()), None);
    fs::write(&file, &content).unwrap();
    let cancel = Cancel::default();
    cancel.cancel();
    assert_eq!(
        desk.remover.remove(&agreed, &cancel),
        Ok(Outcome::Cancelled)
    );
    desk.remove_plan(&agreed);
}

#[test]
fn a_failure_in_the_middle_puts_everything_back() {
    let desk = Desk::with_list();
    // Three files, but not the whole folder
    desk.gguf("maker/b-GGUF/mtp-b.gguf")
        .gguf("maker/b-GGUF/mmproj-b-f16.gguf");
    let before = desk.outside_trash();
    for room in 0..3 {
        desk.room.store(room, Ordering::Relaxed);
        let failure = desk.try_to_remove("b").unwrap_err();
        assert_eq!(failure.why, Why::Trash("no room in the Trash".to_owned()));
        assert_eq!(failure.stuck, [""; 0].map(PathBuf::from));
        assert_same(&desk.outside_trash(), &before);
        assert_eq!(desk.in_trash(), [""; 0]);
    }
    desk.room.store(usize::MAX, Ordering::Relaxed);

    // Everything is in the Trash, but the list cannot be written.
    full_disk_for(Some("models.toml"));
    let failure = desk.try_to_remove("b").unwrap_err();
    full_disk_for(None);
    assert!(matches!(failure.why, Why::List(_)), "{failure:?}");
    assert_same(&desk.outside_trash(), &before);
    assert_eq!(desk.in_trash(), [""; 0]);

    // The same with a whole folder, which had to be created again
    desk.gguf("other/f-GGUF/f-Q4_K_M.gguf")
        .write("other/.DS_Store", "seen");
    let entry = Entry::for_llama_cpp(&desk.path("other/f-GGUF/f-Q4_K_M.gguf"), "f", 1, &[]);
    Registry::remember(&desk.paths, &entry).unwrap();
    let before = desk.outside_trash();
    full_disk_for(Some("models.toml"));
    desk.try_to_remove("f").unwrap_err();
    full_disk_for(None);
    assert_same(&desk.outside_trash(), &before);
}

#[test]
fn files_that_cannot_come_back_are_named() {
    let desk = Desk::with_list();
    desk.gguf("maker/b-GGUF/mtp-b.gguf");
    desk.room.store(1, Ordering::Relaxed);
    let place = desk.path("maker/b-GGUF/b-Q4_K_M.gguf");
    // The first file is in the Trash when somebody puts another one there.
    let trash = desk.remover.trash.clone();
    let count = Arc::new(AtomicUsize::new(0));
    let mut remover = desk.remover.clone();
    remover.trash = Trash::new({
        let place = place.clone();
        move |path| {
            if count.fetch_add(1, Ordering::Relaxed) == 1 {
                fs::write(&place, "new").unwrap();
            }
            trash.take(path)
        }
    });
    let failure = remover
        .remove(&desk.plan("b"), &Cancel::default())
        .unwrap_err();
    assert_eq!(
        failure.stuck,
        [desk.paths.home.join(".Trash/b-Q4_K_M.gguf")]
    );
    // Nothing was replaced.
    assert_eq!(fs::read(&place).unwrap(), b"new");
    assert_eq!(desk.in_trash(), ["b-Q4_K_M.gguf"]);
}

#[test]
fn no_link_is_followed() {
    let desk = Desk::with_list();
    let precious = desk.paths.home.join("Documents/precious.gguf");
    write(&precious, GgufBuilder::model("test").build());
    let folder = precious.parent().unwrap();
    // In the folder of a model: the folder stays, and so does the link.
    symlink(&precious, desk.path("maker/a-GGUF/link.gguf")).unwrap();
    let edit = Edit::MakeDefault("c".to_owned());
    desk.remover.control.edit(&edit).unwrap();
    let removed = desk.remove("a");
    assert_eq!(removed.plan.files.len(), 2);
    assert!(desk.path("maker/a-GGUF/link.gguf").is_symlink());
    assert_eq!(desk.in_trash(), ["README.md", "a-Q4_K_M.gguf"]);

    // In the middle of the path: exchanged after the plan was made
    let plan = desk.plan("b");
    let (real, elsewhere) = (desk.path("maker"), folder.join("maker"));
    fs::rename(&real, &elsewhere).unwrap();
    symlink(&elsewhere, &real).unwrap();
    assert_eq!(desk.remover.plan(&plan.target), None);
    let root = files::open(&desk.paths).unwrap();
    let taken = files::take(&root, &desk.remover.trash, &plan, &Default::default());
    assert_eq!(
        taken.unwrap_err().why,
        Why::SymbolicLink(real.join("b-GGUF"))
    );
    // In place of the file
    fs::remove_file(&real).unwrap();
    fs::rename(&elsewhere, &real).unwrap();
    let file = desk.path("maker/b-GGUF/b-Q4_K_M.gguf");
    fs::remove_file(&file).unwrap();
    symlink(&precious, &file).unwrap();
    let taken = files::take(&root, &desk.remover.trash, &plan, &Default::default());
    assert_eq!(taken.unwrap_err().why, Why::SymbolicLink(file));
    assert!(precious.is_file());
}

#[test]
fn a_file_that_is_exchanged_at_the_last_moment_comes_back() {
    let desk = Desk::with_list();
    let plan = desk.plan("b");
    let file = desk.path("maker/b-GGUF/b-Q4_K_M.gguf");
    *desk.meanwhile.lock().unwrap() = Some(Box::new({
        let file = file.clone();
        move || {
            // Both exist at once, so they cannot have the same number.
            fs::write(file.with_extension("new"), "something else").unwrap();
            fs::rename(file.with_extension("new"), &file).unwrap();
        }
    }));
    let failure = desk.remover.remove(&plan, &Cancel::default()).unwrap_err();
    assert!(matches!(failure.why, Why::System(_)), "{failure:?}");
    assert_eq!(fs::read(&file).unwrap(), b"something else");
    assert_eq!(desk.in_trash(), [""; 0]);
}

/// The model folder can be on another disk, and then there is a link to it.
#[test]
fn the_model_folder_itself_may_be_a_link() {
    let desk = Desk::new();
    let disk = desk.paths.home.join("disk");
    fs::remove_dir(&desk.paths.lmstudio_models).unwrap();
    fs::create_dir(&disk).unwrap();
    symlink(&disk, &desk.paths.lmstudio_models).unwrap();
    desk.gguf("maker/a-GGUF/a-Q4_K_M.gguf");
    let before = desk.outside_trash();
    let removed = desk.remove("a");
    assert_eq!(desk.in_trash(), ["a-GGUF/a-Q4_K_M.gguf"]);
    assert_eq!(fs::read_dir(&disk).unwrap().count(), 0);
    desk.remover.undo(&removed.undo.unwrap()).unwrap();
    assert_same(&desk.outside_trash(), &before);
}

#[test]
fn an_undo_that_is_not_possible_changes_nothing() {
    let desk = Desk::with_list();
    desk.gguf("maker/b-GGUF/mtp-b.gguf");
    let undo = desk.remove("b").undo.unwrap();
    let fails = |expected: UndoError| {
        let before = desk.everything();
        assert_eq!(desk.remover.undo(&undo), Err(expected));
        assert_same(&desk.everything(), &before);
    };
    let places: Vec<&Path> = undo.places().collect();
    let [first, second] = places[..] else {
        panic!("{places:?}");
    };

    // Something is there again.
    let taken = desk.path("maker/b-GGUF/mtp-b.gguf");
    fs::write(&taken, "new").unwrap();
    fails(UndoError::Taken(taken.clone()));
    fs::remove_file(&taken).unwrap();
    // The key has another meaning now.
    let entry = Entry::for_llama_cpp(&desk.path("maker/b-GGUF/c-Q4_K_M.gguf"), "b", 1, &[]);
    Registry::remember(&desk.paths, &entry).unwrap();
    assert_eq!(desk.keys(), ["a", "c"]);
    let edit = Edit::Add {
        entry,
        is_default: false,
    };
    desk.remover.control.edit(&edit).unwrap();
    fails(UndoError::KeyTaken("b".to_owned()));
    let entry = desk.registry().get("b").unwrap().clone();
    desk.remover.control.edit(&Edit::Remove(entry)).unwrap();
    // A start is running.
    let lock = crate::control::lock(&desk.paths).unwrap();
    fails(UndoError::Busy);
    drop(lock);
    // Somebody has taken one of two files out of the Trash, or has put another one there.
    let elsewhere = desk.paths.home.join("elsewhere.gguf");
    fs::rename(second, &elsewhere).unwrap();
    fails(UndoError::Gone);
    fs::write(second, "something else").unwrap();
    fails(UndoError::Gone);
    fs::rename(&elsewhere, second).unwrap();
    // As soon as nothing speaks against it, it works.
    desk.remover.undo(&undo).unwrap();
    assert_eq!(desk.keys(), ["a", "b", "c", "b-fast"]);

    let undo = desk.remove("b").undo.unwrap();
    fs::remove_dir_all(first.parent().unwrap()).unwrap();
    assert_eq!(desk.remover.undo(&undo), Err(UndoError::Gone));
    assert_eq!(desk.keys(), ["a", "c"]);
}

#[test]
fn an_undo_respects_what_has_changed_since() {
    let desk = Desk::with_list();
    desk.select("b");
    let undo = desk.remove("b").undo.unwrap();
    // The user goes on: another order, another value, another model, and no empty folders.
    desk.change_entry("c", |entry| entry.context = 1024);
    desk.remover
        .control
        .edit(&Edit::MoveUp("c".to_owned()))
        .unwrap();
    // The same key as before, but chosen by somebody
    std::thread::sleep(Duration::from_millis(5));
    desk.select("a");
    desk.remover.undo(&undo).unwrap();
    // `b` was behind `a`, and `b-fast` behind `c`.
    assert_eq!(desk.keys(), ["c", "b-fast", "a", "b"]);
    assert_eq!(desk.registry().get("c").unwrap().context, 1024);
    assert_eq!(desk.registry().get("b").unwrap().notes, "Note on b");
    assert_eq!(desk.selected(), "a");

    // The files are back, but the list cannot be written. A second try does the rest.
    let undo = desk.remove("b").undo.unwrap();
    full_disk_for(Some("models.toml"));
    let error = desk.remover.undo(&undo).unwrap_err();
    full_disk_for(None);
    assert!(matches!(error, UndoError::List(_)), "{error:?}");
    assert_eq!(desk.names(), ["a", "b", "c"]);
    assert_eq!(desk.keys(), ["c", "a"]);
    desk.remover.undo(&undo).unwrap();
    assert_eq!(desk.keys(), ["c", "b-fast", "a", "b"]);

    // A folder that somebody else has removed since
    let undo = desk.remove("b").undo.unwrap();
    let other = desk.path("maker/b-GGUF");
    fs::rename(&other, desk.paths.home.join("away")).unwrap();
    desk.remover.undo(&undo).unwrap();
    assert!(other.join("b-Q4_K_M.gguf").is_file());
}

#[test]
fn the_list_of_the_terminal_commands_may_belong_to_somebody_else() {
    let desk = Desk::with_list();
    let list = desk.paths.zsh_list();
    let own = format!("{}# mine\n", fs::read_to_string(&list).unwrap());
    fs::write(&list, &own).unwrap();
    let before = desk.outside_trash();
    let removed = desk.remove("b");
    assert_eq!(removed.terminal, Some(Terminal::NotOurs));
    assert_eq!(fs::read_to_string(&list).unwrap(), own);
    desk.remover.undo(&removed.undo.unwrap()).unwrap();
    assert_same(&desk.outside_trash(), &before);
}

#[test]
fn the_results_of_tests_stay() {
    let desk = Desk::with_list();
    write(&desk.paths.test_results(), "a result\n");
    desk.remove("b");
    assert_eq!(fs::read(desk.paths.test_results()).unwrap(), b"a result\n");
}

#[test]
fn an_ollama_that_runs_deletes_its_model() {
    let desk = Desk::with_ollama();
    let port = desk.studio.ollama_port;
    desk.ollama.runs(port, &desk.paths.ollama_models);
    desk.ollama.world().loaded = vec!["own:x".to_owned()];
    let holder = Holder::Ollama;
    assert_eq!(desk.obstacles("own:x"), [Obstacle::Runs(holder)]);
    // Something that is loaded, but not in the folder
    desk.ollama.world().loaded = vec!["other:x".to_owned()];
    assert_eq!(desk.obstacles("own:x"), [Obstacle::Unclear(holder)]);
    desk.ollama.world().loaded = Vec::new();

    let plan = desk.plan("own:x");
    assert!(plan.is_final());
    let removed = desk.remove_plan(&plan);
    assert_eq!(removed.space, Space::Freed(plan.size_bytes()));
    assert_eq!(removed.undo, None);
    assert_eq!(desk.names(), ["one:x", "two:x"]);

    // The shared file stays, so less is freed than the model has.
    let plan = desk.plan("one:x");
    let removed = desk.remove_plan(&plan);
    let manifest = plan.files.iter().find(|file| file.path.ends_with("one/x"));
    assert_eq!(removed.space, Space::Freed(manifest.unwrap().size_bytes));
    assert_eq!(desk.names(), ["two:x"]);
    // It belongs to somebody else, so it is never stopped.
    assert!(desk.ollama.is_running());
    assert_eq!(desk.ollama.world().starts, [""; 0]);
    assert_eq!(desk.in_trash(), [""; 0]);

    // With another folder, the same name can mean another model.
    let other = desk.paths.home.join("other");
    write(&other.join(LIBRARY).join("two/x"), "{}");
    desk.ollama.quits();
    desk.ollama.runs(port, &other);
    assert_eq!(desk.obstacles("two:x"), [Obstacle::UnknownToOllama]);
    desk.ollama.quits();
}

#[test]
fn without_ollama_the_app_starts_a_server_for_a_moment() {
    let desk = Desk::with_ollama();
    let removed = desk.remove("own:x");
    assert_eq!(removed.space, Space::Freed(removed.plan.size_bytes()));
    assert_eq!(desk.names(), ["one:x", "two:x"]);
    let world = desk.ollama.world();
    let [settings] = &world.starts[..] else {
        panic!("{:?}", world.starts);
    };
    let settings: Vec<&str> = settings.lines().collect();
    let [command, host, models, home, cloud, prune] = settings[..] else {
        panic!("{settings:?}");
    };
    assert_eq!(command, "serve");
    let port: u16 = host.strip_prefix("127.0.0.1:").unwrap().parse().unwrap();
    assert!(port != 11434 && port != desk.studio.ollama_port);
    assert_eq!(Path::new(models), desk.paths.ollama_models);
    assert_eq!(Path::new(home), desk.paths.home);
    assert_eq!([cloud, prune], ["cloud off: 1", "prune off: 1"]);
    // Only the deletion, and nothing that could load a model
    let paths: Vec<&str> = world
        .requests
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(paths.last(), Some(&"/api/delete"));
    assert!(
        paths[..paths.len() - 1]
            .iter()
            .all(|path| *path == "/api/version")
    );
    assert_eq!(world.ends, 1);
}

#[test]
fn the_own_server_ends_in_every_case() {
    let desk = Desk::with_ollama();
    let ends = |count| {
        let world = desk.ollama.world();
        assert_eq!((world.starts.len(), world.ends), (count, count));
        drop(world);
        assert!(!desk.ollama.is_running());
        assert_eq!(desk.names(), ["one:x", "own:x", "two:x"]);
    };
    let problem = || match desk.try_to_remove("own:x").unwrap_err().why {
        Why::Ollama(problem) => problem,
        other => panic!("{other:?}"),
    };
    desk.ollama.world().delete = Delete::Refuses("no");
    assert_eq!(problem(), OllamaProblem::Refused("no".to_owned()));
    ends(1);
    desk.ollama.world().delete = Delete::Lies;
    assert_eq!(problem(), OllamaProblem::StillThere);
    ends(2);

    // It never answers, and the user quits the app.
    desk.ollama.world().serve = Serve::Hangs;
    let (plan, cancel) = (desk.plan("own:x"), Cancel::default());
    let outcome = std::thread::scope(|scope| {
        let removal = scope.spawn(|| desk.remover.remove(&plan, &cancel));
        while desk.ollama.world().starts.len() < 3 {
            std::thread::sleep(POLL);
        }
        cancel.cancel();
        removal.join().unwrap()
    });
    assert_eq!(outcome, Ok(Outcome::Cancelled));
    ends(3);

    desk.ollama.world().serve = Serve::Fails("Error: no such thing");
    let failed = OllamaProblem::NotStarted("Error: no such thing\n".to_owned());
    assert_eq!(problem(), failed);
    fs::remove_file(&desk.paths.ollama).unwrap();
    assert_eq!(desk.obstacles("own:x"), [Obstacle::NoOllama]);
}

#[test]
fn an_ollama_that_nobody_can_ask_may_have_the_model() {
    let desk = Desk::with_ollama();
    // It uses another port, or it is just starting.
    let program = "/Applications/Ollama.app/Contents/MacOS/Ollama";
    *desk.programs.lock().unwrap() = vec![program.into()];
    assert_eq!(desk.obstacles("own:x"), [Obstacle::Unclear(Holder::Ollama)]);
    *desk.programs.lock().unwrap() = Vec::new();
    // It answers, but not to this question.
    desk.studio
        .outside(|world| world.ollama = Some("{}".to_owned()));
    assert_eq!(desk.obstacles("own:x"), [Obstacle::Unclear(Holder::Ollama)]);
    desk.studio.outside(|world| world.ollama = None);
    assert_eq!(desk.obstacles("own:x"), []);

    // Its own data that no model uses. The real one removes it at its next start.
    let unused = desk.paths.ollama_models.join("blobs/sha256-unused");
    write(&unused, "old");
    let plan = desk.remover.plan(&Target::Files(vec![unused])).unwrap();
    assert_eq!(plan.obstacles, [Obstacle::LeftToOllama]);
}

/// llama-server can start the files of Ollama too.
#[test]
fn an_entry_can_start_a_model_of_ollama() {
    let desk = Desk::with_list();
    let weights = desk.blob("model", 'a', &GgufBuilder::model("test").build());
    desk.manifest("own/x", &[&weights]);
    let blob = desk
        .paths
        .ollama_models
        .join(format!("blobs/sha256-{}", "a".repeat(64)));
    let entry = Entry::for_llama_cpp(&blob, "own", 4096, &[]);
    let edit = Edit::Add {
        entry,
        is_default: false,
    };
    desk.remover.control.edit(&edit).unwrap();
    let plan = desk.plan("own:x");
    assert_eq!(plan.entries.len(), 1);

    // The model is gone for good, so its entry cannot bring it back.
    full_disk_for(Some("models.toml"));
    let removed = desk.remove_plan(&plan);
    full_disk_for(None);
    assert!(removed.list_problem.is_some());
    assert_eq!(desk.names(), ["a", "b", "c"]);
}

/// With the real Trash. Only touches a small folder of its own, and removes it afterwards.
///
/// `cargo test -p llm-core the_real_trash -- --ignored`
#[test]
#[ignore = "uses the Trash of this Mac"]
fn the_real_trash() {
    let mut desk = Desk::new();
    let home = desk.paths.home.clone();
    desk.mlx("maker/llm-manager-trial-0404-MLX");
    desk.gguf("maker/two/llm-manager-trial-0404-a-Q4_K_M.gguf")
        .gguf("maker/two/llm-manager-trial-0404-b-Q4_K_M.gguf");
    desk.remover.trash = Trash::of_macos();
    let before = desk.outside_trash();
    for name in ["llm-manager-trial-0404-MLX", "llm-manager-trial-0404-a"] {
        // Twice, so the second one could find its name taken
        for _ in 0..2 {
            let undo = desk.remove(name).undo.unwrap();
            let places: Vec<&Path> = undo.places().collect();
            assert_eq!(places.len(), 1);
            assert!(!places[0].starts_with(&home), "{places:?}");
            let place = places[0].file_name().unwrap().to_str().unwrap();
            assert!(place.starts_with("llm-manager-trial-0404"));
            assert!(places[0].exists());
            desk.remover.undo(&undo).unwrap();
            assert!(!places[0].exists());
        }
    }
    assert_same(&desk.outside_trash(), &before);
}

/// With the real program, an empty home folder and models of its own.
///
/// `LLM_MANAGER_OLLAMA=/usr/local/bin/ollama cargo test -p llm-core the_real_ollama -- --ignored`
#[test]
#[ignore = "starts the real Ollama"]
fn the_real_ollama() {
    let desk = Desk::with_ollama();
    let program = std::env::var_os("LLM_MANAGER_OLLAMA").unwrap();
    // The app only starts a program below the folder of the test.
    fs::remove_file(&desk.paths.ollama).unwrap();
    symlink(program, &desk.paths.ollama).unwrap();
    let removed = desk.remove("own:x");
    assert_eq!(removed.space, Space::Freed(removed.plan.size_bytes()));
    assert_eq!(desk.names(), ["one:x", "two:x"]);
    let plan = desk.plan("one:x");
    let removed = desk.remove_plan(&plan);
    assert!(matches!(removed.space, Space::Freed(bytes) if bytes < 1_000));
    assert_eq!(desk.names(), ["two:x"]);

    // The same if it runs already, with the checksum that it says
    let port = desk.studio.ollama_port;
    let mut server = std::process::Command::new(&desk.paths.ollama)
        .arg("serve")
        .env_clear()
        .env("HOME", &desk.paths.home)
        .env("OLLAMA_MODELS", &desk.paths.ollama_models)
        .env("OLLAMA_HOST", format!("127.0.0.1:{port}"))
        .env("OLLAMA_NO_CLOUD", "1")
        .env("OLLAMA_NOPRUNE", "1")
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..400 {
        if ollama::is_open(port) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let plan = desk.plan("two:x");
    let outcome = desk.remover.remove(&plan, &Cancel::default());
    server.kill().unwrap();
    server.wait().unwrap();
    assert_eq!(plan.obstacles, []);
    let Ok(Outcome::Done(removed)) = outcome else {
        panic!("{outcome:?}");
    };
    // It had noted something about the model in a folder `metadata`.
    assert!(matches!(removed.space, Space::Freed(bytes) if bytes >= plan.size_bytes()));
    assert_eq!(desk.names(), [""; 0]);
}
