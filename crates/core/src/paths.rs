//! Every location outside the app that it reads or writes.
//!
//! No other module may build paths from the home folder. Tests use [`Paths::under`] with a
//! temporary folder and therefore can never touch real data.

use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
#[error("the home folder of the current user is unknown")]
pub struct NoHomeFolder;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub home: PathBuf,
    /// LM Studio model files: `<publisher>/<repo>/...`
    pub lmstudio_models: PathBuf,
    /// LM Studio manifests that map virtual model names to folders in `lmstudio_models`
    pub lmstudio_hub: PathBuf,
    /// Ollama's `manifests` and `blobs`
    pub ollama_models: PathBuf,
    /// Folder with `llm-start`, `llm-stop`, `llm-status`, `llama-serve` and `llm-models.zsh`
    pub scripts: PathBuf,
    /// Where the terminal commands remember which model was selected
    pub llm_serve: PathBuf,
    /// Services of the current user that launchd starts, among them the one for llama-server
    pub launch_agents: PathBuf,
    /// The app's own files, the only folder here that belongs to LlmManager
    pub app_support: PathBuf,
    /// Apps for all users of this Mac
    pub all_applications: PathBuf,
    /// llama-server from Homebrew. The app only asks it for its help text; `llama-serve` starts it.
    pub llama_server: PathBuf,
    /// The command line tool of Ollama. The app only starts it to delete a model, and only if Ollama
    /// does not run.
    pub ollama: PathBuf,
    /// Splash from Homebrew. launchd starts it with the plist of the app.
    pub splash: PathBuf,
}

impl Paths {
    /// The locations of the current user.
    pub fn real() -> Result<Self, NoHomeFolder> {
        match std::env::home_dir() {
            Some(home) if home.is_absolute() => Ok(Self {
                all_applications: "/Applications".into(),
                llama_server: "/opt/homebrew/bin/llama-server".into(),
                ollama: "/usr/local/bin/ollama".into(),
                splash: "/opt/homebrew/bin/splash".into(),
                ..Self::under(&home)
            }),
            _ => Err(NoHomeFolder),
        }
    }

    /// The same layout below `root` instead of the home folder.
    pub fn under(root: &Path) -> Self {
        Self {
            home: root.to_owned(),
            lmstudio_models: root.join(".lmstudio/models"),
            lmstudio_hub: root.join(".lmstudio/hub"),
            ollama_models: root.join(".ollama/models"),
            scripts: root.join(".local/bin"),
            llm_serve: root.join(".config/llm-serve"),
            launch_agents: root.join("Library/LaunchAgents"),
            app_support: root.join("Library/Application Support/LlmManager"),
            all_applications: root.join("all-users/Applications"),
            llama_server: root.join("homebrew/bin/llama-server"),
            ollama: root.join("bin/ollama"),
            splash: root.join("homebrew/bin/splash"),
        }
    }

