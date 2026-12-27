//! "Open at login": a LaunchAgent that opens the app once after the login, without its window.
//!
//! The file is the only memory of this setting, so the switch can never say something else than
//! what macOS does. The app writes and removes this one file and never talks to launchd: macOS reads
//! the folder at the next login. Loading the file at once would only open the app a second time. If
//! it is removed while launchd still has it from this login, nothing happens any more either,
//! because its program has run once and is not started again.
//!
//! Opening the app never starts a model.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{fmt, fs, io};

use crate::atomic_file::Pending;
use crate::mac;
use crate::paths::Paths;

/// The app was opened by the LaunchAgent: only the icon in the menu bar.
pub const WITHOUT_WINDOW: &str = "--without-window";

/// Everything before and after the path of the app. A file with any other text is not touched, so
/// whoever changes this has to go on recognizing the old text.
///
/// - `open` starts the app like the Finder does, so the app does not belong to launchd.
/// - `-n`: if the app is already open, macOS would only tell it to show its window. This way there
///   is a second copy for a moment, which ends without a word, see [`crate::instance`].
/// - `-g`: whoever is typing goes on typing.
/// - No `KeepAlive`: whoever quits the app wants it closed.
const BEFORE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Written by LlmManager: Settings > Open at login. Opens the app, but never starts a model. -->
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>local.llm-manager</string>
	<key>AssociatedBundleIdentifiers</key>
	<string>local.llm-manager</string>
	<key>ProgramArguments</key>
	<array>
		<string>/usr/bin/open</string>
		<string>-n</string>
		<string>-g</string>
		<string>"#;
const AFTER: &str = r"</string>
		<string>--args</string>
		<string>--without-window</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
</dict>
</plist>
";

/// Where the running program is
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// An app that stays where it is
    Installed(PathBuf),
    /// An app in some other folder. It can be gone at the next login, for example after a new build
    /// or if it was opened from a disk image.
    Elsewhere(PathBuf),
    /// No app at all, for example started in the terminal
    NoApp,
}

impl Place {
    /// `LlmManager.app/Contents/MacOS/llm-manager` in one of the folders for apps
    fn of(program: &Path, paths: &Paths) -> Self {
        let program = real(program);
        let mut folders = program.ancestors().skip(1);
        let is_app = |app: &Path| {
            app.extension().is_some_and(|extension| extension == "app")
                && program.strip_prefix(app).is_ok_and(|rest| {
                    rest.parent() == Some(Path::new("Contents/MacOS")) && app.to_str().is_some()
                })
        };
        let Some(app) = folders.find(|folder| is_app(folder)) else {
            return Self::NoApp;
        };
        let mut folders = paths.applications().into_iter().map(|folder| real(&folder));
        if folders.any(|folder| app.starts_with(folder)) {
            Self::Installed(app.to_owned())
        } else {
            Self::Elsewhere(app.to_owned())
        }
    }

    fn app(&self) -> Option<&Path> {
        match self {
            Self::Installed(app) | Self::Elsewhere(app) => Some(app),
            Self::NoApp => None,
        }
    }
}

/// Without links in it. A path that does not exist stays as it is.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// What the file says at the moment
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// Nothing opens the app.
    None,
    Own {
        app: PathBuf,
        opens: Opens,
        /// By the user in System Settings, so nothing opens in spite of the file
        is_switched_off: bool,
    },
    /// Not from the app, or changed by somebody. It is never touched.
    Foreign,
    /// With the message of macOS
    Unreadable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opens {
    ThisCopy,
    OtherCopy,
    /// There is no app at this place any more.
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub entry: Entry,
    pub place: Place,
}

impl Look {
    pub fn is_on(&self) -> bool {
        matches!(self.entry, Entry::Own { .. })
    }

    /// Switching off is always possible, also for a copy that could not switch it on.
    pub fn can_change(&self) -> bool {
        match self.entry {
            Entry::None => matches!(self.place, Place::Installed(_)),
            Entry::Own { .. } => true,
            Entry::Foreign | Entry::Unreadable(_) => false,
        }
    }

    /// The entry leads somewhere else, and this copy could take its place.
    pub fn can_correct(&self) -> bool {
        let leads_here = matches!(
            self.entry,
            Entry::Own {
                opens: Opens::ThisCopy,
                ..
            }
        );
        self.is_on() && !leads_here && matches!(self.place, Place::Installed(_))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("{} is not from this app", .0.display())]
    Foreign(PathBuf),
    #[error("this program is no installed app")]
    NotInstalled,
    #[error("{}: {source}", path.display())]
    File { path: PathBuf, source: io::Error },
}

