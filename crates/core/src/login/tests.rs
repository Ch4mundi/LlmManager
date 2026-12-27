use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::launchd::Agent;

struct Mac {
    _root: tempfile::TempDir,
    paths: Paths,
    /// The switch in System Settings
    is_switched_off: Arc<AtomicBool>,
}

impl Mac {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        Self {
            paths: Paths::under(&root.path().canonicalize().unwrap()),
            _root: root,
            is_switched_off: Arc::default(),
        }
    }

    /// Puts an app there. Returns its program.
    fn app(&self, folder: &Path, name: &str) -> PathBuf {
        let program = folder.join(name).join("Contents/MacOS/llm-manager");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(&program, "").unwrap();
        program
    }

    fn installed(&self) -> PathBuf {
        self.app(&self.paths.all_applications, "LlmManager.app")
    }

    fn login(&self, program: &Path) -> Login {
        let is_switched_off = Arc::clone(&self.is_switched_off);
        let agent = self.paths.login_agent();
        Login::new(&self.paths, Some(program), move |asked| {
            assert_eq!(asked, agent);
            is_switched_off.load(Ordering::SeqCst)
        })
    }

    fn text(&self) -> String {
        fs::read_to_string(self.paths.login_agent()).unwrap()
    }

    fn write(&self, text: &str) {
        fs::create_dir_all(&self.paths.launch_agents).unwrap();
        fs::write(self.paths.login_agent(), text).unwrap();
    }

    /// Names of everything in the folder for LaunchAgents
    fn agents(&self) -> Vec<String> {
        let files = fs::read_dir(&self.paths.launch_agents)
            .into_iter()
            .flatten();
        let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
        names.collect()
    }
}

fn bundle(program: &Path) -> &Path {
    program.ancestors().nth(3).unwrap()
}

fn own(app: &Path, opens: Opens) -> Entry {
    Entry::Own {
        app: app.to_owned(),
        opens,
        is_switched_off: false,
    }
}

#[test]
fn the_switch_writes_and_removes_one_file() {
    let mac = Mac::new();
    let program = mac.installed();
    let login = mac.login(&program);
    let look = login.look();
    assert_eq!(look.entry, Entry::None);
    assert!(!look.is_on() && look.can_change() && !look.can_correct());
    // Looking alone creates nothing, not even the folder.
    assert!(!mac.paths.launch_agents.exists());
    login.switch_off().unwrap();

    login.switch_on().unwrap();
    let look = login.look();
    assert_eq!(look.entry, own(bundle(&program), Opens::ThisCopy));
    assert!(look.is_on() && look.can_change() && !look.can_correct());
    assert_eq!(mac.agents(), ["local.llm-manager.plist"]);
    let mode = fs::metadata(login.file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o644);

    let before = fs::metadata(login.file()).unwrap().modified().unwrap();
    login.switch_on().unwrap();
    let after = fs::metadata(login.file()).unwrap().modified().unwrap();
    assert_eq!(after, before, "written again without a reason");

    login.switch_off().unwrap();
    assert_eq!(login.look().entry, Entry::None);
    assert_eq!(mac.agents(), [""; 0]);
}

#[test]
fn macos_understands_the_file() {
    let mac = Mac::new();
    let program = mac.app(&mac.paths.all_applications, "A & B <&lt;> \"ü\".app");
    let login = mac.login(&program);
    login.switch_on().unwrap();
    assert_eq!(login.look().entry, own(bundle(&program), Opens::ThisCopy));

    let mut plutil = Command::new("/usr/bin/plutil");
    plutil.args(["-convert", "json", "-o", "-", "--"]);
    let output = plutil.arg(login.file()).output().unwrap();
    let content: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let app = bundle(&program).to_str().unwrap();
    // Everything that is in it: nothing starts the app again, and nothing names a model.
    let expected = serde_json::json!({
        "Label": "local.llm-manager",
        "AssociatedBundleIdentifiers": "local.llm-manager",
        "ProgramArguments": ["/usr/bin/open", "-n", "-g", app, "--args", WITHOUT_WINDOW],
        "RunAtLoad": true,
    });
    assert_eq!(content, expected);
    // The app does not take it for the one that runs llama-server.
    assert!(Agent::find(&mac.paths).is_err());
}

#[test]
fn files_of_somebody_else_stay() {
    let mac = Mac::new();
    let login = mac.login(&mac.installed());
    login.switch_on().unwrap();
    let text = mac.text();
    let foreign = [
        String::new(),
        "\u{fffd}".to_owned(),
        text.replace("<true/>", "<false/>"),
        text.replace("</dict>", "\t<key>KeepAlive</key>\n\t<true/>\n</dict>"),
        // More than one app, and one without a place
        text.replace(
            "</string>\n\t\t<string>--args",
            "</string><string>x</string>\n\t\t<string>--args",
        ),
        text.replace(&format!("{}/", mac.paths.all_applications.display()), ""),
        format!("{text}\n"),
    ];
    for foreign in foreign {
        assert_ne!(foreign, text);
        mac.write(&foreign);
        let look = login.look();
        assert_eq!(look.entry, Entry::Foreign, "{foreign}");
        assert!(!look.is_on() && !look.can_change() && !look.can_correct());
        assert!(matches!(login.switch_on(), Err(LoginError::Foreign(_))));
        assert!(matches!(login.switch_off(), Err(LoginError::Foreign(_))));
        assert_eq!(mac.text(), foreign);
    }

    // The right text, but behind a link
    let elsewhere = mac.paths.home.join("other.plist");
    fs::write(&elsewhere, &text).unwrap();
    fs::remove_file(login.file()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, login.file()).unwrap();
    assert_eq!(login.look().entry, Entry::Foreign);
    assert!(login.switch_on().is_err() && login.switch_off().is_err());
    assert!(login.file().is_symlink() && elsewhere.exists());

    fs::remove_file(login.file()).unwrap();
    fs::create_dir(login.file()).unwrap();
    assert_eq!(login.look().entry, Entry::Foreign);
    assert!(login.switch_on().is_err() && login.switch_off().is_err());
    assert!(login.file().is_dir());
    assert_eq!(mac.agents(), ["local.llm-manager.plist"]);
}