    /// A path as people write it, with `~` for the home folder. Only for display.
    pub fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) => Path::new("~").join(rest).display().to_string(),
            Err(_) => path.display().to_string(),
        }
    }

    /// The folders in which an app stays where it is
    pub fn applications(&self) -> [PathBuf; 2] {
        [
            self.all_applications.clone(),
            self.home.join("Applications"),
        ]
    }

    /// The LaunchAgent with which macOS opens the app after the login. The only file in this folder
    /// that belongs to LlmManager
    pub fn login_agent(&self) -> PathBuf {
        self.launch_agents.join("local.llm-manager.plist")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.app_support.join("settings.toml")
    }

    /// The app's own model list
    pub fn models_file(&self) -> PathBuf {
        self.app_support.join("models.toml")
    }

    /// The model list of the terminal commands
    pub fn zsh_list(&self) -> PathBuf {
        self.scripts.join("llm-models.zsh")
    }

    /// Checksum of the [`Self::zsh_list`] that the app has written last. Without this file, the app
    /// has never written it.
    pub fn zsh_checksum(&self) -> PathBuf {
        self.app_support.join("llm-models.zsh.sha256")
    }

    /// The command line tool of LM Studio
    pub fn lms(&self) -> PathBuf {
        self.home.join(".lmstudio/bin/lms")
    }

    /// The script with which launchd starts llama-server
    pub fn llama_serve(&self) -> PathBuf {
        self.scripts.join("llama-serve")
    }

    /// The key of the model that `llama-serve` starts
    pub fn selected_file(&self) -> PathBuf {
        self.llm_serve.join("selected")
    }

    /// All downloads with what is loaded of them
    pub fn downloads_file(&self) -> PathBuf {
        self.app_support.join("downloads.toml")
    }

    /// The names that LM Studio has given to downloaded models
    pub fn lm_studio_names(&self) -> PathBuf {
        self.app_support.join("lm-studio-names.toml")
    }

    /// Held by the one copy of the app that may download
    pub fn downloads_lock(&self) -> PathBuf {
        self.app_support.join("downloads.lock")
    }

    /// Held while a model is started or stopped, also by a second copy of the app
    pub fn control_lock(&self) -> PathBuf {
        self.app_support.join("control.lock")
    }

    /// Held by the only copy of the app
    pub fn instance_lock(&self) -> PathBuf {
        self.app_support.join("instance.lock")
    }

    /// Where the only copy of the app listens for a second one
    pub fn instance_socket(&self) -> PathBuf {
        self.app_support.join("instance.sock")
    }

    /// The results of all tests, one line of JSON for each
    pub fn test_results(&self) -> PathBuf {
        self.app_support.join("test-results.jsonl")
    }

    /// Held for the moment in which a result is added or removed
    pub fn test_results_lock(&self) -> PathBuf {
        self.app_support.join("test-results.lock")
    }

    /// The service that runs Splash. Not among the other ones of the user, because launchd would start
    /// it at every login then.
    pub fn splash_agent(&self) -> PathBuf {
        self.app_support.join("splash.plist")
    }

    /// What Splash writes to its console. It names requests by a number and never quotes them.
    pub fn splash_log(&self) -> PathBuf {
        self.home.join("Library/Logs/LlmManager/splash.log")
    }

    /// Where every Splash says on which port it runs and how far it is. Only read
    pub fn splash_runtime(&self) -> PathBuf {
        self.home.join("Library/Application Support/Splash/runtime")
    }

    /// Every model that Splash has prepared, each in a folder of its own
    pub fn splash_models(&self) -> PathBuf {
        self.home
            .join("Library/Application Support/Splash/models/.resolved")
    }

    /// What other programs have loaded from Hugging Face, among it the draft models of Splash. Only
    /// read
    pub fn hugging_face_cache(&self) -> PathBuf {
        self.home.join(".cache/huggingface/hub")
    }

    /// Held while a model is tested, because two tests at once would measure each other
    pub fn trial_lock(&self) -> PathBuf {
        self.app_support.join("trial.lock")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_below_the_given_root() {
        let root = Path::new("/some/root");
        let paths = Paths::under(root);
        for path in [
            &paths.lmstudio_models,
            &paths.lmstudio_hub,
            &paths.ollama_models,
            &paths.scripts,
            &paths.llm_serve,
            &paths.launch_agents,
            &paths.app_support,
            &paths.applications()[0],
            &paths.applications()[1],
            &paths.login_agent(),
            &paths.splash,
            &paths.splash_agent(),
            &paths.splash_log(),
            &paths.splash_runtime(),
            &paths.hugging_face_cache(),
            &paths.llama_server,
            &paths.ollama,
            &paths.settings_file(),
            &paths.models_file(),
            &paths.zsh_list(),
            &paths.zsh_checksum(),
            &paths.lm_studio_names(),
            &paths.lms(),
            &paths.llama_serve(),
            &paths.selected_file(),
            &paths.control_lock(),
            &paths.instance_lock(),
            &paths.instance_socket(),
            &paths.trial_lock(),
            &paths.test_results(),
            &paths.test_results_lock(),
            &paths.downloads_file(),
            &paths.downloads_lock(),
        ] {
            assert!(path.starts_with(root), "{} is outside", path.display());
        }
    }

    #[test]
    fn short_paths_hide_the_home_folder() {
        let paths = Paths::under(Path::new("/some/root"));
        let short = |path: &str| paths.short(Path::new(path));
        assert_eq!(short("/some/root/.lmstudio/models"), "~/.lmstudio/models");
        assert_eq!(short("/some/roots/file"), "/some/roots/file");
    }
}