/// Access to the LaunchAgent of the app. All functions read files or ask macOS, so they must not run
/// where the window is drawn.
#[derive(Clone)]
pub struct Login {
    file: PathBuf,
    place: Place,
    is_switched_off: Arc<dyn Fn(&Path) -> bool + Send + Sync>,
}

impl Login {
    /// `program` is the one that runs now. `is_switched_off` says whether the user has switched off
    /// a LaunchAgent in System Settings, see [`Self::is_switched_off_in_macos`].
    pub fn new(
        paths: &Paths,
        program: Option<&Path>,
        is_switched_off: impl Fn(&Path) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self {
            file: paths.login_agent(),
            place: program.map_or(Place::NoApp, |program| Place::of(program, paths)),
            is_switched_off: Arc::new(is_switched_off),
        }
    }

    pub fn is_switched_off_in_macos(agent: &Path) -> bool {
        mac::is_agent_switched_off(agent)
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn look(&self) -> Look {
        Look {
            entry: self.entry(),
            place: self.place.clone(),
        }
    }

    fn entry(&self) -> Entry {
        // A link leads to a file that somebody else takes care of.
        match self.file.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Entry::None,
            Err(error) => return Entry::Unreadable(error.to_string()),
            Ok(file) if !file.is_file() => return Entry::Foreign,
            Ok(_) => {}
        }
        let text = match fs::read(&self.file) {
            Ok(text) => text,
            Err(error) => return Entry::Unreadable(error.to_string()),
        };
        let Some(app) = app_in(&text) else {
            return Entry::Foreign;
        };
        let opens = if !app.join("Contents/MacOS").is_dir() {
            Opens::Nothing
        } else if self.place.app().map(real) == Some(real(&app)) {
            Opens::ThisCopy
        } else {
            Opens::OtherCopy
        };
        Entry::Own {
            app,
            opens,
            is_switched_off: (self.is_switched_off)(&self.file),
        }
    }

    /// From the next login on, this copy of the app is opened. Also corrects an entry that leads to
    /// another one.
    pub fn switch_on(&self) -> Result<(), LoginError> {
        let Place::Installed(app) = &self.place else {
            return Err(LoginError::NotInstalled);
        };
        let text = agent(app).ok_or(LoginError::NotInstalled)?;
        match self.entry() {
            Entry::Own {
                opens: Opens::ThisCopy,
                ..
            } => Ok(()),
            Entry::Own { .. } => self.pending(&text)?.commit().map_err(|e| self.failed(e)),
            // Unlike a new name, a second one fails if somebody has written the file by now.
            Entry::None => {
                let pending = self.pending(&text)?;
                fs::hard_link(pending.path(), &self.file).map_err(|e| self.failed(e))
            }
            Entry::Foreign | Entry::Unreadable(_) => Err(LoginError::Foreign(self.file.clone())),
        }
    }

    /// The new file under a name that launchd does not read
    fn pending(&self, text: &str) -> Result<Pending, LoginError> {
        let folder = self.file.parent().unwrap_or(Path::new("/"));
        fs::create_dir_all(folder).map_err(|error| self.failed(error))?;
        // launchd refuses a file that others may change.
        let permissions = fs::Permissions::from_mode(0o644);
        Pending::create(&self.file, text.as_bytes(), Some(permissions)).map_err(|e| self.failed(e))
    }

    /// From the next login on, nothing opens the app. The copy that runs now stays open.
    pub fn switch_off(&self) -> Result<(), LoginError> {
        match self.entry() {
            Entry::None => Ok(()),
            Entry::Own { .. } => match fs::remove_file(&self.file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(self.failed(error)),
                _ => Ok(()),
            },
            Entry::Foreign | Entry::Unreadable(_) => Err(LoginError::Foreign(self.file.clone())),
        }
    }

    fn failed(&self, source: io::Error) -> LoginError {
        LoginError::File {
            path: self.file.clone(),
            source,
        }
    }
}

impl fmt::Debug for Login {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let mut login = formatter.debug_struct("Login");
        login.field("file", &self.file).field("place", &self.place);
        login.finish_non_exhaustive()
    }
}

/// The whole file. `None` for a path that cannot be written as text
fn agent(app: &Path) -> Option<String> {
    let app = app.to_str()?;
    let app = app.replace('&', "&amp;").replace('<', "&lt;");
    Some(format!("{BEFORE}{app}{AFTER}"))
}

/// The app that this file opens. `None` if a single letter differs from what the app writes.
fn app_in(text: &[u8]) -> Option<PathBuf> {
    let text = str::from_utf8(text).ok()?;
    let app = text.strip_prefix(BEFORE)?.strip_suffix(AFTER)?;
    let app = PathBuf::from(app.replace("&lt;", "<").replace("&amp;", "&"));
    (app.is_absolute() && agent(&app)? == text).then_some(app)
}

#[cfg(test)]
mod tests;