#[test]
fn a_file_that_cannot_be_read_stays() {
    let mac = Mac::new();
    let login = mac.login(&mac.installed());
    login.switch_on().unwrap();
    fs::set_permissions(login.file(), fs::Permissions::from_mode(0o000)).unwrap();
    let look = login.look();
    assert!(matches!(look.entry, Entry::Unreadable(_)), "{look:?}");
    assert!(!look.can_change());
    assert!(login.switch_on().is_err() && login.switch_off().is_err());
    assert!(login.file().exists());
}

#[test]
fn an_app_that_was_moved_is_noticed_and_corrected() {
    let mac = Mac::new();
    let old = mac.app(&mac.paths.all_applications, "Tools/LlmManager.app");
    mac.login(&old).switch_on().unwrap();
    let new = mac.app(&mac.paths.home.join("Applications"), "LlmManager.app");
    let login = mac.login(&new);

    let look = login.look();
    assert_eq!(look.entry, own(bundle(&old), Opens::OtherCopy));
    assert!(look.is_on() && look.can_change() && look.can_correct());

    fs::remove_dir_all(bundle(&old)).unwrap();
    let look = login.look();
    assert_eq!(look.entry, own(bundle(&old), Opens::Nothing));
    assert!(look.can_correct());

    login.switch_on().unwrap();
    assert_eq!(login.look().entry, own(bundle(&new), Opens::ThisCopy));
    assert_eq!(mac.agents(), ["local.llm-manager.plist"]);
}

#[test]
fn only_an_installed_app_can_switch_it_on() {
    let mac = Mac::new();
    let installed = mac.installed();
    let built = mac.app(&mac.paths.home.join("dist.noindex"), "LlmManager.app");
    // Not the folder for apps, although its name begins like it
    let similar = mac.app(&mac.paths.home.join("Applications 2"), "LlmManager.app");
    let bare = mac.paths.home.join("target/release/llm-manager");
    let deeper = bundle(&installed).join("Contents/MacOS/more/llm-manager");
    let places = [
        (&built, Place::Elsewhere(bundle(&built).to_owned())),
        (&similar, Place::Elsewhere(bundle(&similar).to_owned())),
        (&bare, Place::NoApp),
        (&deeper, Place::NoApp),
    ];
    for (program, place) in places {
        let login = mac.login(program);
        let look = login.look();
        assert_eq!((&look.entry, &look.place), (&Entry::None, &place));
        assert!(!look.can_change());
        assert!(matches!(login.switch_on(), Err(LoginError::NotInstalled)));
        assert!(!mac.paths.launch_agents.exists());
    }
    let nowhere = Login::new(&mac.paths, None, |_| false);
    assert_eq!(nowhere.look().place, Place::NoApp);

    // But all of them see what the installed app has done, and can end it.
    for program in [&built, &similar, &bare] {
        mac.login(&installed).switch_on().unwrap();
        let login = mac.login(program);
        let look = login.look();
        assert_eq!(look.entry, own(bundle(&installed), Opens::OtherCopy));
        assert!(look.is_on() && look.can_change() && !look.can_correct());
        assert!(matches!(login.switch_on(), Err(LoginError::NotInstalled)));
        login.switch_off().unwrap();
        assert_eq!(login.look().entry, Entry::None);
    }
}

#[test]
fn a_link_to_the_app_is_the_same_app() {
    let mac = Mac::new();
    let program = mac.installed();
    let link = mac.paths.home.join("link");
    std::os::unix::fs::symlink(&mac.paths.all_applications, &link).unwrap();
    let login = mac.login(&link.join("LlmManager.app/Contents/MacOS/llm-manager"));
    login.switch_on().unwrap();
    // The file has the real place, which is still right without the link.
    assert_eq!(login.look().entry, own(bundle(&program), Opens::ThisCopy));
    assert!(mac.text().contains(bundle(&program).to_str().unwrap()));
}

#[test]
fn the_switch_in_system_settings_counts_too() {
    let mac = Mac::new();
    let program = mac.installed();
    let login = mac.login(&program);
    mac.is_switched_off.store(true, Ordering::SeqCst);
    // Without a file, there is nothing to switch off.
    assert_eq!(login.look().entry, Entry::None);
    login.switch_on().unwrap();
    let expected = Entry::Own {
        app: bundle(&program).to_owned(),
        opens: Opens::ThisCopy,
        is_switched_off: true,
    };
    assert_eq!(login.look().entry, expected);
}

#[test]
fn a_folder_without_rights_changes_nothing() {
    let mac = Mac::new();
    let login = mac.login(&mac.installed());
    fs::create_dir_all(&mac.paths.launch_agents).unwrap();
    let rights = |mode| {
        let folder = &mac.paths.launch_agents;
        fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    };
    let is_refused = |result| match result {
        Err(LoginError::File { path, source }) => {
            path == login.file() && source.kind() == io::ErrorKind::PermissionDenied
        }
        _ => false,
    };
    rights(0o555);
    assert!(is_refused(login.switch_on()));
    assert_eq!(login.look().entry, Entry::None);

    rights(0o755);
    login.switch_on().unwrap();
    rights(0o555);
    assert!(is_refused(login.switch_off()));
    assert!(login.look().is_on());
    rights(0o755);
    assert_eq!(mac.agents(), ["local.llm-manager.plist"]);
}
