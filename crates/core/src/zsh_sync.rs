//! Keeps `llm-models.zsh`, the list of the terminal commands, the same as the list of the app.
//!
//! The app may only write the file after the user has agreed once. From then on, a checksum tells
//! whether the file is still the one that the app has written. If it is not, somebody has edited
//! it, and the user decides again: nothing here ever overwrites the work of somebody else silently.
//!
//! Every change goes into `models.toml` first and then into the zsh file. So if the second step
//! fails, nothing is lost, and it can be tried again.
//!
//! The two are compared by the values that zsh reads from the file, not by text. For that, zsh has
//! to run it, with the protections of [`crate::import_zsh`]. [`look`] does it once, so call it only
//! if [`fingerprint`] has changed.
//!
//! Everything here reads files or starts zsh, so call it in `spawn_blocking`.

use std::fmt;
use std::fs::{self, FileTimes, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};

use crate::atomic_file::{self, Pending};
use crate::control::{self, Lock, Reason};
use crate::export_zsh;
use crate::import_zsh::{self, Notice};
use crate::paths::Paths;
use crate::registry::{Changed, Edit, EditError, Entry, Registry, RegistryError, Runner, free_key};

/// How long a change waits for a start or stop, or for a change in a second window
const LOCK_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 3 });
/// How often a file is read again that changes while it is read
const MAX_TRIES: usize = 5;

/// How the zsh file relates to the list of the app
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// The terminal commands know the same models with the same values.
    Same,
    /// Written by hand. The user has not agreed yet that the app writes it.
    NotTakenOver,
    /// Written by the app, but edited by somebody else since
    ChangedOutside,
    /// As the app has written it, but the list of the app is newer: the last write has failed, or
    /// somebody has edited `models.toml`.
    Behind,
    Missing,
    /// Neither this app nor the terminal commands can use it.
    Unreadable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    File,
    Alias,
    Context,
    Flags,
    Description,
}

/// A value that is not the same in both lists. Models that run in LM Studio are no difference,
/// because the terminal commands cannot start them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Difference {
    OnlyInApp(String),
    OnlyInTerminal(String),
    Value {
        key: String,
        field: Field,
        app: String,
        terminal: String,
    },
    Order {
        app: Vec<String>,
        terminal: Vec<String>,
    },
    Default {
        app: Option<String>,
        terminal: Option<String>,
    },
    /// Something in the zsh file that the app would write in another way
    Notice(Notice),
}

/// Both lists at one moment. The changes below only work as long as nothing else has changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub state: State,
    pub differences: Vec<Difference>,
    /// Lines of the zsh file that a new one would not have any more: comments that belong to no
    /// model, and commands that are no value of the list
    pub lost: Vec<String>,
    app: Registry,
    terminal: Option<Registry>,
    /// The zsh file, or `None` if it is missing
    content: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    /// Something is wrong with the list of the app.
    #[error("{0}")]
    List(String),
    #[error(transparent)]
    Edit(#[from] EditError),
    /// One of the two files is not the one any more that the user has seen.
    #[error("the list was changed in the meantime")]
    ChangedMeanwhile,
    #[error("another start, stop or change is not finished yet")]
    Busy,
    /// Removing it would leave a server that nobody can name.
    #[error("the model \"{0}\" is running")]
    Runs(String),
    /// Replacing it would cut the link and leave the file behind it as it is.
    #[error("{} is a symbolic link", .0.display())]
    SymbolicLink(PathBuf),
    #[error("cannot write {}: {message}", path.display())]
    Write { path: PathBuf, message: String },
    /// Must never happen: zsh reads other values from the new file than those in the list.
    #[error("the new list does not pass the check: {0}")]
    Check(String),
    #[error("the terminal commands cannot use their list: {0}")]
    Unreadable(String),
    /// The list is written, but the terminal commands have still selected a model that is gone.
    #[error("cannot write {}: {message}", path.display())]
    Selected { path: PathBuf, message: String },
    /// The first of two steps has worked: the list of the app is changed, the zsh file is not.
    #[error("only the list of the app was changed: {0}")]
    OnlyApp(Box<SyncError>),
}

impl From<RegistryError> for SyncError {
    fn from(error: RegistryError) -> Self {
        Self::List(error.to_string())
    }
}

/// What has happened to the zsh file after a change in the app
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Terminal {
    /// The terminal commands know the change.
    Written,
    /// The change does not concern them.
    NotConcerned,
    /// The file does not belong to the app (any more), so it was not touched.
    NotOurs,
    Failed(SyncError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub registry: Registry,
    pub terminal: Terminal,
}

/// Changes if one of the files has been written. Cheap enough to ask for it every other second.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint([Option<(SystemTime, u64, u64)>; 3]);

pub fn fingerprint(paths: &Paths) -> Fingerprint {
    let files = [paths.zsh_list(), paths.models_file(), paths.zsh_checksum()];
    Fingerprint(files.map(|file| {
        let metadata = fs::metadata(file).ok()?;
        Some((metadata.modified().ok()?, metadata.len(), metadata.ino()))
    }))
}

/// Compares the two lists. Writes nothing.
pub fn look(paths: &Paths) -> Result<Look, SyncError> {
    for _ in 0..MAX_TRIES {
        let app = load(paths)?;
        let content = match fs::read(paths.zsh_list()) {
            Ok(content) => content,
            Err(error) => {
                let state = match error.kind() {
                    // Nobody needs the file if there is nothing to write into it.
                    io::ErrorKind::NotFound if startable(&app).next().is_none() => State::Same,
                    io::ErrorKind::NotFound => State::Missing,
                    _ => State::Unreadable(error.to_string()),
                };
                return Ok(Look {
                    state,
                    differences: Vec::new(),
                    lost: Vec::new(),
                    app,
                    terminal: None,
                    content: None,
                });
            }
        };
        let text = generate(paths, &app)?;
        let owner = owner(paths, &text, &content);
        let read = if owner == Owner::App && content == text.as_bytes() {
            Ok((terminal_part(&app), Vec::new()))
        } else {
            import_zsh::read(paths)
        };
        if fs::read(paths.zsh_list()).ok().as_ref() != Some(&content) {
            // The values may be those of another version of the file.
            continue;
        }
        let lost = lost_lines(&String::from_utf8_lossy(&content), &text);
        let (state, differences, terminal) = match read {
            Err(error) => (State::Unreadable(error.to_string()), Vec::new(), None),
            Ok((terminal, notices)) => {
                let differences = compare(&app, &terminal, notices);
                let state = match owner {
                    Owner::App if differences.is_empty() => State::Same,
                    Owner::App => State::Behind,
                    Owner::Nobody => State::NotTakenOver,
                    Owner::Other => State::ChangedOutside,
                };
                (state, differences, Some(terminal))
            }
        };
        return Ok(Look {
            state,
            differences,
            lost,
            app,
            terminal,
            content: Some(content),
        });
    }
    Err(SyncError::ChangedMeanwhile)
}

impl Look {
    /// Whether [`adopt`] is possible.
    pub fn can_adopt(&self) -> bool {
        self.terminal.is_some()
    }
}

/// One line for the log, without any value of the lists
impl fmt::Display for Look {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let state = match &self.state {
            State::Same => "the same as in the app",
            State::NotTakenOver => "not taken over",
            State::ChangedOutside => "changed outside the app",
            State::Behind => "older than the list of the app",
            State::Missing => return f.write_str("missing"),
            State::Unreadable(_) => return f.write_str("unreadable"),
        };
        match self.differences.len() {
            0 => write!(f, "{state}, values identical"),
            count => write!(f, "{state}, {count} differences"),
        }
    }
}

/// Makes the zsh file the same as the list of the app. The caller has asked the user, and `look`
/// is what the user has seen. If the content is not from the app, there is a backup afterwards;
/// the result is its path.
pub fn write(paths: &Paths, look: &Look) -> Result<Option<PathBuf>, SyncError> {
    let _lock = lock(paths)?;
    if load(paths)? != look.app {
        return Err(SyncError::ChangedMeanwhile);
    }
    let backup = replace(paths, look.content.as_deref(), &look.app)?;
    keep_selection(paths, look.terminal.as_ref(), &look.app, &[])?;
    Ok(backup)
}

/// The other way round: takes the values of the zsh file into the list of the app, then writes the
/// file in the way of the app. Entries for LM Studio stay, because the file cannot have them.
pub fn adopt(paths: &Paths, look: &Look) -> Result<Option<PathBuf>, SyncError> {
    let _lock = lock(paths)?;
    let Some(terminal) = &look.terminal else {
        let reason = match &look.state {
            State::Unreadable(reason) => reason.clone(),
            _ => io::Error::from(io::ErrorKind::NotFound).to_string(),
        };
        return Err(SyncError::Unreadable(reason));
    };
    if fs::read(paths.zsh_list()).ok() != look.content {
        return Err(SyncError::ChangedMeanwhile);
    }
    let merged = merge(paths, &look.app, terminal)?;
    let registry = Registry::update(paths, |current| {
        if *current == look.app {
            Ok(merged.clone())
        } else {
            Err(SyncError::ChangedMeanwhile)
        }
    })?;
    let backup = replace(paths, look.content.as_deref(), &registry)
        .map_err(|error| SyncError::OnlyApp(Box::new(error)))?;
    keep_selection(paths, Some(terminal), &registry, &[])?;
    Ok(backup)
}

/// Changes the list of the app, and the zsh file too if it belongs to the app.
pub(crate) fn edit(_lock: &Lock, paths: &Paths, edit: &Edit) -> Result<Saved, SyncError> {
    let former = load(paths)?;
    let content = fs::read(paths.zsh_list()).ok();
    let former_text = generate(paths, &former)?;
    let is_ours = content
        .as_ref()
        .is_some_and(|content| owner(paths, &former_text, content) == Owner::App);

    // What the terminal commands know now. Different if the last write has failed.
    let terminal = match &content {
        Some(content) if is_ours && content != former_text.as_bytes() => {
            import_zsh::read(paths).ok().map(|(terminal, _)| terminal)
        }
        _ => Some(terminal_part(&former)),
    };

    let changed = edit.apply(&former)?;
    let registry = Registry::update(paths, |current| {
        if *current == former {
            Ok(changed.clone())
        } else {
            Err(SyncError::ChangedMeanwhile)
        }
    })?;
    let is_concerned = generate(paths, &registry)? != former_text;
    let terminal = if !is_concerned {
        Terminal::NotConcerned
    } else if !is_ours {
        Terminal::NotOurs
    } else {
        let written = replace(paths, content.as_deref(), &registry)
            .and_then(|_| keep_selection(paths, terminal.as_ref(), &registry, &changed.renamed));
        match written {
            Ok(()) => Terminal::Written,
            Err(error) => Terminal::Failed(error),
        }
    };
    Ok(Saved { registry, terminal })
}

/// Waits a little, because a second window may be saving at this moment.
pub(crate) fn lock(paths: &Paths) -> Result<Lock, SyncError> {
    let start = Instant::now();
    loop {
        match control::lock(paths) {
            Ok(lock) => return Ok(lock),
            Err(failure) if failure.reason != Reason::Busy => {
                return Err(SyncError::List(failure.to_string()));
            }
            Err(_) if start.elapsed() >= LOCK_TIMEOUT => return Err(SyncError::Busy),
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn load(paths: &Paths) -> Result<Registry, SyncError> {
    match Registry::load(paths)? {
        Some(registry) => Ok(registry),
        None if !paths.zsh_list().exists() => Ok(Registry::default()),
        // An empty list here would look as if the user had deleted all models.
        None => Err(SyncError::List(format!(
            "{} does not exist",
            paths.models_file().display()
        ))),
    }
}

fn generate(paths: &Paths, registry: &Registry) -> Result<String, SyncError> {
    Ok(export_zsh::generate(registry, &paths.selected_file())?)
}

/// The entries that the terminal commands can start
fn startable(registry: &Registry) -> impl Iterator<Item = &Entry> {
    let is_startable = |entry: &&Entry| entry.runner.is_for_llm_start();
    registry.entries.iter().filter(is_startable)
}

/// What zsh reads from a file that was generated from this list
fn terminal_part(app: &Registry) -> Registry {
    Registry {
        default_key: export_zsh::default_key(app).map(str::to_owned),
        entries: startable(app).cloned().collect(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    App,
    /// Never written by the app
    Nobody,
    Other,
}

/// `text` is what the app would write now.
fn owner(paths: &Paths, text: &str, content: &[u8]) -> Owner {
    let known = checksums(paths);
    if content == text.as_bytes() || known.contains(&checksum(content)) {
        Owner::App
    } else if known.is_empty() {
        Owner::Nobody
    } else {
        Owner::Other
    }
}

fn checksum(content: &[u8]) -> String {
    let digest = Sha256::digest(content);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The file has the format of `shasum -a 256`. Usually one line, two while a new list is written.
fn checksums(paths: &Paths) -> Vec<String> {
    let text = fs::read_to_string(paths.zsh_checksum()).unwrap_or_default();
    let first_word = |line: &str| line.split_whitespace().next().map(str::to_owned);
    text.lines().filter_map(first_word).collect()
}

fn store_checksums(paths: &Paths, checksums: &[String]) -> Result<(), SyncError> {
    let path = paths.zsh_checksum();
    let name = paths.zsh_list();
    let name = name.file_name().unwrap_or_default().to_string_lossy();
    let text: String = checksums
        .iter()
        .map(|checksum| format!("{checksum}  {name}\n"))
        .collect();
    let written = if checksums.is_empty() {
        fs::remove_file(&path)
    } else {
        atomic_file::write(&path, text.as_bytes())
    };
    written.map_err(|error| cannot_write(&path, &error))
}

fn cannot_write(path: &Path, error: &io::Error) -> SyncError {
    SyncError::Write {
        path: path.to_owned(),
        message: error.to_string(),
    }
}

fn compare(app: &Registry, terminal: &Registry, notices: Vec<Notice>) -> Vec<Difference> {
    let app = terminal_part(app);
    let mut differences = Vec::new();
    for entry in &app.entries {
        let Some(other) = terminal.get(&entry.key) else {
            differences.push(Difference::OnlyInApp(entry.key.clone()));
            continue;
        };
        for field in [
            Field::File,
            Field::Alias,
            Field::Context,
            Field::Flags,
            Field::Description,
        ] {
            let (app, terminal) = (value(entry, field), value(other, field));
            if app != terminal {
                differences.push(Difference::Value {
                    key: entry.key.clone(),
                    field,
                    app,
                    terminal,
                });
            }
        }
    }
    let missing = |entry: &&Entry| app.get(&entry.key).is_none();
    let only_there = terminal.entries.iter().filter(missing);
    differences.extend(only_there.map(|entry| Difference::OnlyInTerminal(entry.key.clone())));

    let keys = |registry: &Registry| -> Vec<String> {
        let keys = registry.entries.iter().map(|entry| entry.key.clone());
        keys.collect()
    };
    let common = |one: &Registry, other: &Registry| {
        let mut keys = keys(one);
        keys.retain(|key| other.get(key).is_some());
        keys
    };
    if common(&app, terminal) != common(terminal, &app) {
        differences.push(Difference::Order {
            app: keys(&app),
            terminal: keys(terminal),
        });
    }
    if app.default_key != terminal.default_key {
        differences.push(Difference::Default {
            app: app.default_key,
            terminal: terminal.default_key.clone(),
        });
    }
    // An unknown default is already a difference.
    let is_new = |notice: &Notice| !matches!(notice, Notice::UnknownDefault(_));
    differences.extend(notices.into_iter().filter(is_new).map(Difference::Notice));
    differences
}

fn value(entry: &Entry, field: Field) -> String {
    match field {
        Field::File => match &entry.runner {
            Runner::LlamaCpp { file } | Runner::Splash { file } => file.display().to_string(),
            Runner::LmStudio { lms_key } => lms_key.clone(),
        },
        Field::Alias => entry.alias.clone(),
        Field::Context => entry.context.to_string(),
        // They have no spaces, so this is not ambiguous.
        Field::Flags => entry.extra_flags.join(" "),
        Field::Description => entry.description.clone(),
    }
}

/// Lines with a value are missing here, because the values are compared anyway. If in doubt, a line
/// is lost.
fn lost_lines(old: &str, new: &str) -> Vec<String> {
    let new: Vec<&str> = new.lines().map(str::trim).collect();
    let is_value = |line: &str| {
        let line = line
            .strip_prefix("typeset ")
            .and_then(|rest| rest.split_once(' '))
            .map_or(line, |(_, names)| names);
        // A comment behind the value
        let behind_quotes = line.rsplit(['"', '\'', ')']).next().unwrap_or_default();
        line.starts_with("LLM_") && !behind_quotes.contains(" #")
    };
    let is_lost =
        |line: &&str| !matches!(*line, "" | "#") && !new.contains(line) && !is_value(line);
    let lines = old.lines().map(str::trim);
    lines.filter(is_lost).map(str::to_owned).collect()
}

/// The list of the app with everything that is in the zsh file
fn merge(paths: &Paths, app: &Registry, terminal: &Registry) -> Result<Changed, SyncError> {
    // A comment cannot say everything that notes can, such as special line breaks. So notes that
    // come back as the app has written them stay as they are.
    let written = import_zsh::comments_by_key(&generate(paths, app)?);
    let mut entries = terminal.entries.clone();
    for entry in &mut entries {
        let comment = written.iter().find(|(key, _)| *key == entry.key);
        if let Some(own) = app.get(&entry.key)
            && comment.is_some_and(|(_, comment)| *comment == entry.notes)
        {
            entry.notes.clone_from(&own.notes);
        }
    }

    let mut renamed = Vec::new();
    let mut former: Option<String> = None;
    for entry in &app.entries {
        // Its absence in the zsh file does not mean that somebody has removed it.
        let is_kept = !entry.runner.is_for_llm_start();
        if is_kept {
            let taken: Vec<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
            let key = free_key(&entry.key, &taken);
            if key != entry.key {
                renamed.push((entry.key.clone(), key.clone()));
            }
            // Behind the entry that was in front of it
            let index = former.as_ref().and_then(|former| {
                let position = entries.iter().position(|entry| entry.key == *former)?;
                Some(position + 1)
            });
            let entry = Entry {
                key,
                ..entry.clone()
            };
            former = Some(entry.key.clone());
            entries.insert(index.unwrap_or(0), entry);
        } else if terminal.get(&entry.key).is_some() {
            former = Some(entry.key.clone());
        }
    }

    // The zsh file cannot name a model for another program, so its default says nothing about that.
    let own_default = app.default_key.as_deref().and_then(|key| app.get(key));
    let own_default = own_default
        .filter(|entry| !entry.runner.is_for_llm_start())
        .filter(|_| export_zsh::default_key(app) == terminal.default_key.as_deref())
        .map(|entry| {
            let renamed = renamed.iter().find(|(from, _)| *from == entry.key);
            renamed.map_or(&entry.key, |(_, to)| to).clone()
        });
    let registry = Registry {
        default_key: own_default.or_else(|| terminal.default_key.clone()),
        entries,
    };
    Ok(Changed {
        renamed,
        ..registry.into()
    })
}

/// Replaces the zsh file. `expected` is what must be in it now; the result is the path of the
/// backup. After an error, the file is as it was before.
fn replace(
    paths: &Paths,
    expected: Option<&[u8]>,
    registry: &Registry,
) -> Result<Option<PathBuf>, SyncError> {
    #[cfg(test)]
    tests::assert_not_real(paths);
    let target = paths.zsh_list();
    let text = generate(paths, registry)?;
    let permissions = check_unchanged(&target, expected)?;
    if expected == Some(text.as_bytes()) {
        store_checksums(paths, &[checksum(text.as_bytes())])?;
        return Ok(None);
    }

    let pending = Pending::create(&target, text.as_bytes(), permissions)
        .map_err(|error| cannot_write(&target, &error))?;
    check(paths, pending.path(), registry)?;

    // The app's own work needs no backup: `models.toml` has everything that is in it.
    let foreign = expected.filter(|content| owner(paths, &text, content) != Owner::App);
    let backup = foreign
        .map(|content| back_up(&target, content))
        .transpose()?;

    // Stored before the file is replaced. Else, if the app ended in between, it would not know its
    // own file any more.
    let former = checksums(paths);
    let new = checksum(text.as_bytes());
    let mut both = former.clone();
    both.push(new.clone());
    store_checksums(paths, &both)?;
    #[cfg(test)]
    tests::at_the_last_moment();
    let replaced = check_unchanged(&target, expected).and_then(|_| {
        let committed = pending.commit();
        committed.map_err(|error| cannot_write(&target, &error))
    });
    if let Err(error) = replaced {
        // If this fails too, the checksum of a file that does not exist does no harm.
        let _ = store_checksums(paths, &former);
        return Err(error);
    }
    // The former checksum does no harm either.
    let _ = store_checksums(paths, &[new]);
    Ok(backup)
}

/// Permissions of the file, if it is still the expected one
fn check_unchanged(
    target: &Path,
    expected: Option<&[u8]>,
) -> Result<Option<Permissions>, SyncError> {
    let metadata = match fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return match expected {
                None => Ok(None),
                Some(_) => Err(SyncError::ChangedMeanwhile),
            };
        }
        Err(error) => return Err(cannot_write(target, &error)),
    };
    if metadata.is_symlink() {
        return Err(SyncError::SymbolicLink(target.to_owned()));
    }
    let content = fs::read(target).map_err(|error| cannot_write(target, &error))?;
    if Some(content.as_slice()) != expected {
        return Err(SyncError::ChangedMeanwhile);
    }
    Ok(Some(metadata.permissions()))
}

/// Whether zsh accepts the new file and reads exactly the values of the list from it.
fn check(paths: &Paths, file: &Path, registry: &Registry) -> Result<(), SyncError> {
    let syntax = Command::new("/bin/zsh")
        .arg("-fn")
        .arg(file)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| SyncError::Check(error.to_string()))?;
    if !syntax.status.success() || !syntax.stderr.is_empty() {
        let message = String::from_utf8_lossy(&syntax.stderr);
        return Err(SyncError::Check(message.trim().to_owned()));
    }
    let (read, notices) =
        import_zsh::read_file(file, paths).map_err(|error| SyncError::Check(error.to_string()))?;
    match compare(registry, &read, notices).first() {
        None => Ok(()),
        Some(difference) => Err(SyncError::Check(format!("{difference:?}"))),
    }
}

/// A copy next to the file, with a name that does not exist yet. Backups are never deleted here.
fn back_up(target: &Path, content: &[u8]) -> Result<PathBuf, SyncError> {
    let failed = |error: io::Error| cannot_write(target, &error);
    let now = Command::new("/bin/date")
        .arg("+%Y%m%d-%H%M%S")
        .stdin(Stdio::null())
        .output()
        .map_err(failed)?;
    let now = String::from_utf8_lossy(&now.stdout).trim().to_owned();
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let mut number = 1;
    let (path, mut file) = loop {
        let suffix = match number {
            1 => String::new(),
            number => format!("-{number}"),
        };
        let path = target.with_file_name(format!("{name}.bak.{now}{suffix}"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(cannot_write(&path, &error)),
        }
    };
    let failed = |error: io::Error| cannot_write(&path, &error);
    file.write_all(content).map_err(failed)?;
    let metadata = fs::metadata(target).map_err(failed)?;
    file.set_permissions(metadata.permissions())
        .map_err(failed)?;
    let modified = metadata.modified().map_err(failed)?;
    file.set_times(FileTimes::new().set_modified(modified))
        .map_err(failed)?;
    file.sync_all().map_err(failed)?;
    if fs::read(&path).map_err(failed)? != content {
        return Err(failed(io::Error::other("the backup is not complete")));
    }
    Ok(path)
}

/// The terminal commands remember the key of the selected model. If the new list does not have it
/// any more, `llama-serve` would start the default model, and `llm-status` would show a `?`.
///
/// So the selection goes along with a renamed entry. If the entry is gone, the default is selected,
/// which `llama-serve` would start anyway. `before` is the former zsh list.
fn keep_selection(
    paths: &Paths,
    before: Option<&Registry>,
    after: &Registry,
    renamed: &[(String, String)],
) -> Result<(), SyncError> {
    let path = paths.selected_file();
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(());
    };
    let selected = text.trim_end_matches('\n');
    let find = |key: &str| startable(after).find(|entry| entry.key == key);
    let former_of = |key: &str| before.and_then(|before| before.get(key));
    let former = former_of(selected);
    let current = find(selected);
    let is_same_model = |entry: &Entry| former.is_none_or(|former| former.runner == entry.runner);
    let renamed = renamed.iter().find(|(from, _)| from == selected);
    if renamed.is_none() && current.is_some_and(is_same_model) {
        return Ok(());
    }
    let successor = || {
        let former = former?;
        let is_new = |entry: &&Entry| {
            entry.runner == former.runner
                && former_of(&entry.key).is_none_or(|before| before.runner != entry.runner)
        };
        startable(after).filter(is_new).max_by_key(|entry| {
            let same = [
                entry.alias == former.alias,
                entry.extra_flags == former.extra_flags,
                entry.context == former.context,
            ];
            same.iter().filter(|same| **same).count()
        })
    };
    let new = match renamed.and_then(|(_, to)| find(to)).or_else(successor) {
        Some(entry) => Some(entry.key.as_str()),
        // If nobody knew the key before either, this is not the time to change it.
        None if former.is_some() && current.is_none() => export_zsh::default_key(after),
        None => None,
    };
    let Some(key) = new else {
        return Ok(());
    };
    atomic_file::write(&path, format!("{key}\n").as_bytes()).map_err(|error| SyncError::Selected {
        path,
        message: error.to_string(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;
    use crate::atomic_file::tests::full_disk_for;
    use crate::import_zsh::tests::{FIXTURE, Mac};
    use crate::registry::tests::entry;

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        static LAST_MOMENT: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    /// A test must never write into the folder with the real terminal commands.
    pub fn assert_not_real(paths: &Paths) {
        let folder = std::env::temp_dir();
        let is_inside = |folder: &Path| paths.scripts.starts_with(folder);
        assert!(is_inside(&folder) || is_inside(&folder.canonicalize().unwrap()));
        assert_ne!(paths.scripts, Paths::real().unwrap().scripts);
    }

    /// The same for every folder with models or settings. A test that deletes something calls it.
    pub fn assert_not_real_folders(paths: &Paths) {
        assert_not_real(paths);
        let real = Paths::real().unwrap();
        let folder = std::env::temp_dir().canonicalize().unwrap();
        for (own, real) in [
            (&paths.home, &real.home),
            (&paths.lmstudio_models, &real.lmstudio_models),
            (&paths.lmstudio_hub, &real.lmstudio_hub),
            (&paths.ollama_models, &real.ollama_models),
            (&paths.scripts, &real.scripts),
            (&paths.llm_serve, &real.llm_serve),
            (&paths.launch_agents, &real.launch_agents),
            (&paths.app_support, &real.app_support),
            (&paths.ollama, &real.ollama),
        ] {
            assert!(own.starts_with(&folder) && own != real, "{}", own.display());
        }
    }

    /// Between the checks and the moment in which the file is replaced
    pub fn at_the_last_moment() {
        if let Some(hook) = LAST_MOMENT.take() {
            hook();
        }
    }

    const BAK: &str = "llm-models.zsh.bak.20261223";

    /// The list of the terminal commands, imported once, and nothing taken over yet
    fn mac(list: &str) -> Mac {
        let mac = Mac::with_list(list);
        import_zsh::open(&mac.paths).unwrap();
        mac
    }

    /// The app owns the list.
    fn taken_over(registry: &Registry) -> Mac {
        let mac = Mac::with_list("");
        registry.save(&mac.paths).unwrap();
        write(&mac.paths, &look(&mac.paths).unwrap()).unwrap();
        for backup in backups(&mac) {
            fs::remove_file(backup).unwrap();
        }
        assert_eq!(state(&mac), State::Same);
        mac
    }

    fn three() -> Registry {
        let gguf = |key: &str| Entry {
            runner: Runner::LlamaCpp {
                file: format!("/models/{key}.gguf").into(),
            },
            notes: format!("about {key}"),
            ..entry(key)
        };
        Registry {
            default_key: Some("b".into()),
            entries: vec![gguf("a"), gguf("b"), mlx("m"), gguf("c")],
        }
    }

    fn mlx(key: &str) -> Entry {
        Entry {
            runner: Runner::LmStudio {
                lms_key: format!("maker/{key}"),
            },
            ..entry(key)
        }
    }

    fn state(mac: &Mac) -> State {
        look(&mac.paths).unwrap().state
    }

    fn list(mac: &Mac) -> String {
        fs::read_to_string(mac.paths.zsh_list()).unwrap()
    }

    fn app(mac: &Mac) -> Registry {
        Registry::load(&mac.paths).unwrap().unwrap()
    }

    /// What the terminal commands read, without the app's knowledge about the file
    fn terminal(mac: &Mac) -> Registry {
        let (registry, notices) = import_zsh::read(&mac.paths).unwrap();
        assert_eq!(notices, []);
        registry
    }

    fn assert_same_lists(mac: &Mac) {
        assert_eq!(state(mac), State::Same);
        let (mut app, mut terminal) = (terminal_part(&app(mac)), terminal(mac));
        for registry in [&mut app, &mut terminal] {
            // Not every note survives as a comment.
            registry.entries.iter_mut().for_each(|e| e.notes.clear());
        }
        assert_eq!(app, terminal);
    }

    fn names(mac: &Mac) -> Vec<String> {
        let entries = fs::read_dir(&mac.paths.scripts).unwrap();
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn backups(mac: &Mac) -> Vec<PathBuf> {
        let names = names(mac).into_iter();
        let backups = names.filter(|name| name.contains(".bak."));
        backups.map(|name| mac.paths.scripts.join(name)).collect()
    }

    fn select(mac: &Mac, key: &str) {
        fs::create_dir_all(&mac.paths.llm_serve).unwrap();
        fs::write(mac.paths.selected_file(), format!("{key}\n")).unwrap();
    }

    fn selected(mac: &Mac) -> String {
        let text = fs::read_to_string(mac.paths.selected_file()).unwrap();
        text.strip_suffix('\n').unwrap().to_owned()
    }

    fn save(mac: &Mac, change: &Edit) -> Result<Saved, SyncError> {
        let lock = lock(&mac.paths)?;
        edit(&lock, &mac.paths, change)
    }

    fn change(mac: &Mac, key: &str, change: impl FnOnce(&mut Entry)) -> Edit {
        let before = app(mac).get(key).unwrap().clone();
        let mut after = before.clone();
        change(&mut after);
        Edit::Change {
            before,
            after,
            is_default: false,
        }
    }

    fn write_list(mac: &Mac, text: &str) {
        fs::write(mac.paths.zsh_list(), text).unwrap();
    }

    #[test]
    fn taking_over_the_real_list() {
        let mac = mac(FIXTURE);
        let target = mac.paths.zsh_list();
        fs::set_permissions(&target, Permissions::from_mode(0o640)).unwrap();
        let modified = fs::metadata(&target).unwrap().modified().unwrap();
        fs::write(mac.paths.scripts.join(BAK), "older").unwrap();
        select(&mac, "qwen4");

        let seen = look(&mac.paths).unwrap();
        assert_eq!(seen.state, State::NotTakenOver);
        assert_eq!(seen.differences, []);
        assert_eq!(seen.to_string(), "not taken over, values identical");
        // The explanation at the beginning, one comment about the order, and a helper variable
        assert_eq!(seen.lost.len(), 10, "{:#?}", seen.lost);
        assert!(seen.lost[0].contains("Gemeinsame Modell-Registry"));
        assert!(seen.lost.iter().any(|line| line.starts_with("_Q38_DIR=")));
        assert!(seen.lost[9].starts_with("# Reihenfolge fürs Menü"));
        // Looking writes nothing.
        assert_eq!((list(&mac).as_str(), names(&mac).len()), (FIXTURE, 2));
        assert!(!mac.paths.zsh_checksum().exists());

        let backup = write(&mac.paths, &seen).unwrap().unwrap();
        assert_eq!(fs::read_to_string(&backup).unwrap(), FIXTURE);
        for file in [&backup, &target] {
            let mode = fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o640);
        }
        let metadata = fs::metadata(&backup).unwrap();
        assert_eq!(metadata.modified().unwrap(), modified);
        assert_eq!(fs::read(mac.paths.scripts.join(BAK)).unwrap(), b"older");
        assert_eq!(names(&mac).len(), 3);
        assert!(list(&mac).contains("LlmManager"));
        assert_same_lists(&mac);
        assert_eq!(selected(&mac), "qwen4");
        let stored = fs::read_to_string(mac.paths.zsh_checksum()).unwrap();
        let expected = format!("{}  llm-models.zsh\n", checksum(list(&mac).as_bytes()));
        assert_eq!(stored, expected);

        // A second time, there is nothing to do and nothing to back up.
        assert_eq!(write(&mac.paths, &look(&mac.paths).unwrap()), Ok(None));
        assert_eq!(names(&mac).len(), 3);
    }

    #[test]
    fn every_state() {
        let mac = taken_over(&three());
        let ours = list(&mac);
        assert_eq!(look(&mac.paths).unwrap().lost, [""; 0]);

        write_list(&mac, &format!("{ours}# my comment\n"));
        let seen = look(&mac.paths).unwrap();
        assert_eq!(seen.state, State::ChangedOutside);
        assert_eq!(
            (seen.differences.len(), &seen.lost[..]),
            (0, &["# my comment".to_owned()][..])
        );

        // Whoever takes the change back is not asked.
        write_list(&mac, &ours);
        assert_eq!(state(&mac), State::Same);

        write_list(&mac, "if then");
        assert!(matches!(state(&mac), State::Unreadable(_)));
        assert!(!look(&mac.paths).unwrap().can_adopt());
        fs::remove_file(mac.paths.zsh_list()).unwrap();
        assert_eq!(state(&mac), State::Missing);
        fs::create_dir(mac.paths.zsh_list()).unwrap();
        assert!(matches!(state(&mac), State::Unreadable(_)));
        fs::remove_dir(mac.paths.zsh_list()).unwrap();

        // Somebody edits the list of the app with an editor.
        write_list(&mac, &ours);
        let mut newer = three();
        newer.entries[0].context = 8192;
        newer.save(&mac.paths).unwrap();
        let seen = look(&mac.paths).unwrap();
        assert_eq!(seen.state, State::Behind);
        assert_eq!(seen.differences.len(), 1);
        assert_eq!(write(&mac.paths, &seen), Ok(None));
        assert_same_lists(&mac);

        // Nobody needs a list without entries.
        fs::remove_file(mac.paths.zsh_list()).unwrap();
        let only_mlx = Registry {
            default_key: None,
            entries: vec![mlx("m")],
        };
        only_mlx.save(&mac.paths).unwrap();
        assert_eq!(state(&mac), State::Same);
        fs::remove_file(mac.paths.models_file()).unwrap();
        assert_eq!(state(&mac), State::Same);
        // But the list of the app must not be missing if there is one.
        write_list(&mac, &ours);
        assert!(matches!(look(&mac.paths), Err(SyncError::List(_))));
    }

    #[test]
    fn differences_in_every_field() {
        let mac = taken_over(&three());
        let text = list(&mac)
            .replace("/models/a.gguf", "/models/other.gguf")
            .replace("LLM_ALIAS[a]='a-alias'", "LLM_ALIAS[a]=x")
            .replace("LLM_CTX[a]='65536'", "LLM_CTX[a]=1")
            .replace("LLM_EXTRA[a]=''", "LLM_EXTRA[a]='-x 1'")
            .replace("LLM_DESC[a]=''", "LLM_DESC[a]=y")
            .replace("('a' 'b' 'c')", "(d b a gone)")
            .replace("LLM_DEFAULT_KEY='b'", "LLM_DEFAULT_KEY=a")
            + "LLM_GGUF[d]=/d; LLM_CTX[d]=1\nunset 'LLM_GGUF[c]'\n";
        write_list(&mac, &text);
        let seen = look(&mac.paths).unwrap();
        assert_eq!(seen.state, State::ChangedOutside);
        let value = |field, app: &str, terminal: &str| Difference::Value {
            key: "a".into(),
            field,
            app: app.into(),
            terminal: terminal.into(),
        };
        let keys = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect();
        assert_eq!(
            seen.differences,
            [
                value(Field::File, "/models/a.gguf", "/models/other.gguf"),
                value(Field::Alias, "a-alias", "x"),
                value(Field::Context, "65536", "1"),
                value(Field::Flags, "", "-x 1"),
                value(Field::Description, "", "y"),
                Difference::OnlyInApp("c".into()),
                Difference::OnlyInTerminal("d".into()),
                Difference::Order {
                    app: keys(&["a", "b", "c"]),
                    terminal: keys(&["d", "b", "a"]),
                },
                Difference::Default {
                    app: Some("b".into()),
                    terminal: Some("a".into()),
                },
                Difference::Notice(Notice::NoEntry("gone".into())),
            ]
        );
        assert_eq!(seen.to_string(), "changed outside the app, 10 differences");
    }

    #[test]
    fn a_change_outside_with_both_choices() {
        let changed = |mac: &Mac| {
            let text = list(mac)
                .replace("LLM_CTX[a]='65536'", "LLM_CTX[a]=8192")
                .replace("# about c", "# new comment");
            write_list(mac, &text);
            select(mac, "a");
            text
        };
        // The list of the app wins.
        let mac = taken_over(&three());
        let text = changed(&mac);
        let backup = write(&mac.paths, &look(&mac.paths).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(backup.unwrap()).unwrap(), text);
        assert_eq!(app(&mac), three());
        assert_same_lists(&mac);

        // The change wins, and the entry for LM Studio stays where it is.
        let mac = taken_over(&three());
        let text = changed(&mac);
        let backup = adopt(&mac.paths, &look(&mac.paths).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(backup.unwrap()).unwrap(), text);
        let mut expected = three();
        expected.entries[0].context = 8192;
        expected.entries[3].notes = "new comment".into();
        assert_eq!(app(&mac), expected);
        assert_same_lists(&mac);
        assert_eq!(selected(&mac), "a");
    }

    fn in_splash(key: &str) -> Entry {
        Entry {
            runner: Runner::Splash {
                file: format!("/models/{key}.gguf").into(),
            },
            ..entry(key)
        }
    }

    #[test]
    fn entries_for_other_programs_survive_everything() {
        survives(mlx);
        survives(in_splash);
    }

    /// `other` makes an entry that `llm-start` cannot start.
    fn survives(other: fn(&str) -> Entry) {
        let start = Registry {
            default_key: Some("m".into()),
            entries: vec![
                other("first"),
                entry("a"),
                other("m"),
                entry("b"),
                other("last"),
            ],
        };
        let keys = |mac: &Mac| -> Vec<String> {
            let entries = app(mac).entries;
            entries.into_iter().map(|entry| entry.key).collect()
        };
        // `b` is gone, `m` is a new GGUF entry, and `a` is still the default there.
        let mac = taken_over(&start);
        let text = list(&mac)
            .replace("LLM_GGUF[b]", "LLM_GGUF[m]")
            .replace("LLM_CTX[b]", "LLM_CTX[m]")
            .replace("('a' 'b')", "(m a)");
        write_list(&mac, &text);
        adopt(&mac.paths, &look(&mac.paths).unwrap()).unwrap();
        assert_eq!(keys(&mac), ["first", "m", "a", "m-2", "last"]);
        let registry = app(&mac);
        let moved = registry.get("m-2").unwrap();
        assert_eq!(
            (&moved.runner, &moved.alias),
            (&other("m").runner, &other("m").alias)
        );
        // The default model in the other program is still the same one.
        assert_eq!(registry.default_key.as_deref(), Some("m-2"));
        assert_same_lists(&mac);

        // A new default in the zsh file counts.
        let mac = taken_over(&start);
        let text = list(&mac).replace("LLM_DEFAULT_KEY='a'", "LLM_DEFAULT_KEY=b");
        write_list(&mac, &text);
        adopt(&mac.paths, &look(&mac.paths).unwrap()).unwrap();
        assert_eq!(app(&mac).default_key.as_deref(), Some("b"));
        assert_eq!(keys(&mac), ["first", "a", "m", "b", "last"]);
    }

    #[test]
    fn notes_that_are_no_comments_come_back_unchanged() {
        let mut registry = three();
        registry.entries[0].notes = "one\u{2028}two  \n\n\n three\r\n".into();
        let mac = taken_over(&registry);
        write_list(
            &mac,
            &list(&mac).replace("LLM_CTX[b]='65536'", "LLM_CTX[b]=1"),
        );
        adopt(&mac.paths, &look(&mac.paths).unwrap()).unwrap();
        registry.entries[1].context = 1;
        assert_eq!(app(&mac), registry);
    }

    #[test]
    fn a_backup_never_replaces_another_one() {
        let mac = mac(FIXTURE);
        // Every name that is possible in the next seconds is already taken.
        let mut taken = Vec::new();
        // Asked only once. Else a second that passes in between would leave a gap.
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let now = now.unwrap().as_secs();
        for second in now..now + 20 {
            let output = Command::new("/bin/date")
                .args(["-r", &second.to_string(), "+%Y%m%d-%H%M%S"])
                .output()
                .unwrap();
            let time = String::from_utf8(output.stdout).unwrap();
            let name = format!("llm-models.zsh.bak.{}", time.trim());
            let path = mac.paths.scripts.join(name);
            fs::write(&path, "taken").unwrap();
            taken.push(path);
        }
        let backup = write(&mac.paths, &look(&mac.paths).unwrap());
        let backup = backup.unwrap().unwrap();
        assert!(
            backup.to_string_lossy().ends_with("-2"),
            "{}",
            backup.display()
        );
        assert_eq!(fs::read_to_string(backup).unwrap(), FIXTURE);
        for path in taken {
            assert_eq!(fs::read(path).unwrap(), b"taken");
        }
    }

    /// Whatever fails: the zsh file is the old one, there is no leftover, and the state is right.
    #[test]
    fn a_folder_that_cannot_be_written() {
        let mac = mac(FIXTURE);
        let folder = |mode| {
            fs::set_permissions(&mac.paths.scripts, Permissions::from_mode(mode)).unwrap();
        };
        let seen = look(&mac.paths).unwrap();
        folder(0o555);
        let result = write(&mac.paths, &seen);
        folder(0o755);
        assert!(matches!(result, Err(SyncError::Write { .. })), "{result:?}");
        assert_eq!((list(&mac).as_str(), names(&mac).len()), (FIXTURE, 1));
        assert_eq!(state(&mac), State::NotTakenOver);

        // A change of the user is not lost, and trying again helps.
        write(&mac.paths, &seen).unwrap();
        let count = names(&mac).len();
        folder(0o555);
        let edit = change(&mac, "qwen4", |entry| entry.description = "new".into());
        let saved = save(&mac, &edit).unwrap();
        folder(0o755);
        assert!(matches!(
            saved.terminal,
            Terminal::Failed(SyncError::Write { .. })
        ));
        assert_eq!(app(&mac).get("qwen4").unwrap().description, "new");
        let seen = look(&mac.paths).unwrap();
        assert_eq!((&seen.state, seen.differences.len()), (&State::Behind, 1));
        assert_eq!(write(&mac.paths, &seen), Ok(None));
        assert_same_lists(&mac);
        assert_eq!(names(&mac).len(), count);
    }

    #[test]
    fn a_full_disk() {
        let mac = taken_over(&three());
        let ours = list(&mac);
        let edit = || change(&mac, "a", |entry| entry.description += "x");
        for name in ["llm-models.zsh", "llm-models.zsh.sha256"] {
            full_disk_for(Some(name));
            let saved = save(&mac, &edit()).unwrap();
            full_disk_for(None);
            assert!(matches!(
                saved.terminal,
                Terminal::Failed(SyncError::Write { .. })
            ));
            assert_eq!((list(&mac), names(&mac).len()), (ours.clone(), 1), "{name}");
            assert_eq!(state(&mac), State::Behind);
        }
        // Nothing has happened at all if the first step fails.
        let before = app(&mac);
        full_disk_for(Some("models.toml"));
        let result = save(&mac, &edit());
        full_disk_for(None);
        assert!(matches!(result, Err(SyncError::List(_))), "{result:?}");
        assert_eq!((list(&mac), app(&mac)), (ours, before));

        // The same for taking over a change
        write_list(
            &mac,
            &(list(&mac).replace("about a", "about x") + "# end\n"),
        );
        let text = list(&mac);
        let seen = look(&mac.paths).unwrap();
        full_disk_for(Some("llm-models.zsh"));
        let result = adopt(&mac.paths, &seen);
        full_disk_for(None);
        assert!(matches!(result, Err(SyncError::OnlyApp(_))), "{result:?}");
        assert_eq!((list(&mac), state(&mac)), (text, State::ChangedOutside));
        assert_eq!(app(&mac).entries[0].notes, "about x");

        // The list is written, only the selection is not.
        let mac = taken_over(&three());
        select(&mac, "a");
        full_disk_for(Some("selected"));
        let saved = save(&mac, &change(&mac, "a", |entry| entry.key = "z".into()));
        full_disk_for(None);
        let terminal = saved.unwrap().terminal;
        assert!(matches!(
            terminal,
            Terminal::Failed(SyncError::Selected { .. })
        ));
        assert_same_lists(&mac);
        assert_eq!(selected(&mac), "a");
    }

    #[test]
    fn a_symbolic_link_is_not_replaced() {
        let mac = mac(FIXTURE);
        let real = mac.root.path().join("real.zsh");
        fs::rename(mac.paths.zsh_list(), &real).unwrap();
        symlink(&real, mac.paths.zsh_list()).unwrap();
        let seen = look(&mac.paths).unwrap();
        assert_eq!(seen.state, State::NotTakenOver);
        let link = Err(SyncError::SymbolicLink(mac.paths.zsh_list()));
        assert_eq!(write(&mac.paths, &seen), link);
        assert_eq!(fs::read_to_string(&real).unwrap(), FIXTURE);
        assert_eq!((names(&mac).len(), list(&mac).as_str()), (1, FIXTURE));
        // Also if it leads nowhere
        fs::remove_file(&real).unwrap();
        let seen = look(&mac.paths).unwrap();
        assert_eq!(seen.state, State::Missing);
        assert_eq!(write(&mac.paths, &seen), link);
        assert!(!real.exists());
    }

    #[test]
    fn a_change_in_the_meantime_is_never_overwritten() {
        let meanwhile = SyncError::ChangedMeanwhile;
        // Between the look and the click
        let mac1 = mac(FIXTURE);
        let seen = look(&mac1.paths).unwrap();
        write_list(&mac1, "# new\n");
        assert_eq!(write(&mac1.paths, &seen), Err(meanwhile.clone()));
        assert_eq!(adopt(&mac1.paths, &seen), Err(meanwhile.clone()));
        assert_eq!((list(&mac1).as_str(), names(&mac1).len()), ("# new\n", 1));
        fs::remove_file(mac1.paths.zsh_list()).unwrap();
        assert_eq!(write(&mac1.paths, &seen), Err(meanwhile.clone()));
        let missing = look(&mac1.paths).unwrap();
        write_list(&mac1, "# again\n");
        assert_eq!(write(&mac1.paths, &missing), Err(meanwhile.clone()));
        assert_eq!(list(&mac1), "# again\n");

        // The list of the app is another one than the one that the user has seen.
        let mac2 = mac(FIXTURE);
        let seen = look(&mac2.paths).unwrap();
        let edit = change(&mac2, "qwen4", |entry| entry.context = 8192);
        assert_eq!(save(&mac2, &edit).unwrap().terminal, Terminal::NotOurs);
        assert_eq!(write(&mac2.paths, &seen), Err(meanwhile.clone()));
        assert_eq!(adopt(&mac2.paths, &seen), Err(meanwhile.clone()));
        assert_eq!(app(&mac2).get("qwen4").unwrap().context, 8192);
        assert_eq!(list(&mac2), FIXTURE);
        // Two windows change the same entry.
        assert_eq!(save(&mac2, &edit), Err(EditError::ChangedMeanwhile.into()));

        // After all checks, right before the file is replaced
        let mac3 = taken_over(&three());
        let path = mac3.paths.zsh_list();
        let last = format!("{}# last\n", list(&mac3));
        let text = last.clone();
        LAST_MOMENT.set(Some(Box::new(move || fs::write(path, text).unwrap())));
        let edit = change(&mac3, "a", |entry| entry.context = 8192);
        let saved = save(&mac3, &edit).unwrap();
        assert_eq!(saved.terminal, Terminal::Failed(meanwhile));
        assert_eq!((list(&mac3), names(&mac3).len()), (last, 1));
        assert_eq!(state(&mac3), State::ChangedOutside);
        assert_eq!(app(&mac3).entries[0].context, 8192);
    }

    #[test]
    fn every_edit_reaches_both_files() {
        let mac = taken_over(&three());
        let new = Entry {
            extra_flags: vec!["--cache-ram".into(), "1024".into()],
            description: "it's $(new)".into(),
            ..entry("new")
        };
        let edits: [&dyn Fn() -> Edit; 8] = [
            &|| Edit::Add {
                entry: new.clone(),
                is_default: false,
            },
            &|| change(&mac, "a", |entry| entry.context = 8192),
            &|| change(&mac, "a", |entry| entry.key = "z".into()),
            &|| change(&mac, "b", |entry| entry.key = "bb".into()),
            &|| Edit::MoveUp("new".into()),
            &|| Edit::MoveUp("new".into()),
            &|| Edit::MakeDefault("new".into()),
            &|| Edit::Remove(app(&mac).get("bb").unwrap().clone()),
        ];
        let mut texts = vec![list(&mac)];
        for edit in edits {
            let edit = edit();
            let saved = save(&mac, &edit).unwrap();
            // The second step up only passes the entry for LM Studio.
            let is_mlx_only = matches!(edit, Edit::MoveUp(_)) && texts.len() == 6;
            let expected = if is_mlx_only {
                Terminal::NotConcerned
            } else {
                Terminal::Written
            };
            assert_eq!(saved.terminal, expected, "{edit:?}");
            assert_eq!(saved.registry, app(&mac));
            assert_same_lists(&mac);
            texts.push(list(&mac));
        }
        let keys: Vec<String> = app(&mac).entries.into_iter().map(|e| e.key).collect();
        assert_eq!(keys, ["z", "new", "m", "c"]);
        assert_eq!(terminal(&mac).default_key.as_deref(), Some("new"));
        // The app's own versions need no backup.
        assert_eq!(names(&mac), ["llm-models.zsh"]);

        let mlx = change(&mac, "m", |entry| entry.context = 1);
        assert_eq!(save(&mac, &mlx).unwrap().terminal, Terminal::NotConcerned);
    }

    #[test]
    fn a_list_of_somebody_else_is_not_touched_by_an_edit() {
        let mac = mac(FIXTURE);
        select(&mac, "qwen4");
        let edit = change(&mac, "qwen4", |entry| entry.key = "q4".into());
        assert_eq!(save(&mac, &edit).unwrap().terminal, Terminal::NotOurs);
        assert_eq!((list(&mac).as_str(), names(&mac).len()), (FIXTURE, 1));
        // The terminal commands still have the old key.
        assert_eq!(selected(&mac), "qwen4");
        assert_eq!(state(&mac), State::NotTakenOver);
        // From now on, they have the new one, and the selection follows.
        write(&mac.paths, &look(&mac.paths).unwrap()).unwrap();
        assert_eq!(selected(&mac), "q4");

        fs::remove_file(mac.paths.zsh_list()).unwrap();
        let edit = change(&mac, "q4", |entry| entry.context = 1);
        assert_eq!(save(&mac, &edit).unwrap().terminal, Terminal::NotOurs);
        assert!(!mac.paths.zsh_list().exists());
        let missing = look(&mac.paths).unwrap();
        assert_eq!(missing.state, State::Missing);
        assert_eq!(write(&mac.paths, &missing), Ok(None));
        assert_same_lists(&mac);
    }

    #[test]
    fn the_selected_key_always_exists() {
        let with_selected = |key: &str| {
            let mac = taken_over(&three());
            select(&mac, key);
            mac
        };
        let mac = with_selected("a");
        save(&mac, &change(&mac, "a", |entry| entry.key = "z".into())).unwrap();
        assert_eq!(selected(&mac), "z");
        // Another entry gets the former key.
        save(&mac, &change(&mac, "c", |entry| entry.key = "a".into())).unwrap();
        assert_eq!(selected(&mac), "z");
        save(&mac, &Edit::Remove(app(&mac).get("z").unwrap().clone())).unwrap();
        assert_eq!(selected(&mac), "b");

        // Without a selection, or with one that never existed, there is nothing to keep.
        let mac = with_selected("unknown");
        save(&mac, &change(&mac, "a", |entry| entry.key = "z".into())).unwrap();
        assert_eq!(selected(&mac), "unknown");
        fs::remove_file(mac.paths.selected_file()).unwrap();
        save(&mac, &change(&mac, "z", |entry| entry.key = "a".into())).unwrap();
        assert!(!mac.paths.selected_file().exists());

        // The rename itself could not be written, only the change after it.
        let mac = with_selected("a");
        full_disk_for(Some("llm-models.zsh"));
        save(&mac, &change(&mac, "a", |entry| entry.key = "z".into())).unwrap();
        full_disk_for(None);
        assert_eq!(selected(&mac), "a");
        save(&mac, &change(&mac, "c", |entry| entry.context = 1)).unwrap();
        assert_eq!(selected(&mac), "z");

        // Two entries have changed their keys before the list is taken over.
        let mac = with_selected("a");
        write_list(&mac, &format!("{}# by hand\n", list(&mac)));
        for (from, to) in [("a", "x"), ("c", "a"), ("x", "c")] {
            save(&mac, &change(&mac, from, |entry| entry.key = to.into())).unwrap();
        }
        write(&mac.paths, &look(&mac.paths).unwrap()).unwrap();
        assert_eq!(selected(&mac), "c");
        assert_eq!(
            app(&mac).get("c").unwrap().runner,
            three().entries[0].runner
        );
    }

    #[test]
    fn one_change_at_a_time() {
        let mac = taken_over(&three());
        let held = control::lock(&mac.paths).unwrap();
        let edit = Edit::MakeDefault("a".into());
        assert_eq!(save(&mac, &edit), Err(SyncError::Busy));
        assert_eq!(app(&mac), three());
        let paths = mac.paths.clone();
        thread::scope(|scope| {
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(200));
                drop(held);
            });
            let lock = lock(&paths).unwrap();
            edit_ok(&lock, &paths, &edit);
        });
    }

    fn edit_ok(lock: &Lock, paths: &Paths, change: &Edit) {
        assert_eq!(
            edit(lock, paths, change).unwrap().terminal,
            Terminal::Written
        );
    }

    #[test]
    fn a_wrong_file_does_not_pass_the_check() {
        let mac = taken_over(&three());
        let file = mac.root.path().join("new.zsh");
        let good = list(&mac);
        let result = |text: &str| {
            fs::write(&file, text).unwrap();
            check(&mac.paths, &file, &three())
        };
        assert_eq!(result(&good), Ok(()));
        for bad in [
            good.replace("LLM_CTX[a]='65536'", "LLM_CTX[a]='6553'"),
            good.replace("LLM_CTX[a]='65536'", "LLM_CTX[a]='65536"),
            good.replace("'a' 'b' 'c'", "'b' 'a' 'c'"),
            good.replace("LLM_DEFAULT_KEY='b'", "LLM_DEFAULT_KEY='a'"),
            good.replace("LLM_STATE_FILE='", "LLM_STATE_FILE='/x"),
            good[..good.len() / 2].to_owned(),
        ] {
            assert!(matches!(result(&bad), Err(SyncError::Check(_))), "{bad}");
        }
    }

    /// Everything that a person or a program can put into a field, in random order
    #[test]
    fn random_input_never_becomes_code() {
        const PARTS: [&str; 46] = [
            "$(touch hacked)",
            "`touch hacked`",
            "$((1+1))",
            "${HOME}",
            "$HOME",
            "$'\\n'",
            "'",
            "''",
            "\"",
            "\\",
            "\\\\",
            "\n",
            "\r\n",
            "\t",
            " ",
            "  ",
            "~",
            "~root",
            "=ls",
            "=(ls)",
            "<(ls)",
            ">hacked",
            "|touch hacked",
            "&& touch hacked",
            "; touch hacked;",
            "&",
            "*",
            "**/*",
            "?",
            "[a-z]",
            "{a,b}",
            "!!",
            "!touch",
            "^a^b",
            "#",
            " # x",
            "-",
            "--",
            "-rf",
            "]=",
            "(",
            ")",
            "ä€",
            "🚀",
            "\u{2028}",
            "\u{1b}[31m",
        ];
        let seed = fastrand::u64(..);
        let mut random = fastrand::Rng::with_seed(seed);
        let mut text = |spaces: bool| -> String {
            let parts = (0..random.usize(0..6)).map(|_| PARTS[random.usize(0..PARTS.len())]);
            let text: String = parts.collect();
            let is_bad = |c: char| !spaces && (c.is_whitespace() || c.is_control());
            text.replace(is_bad, "")
        };
        for _ in 0..4 {
            let entries: Vec<Entry> = (0..60)
                .map(|index| Entry {
                    runner: Runner::LlamaCpp {
                        file: format!("/{}", text(true)).into(),
                    },
                    alias: text(true),
                    extra_flags: (0..3)
                        .map(|_| text(false))
                        .filter(|flag| !flag.is_empty())
                        .collect(),
                    description: text(true),
                    notes: text(true),
                    ..entry(&format!("k{index}"))
                })
                .collect();
            let registry = Registry {
                default_key: Some("k7".into()),
                entries,
            };
            let mac = Mac::with_list("");
            registry.save(&mac.paths).unwrap();
            assert_eq!(app(&mac), registry, "seed {seed}");
            write(&mac.paths, &look(&mac.paths).unwrap())
                .unwrap_or_else(|error| panic!("seed {seed}: {error}"));
            assert_same_lists(&mac);
            // Nor does a change back and forth change anything.
            write_list(&mac, &format!("{}\n", list(&mac)));
            let seen = look(&mac.paths).unwrap();
            assert_eq!(seen.differences, [], "seed {seed}");
            adopt(&mac.paths, &seen).unwrap();
            assert_eq!(app(&mac), registry, "seed {seed}");
            for folder in [Path::new("."), mac.root.path(), &mac.paths.scripts] {
                assert!(!folder.join("hacked").exists(), "seed {seed}");
            }
        }
    }

    /// Programs that only write down how they were called. Together with `PATH`, nothing real can
    /// be reached.
    fn fake_programs(mac: &Mac) -> PathBuf {
        let folder = mac.root.path().join("fakes");
        fs::create_dir(&folder).unwrap();
        for name in [
            "launchctl",
            "hermes",
            "curl",
            "sudo",
            "lms",
            "brew",
            "llama-server",
            "pgrep",
            "open",
        ] {
            let path = folder.join(name);
            let script = "#!/bin/sh\necho \"${0##*/}\" >> \"${0%/*}/calls\"\n\
                [ \"${0##*/}\" = llama-server ] && printf '<%s>' \"$@\"\nexit 0\n";
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        }
        folder
    }

    /// Runs a copy of a terminal command and returns what it prints.
    fn run(mac: &Mac, fakes: &Path, name: &str, arguments: &[&str]) -> String {
        let output = Command::new("/bin/zsh")
            .arg("-f")
            .arg(mac.paths.scripts.join(name))
            .args(arguments)
            .env_clear()
            .env("HOME", mac.root.path())
            .env("PATH", format!("{}:/usr/bin:/bin", fakes.display()))
            .env("LANG", "de_DE.UTF-8")
            .current_dir(mac.root.path())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap() + &String::from_utf8_lossy(&output.stderr)
    }

    /// `llm-start -l`, and everything that llama-server gets, for every model
    fn answers(mac: &Mac, fakes: &Path) -> Vec<String> {
        let mut answers = vec![run(mac, fakes, "llm-start", &["-l"])];
        for entry in terminal(mac).entries {
            select(mac, &entry.key);
            answers.push(run(mac, fakes, "llama-serve", &[]));
        }
        answers
    }

    /// The parts of the terminal commands that use the list
    const LLM_START: &str = r#"set -uo pipefail
source "${0:A:h}/llm-models.zsh"
for k in "${LLM_ORDER[@]}"; do
    mark=" "
    [[ -f "${LLM_GGUF[$k]}" ]] || mark="✗"
    printf "  %s %-9s %s\n" "$mark" "$k" "${LLM_DESC[$k]}"
done
"#;
    const LLAMA_SERVE: &str = r#"set -euo pipefail
source "${0:A:h}/llm-models.zsh"
KEY="$(< "$LLM_STATE_FILE")"
echo "Modell: $KEY (${LLM_ALIAS[$KEY]}), ctx=${LLM_CTX[$KEY]}"
exec llama-server -m "${LLM_GGUF[$KEY]}" --alias "${LLM_ALIAS[$KEY]}" -c "${LLM_CTX[$KEY]}" ${=LLM_EXTRA[$KEY]}
"#;

    fn check_terminal_commands(mac: &Mac) {
        for entry in terminal(mac).entries {
            let Runner::LlamaCpp { file } = entry.runner else {
                panic!()
            };
            // All but one are downloaded.
            if entry.key != "qwen3.5" {
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, "x").unwrap();
            }
        }
        let fakes = fake_programs(mac);
        let before = answers(mac, &fakes);
        assert!(before[0].contains("✗ qwen3.5"), "{}", before[0]);
        assert!(before[0].contains("qwen3.8-mtp"));
        let mtp = before.last().unwrap();
        assert!(mtp.contains("<--spec-draft-n-max><3>"), "{mtp}");

        write(&mac.paths, &look(&mac.paths).unwrap()).unwrap();
        assert!(list(mac).contains("LlmManager"));
        assert_eq!(answers(mac, &fakes), before);

        // An edit reaches the terminal, also with characters that zsh knows.
        let text = "it's `new` $(touch hacked) %s";
        let edit = change(mac, "qwen3.8-mtp", |entry| entry.description = text.into());
        assert_eq!(save(mac, &edit).unwrap().terminal, Terminal::Written);
        assert!(run(mac, &fakes, "llm-start", &["-l"]).contains(&format!("qwen3.8-mtp {text}")));
        assert!(!mac.root.path().join("hacked").exists());

        let calls = fs::read_to_string(fakes.join("calls")).unwrap();
        assert!(calls.lines().all(|name| name == "llama-server"), "{calls}");
    }

    #[test]
    fn the_terminal_commands_see_no_difference() {
        let mac = mac(FIXTURE);
        for (name, text) in [("llm-start", LLM_START), ("llama-serve", LLAMA_SERVE)] {
            fs::write(mac.paths.scripts.join(name), text).unwrap();
        }
        check_terminal_commands(&mac);
    }

    /// The same with copies of the real commands and the real list. They are only read here.
    #[test]
    #[ignore = "needs the terminal commands of this Mac"]
    fn the_real_terminal_commands_see_no_difference() {
        let real = Paths::real().unwrap();
        let mac = mac(&fs::read_to_string(real.zsh_list()).unwrap());
        for name in ["llm-start", "llama-serve", "llm-status", "llm-stop"] {
            fs::copy(real.scripts.join(name), mac.paths.scripts.join(name)).unwrap();
        }
        check_terminal_commands(&mac);
    }
}
