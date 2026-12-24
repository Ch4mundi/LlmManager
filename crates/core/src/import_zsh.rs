//! Fills the model list once from `llm-models.zsh`, the list of the terminal commands.
//!
//! The file is a script with variables such as `$HOME`, so zsh itself evaluates it, exactly like
//! the terminal commands do. Only the comments are read as text. The file is never changed here.

use std::collections::HashSet;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{fs, thread};

use crate::paths::Paths;
use crate::registry::{Entry, Registry, RegistryError, Runner};

const TIMEOUT: Duration = Duration::from_secs(10);
/// The real list has 2 KB.
const MAX_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;

/// Prints all values, each followed by a zero byte. The path of the list is an argument and never
/// part of this text. What the list itself prints goes to stderr, so it cannot be mixed up with
/// the values, and `emulate` undoes options that the list may have set.
const SCRIPT: &str = r#"
__llm_manager_print() {
    emulate -L zsh
    local name key
    for name in LLM_GGUF LLM_ALIAS LLM_CTX LLM_EXTRA LLM_DESC; do
        [[ ${(Pt)name} == association* ]] || { print -u2 "$name is not an associative array"; return 3 }
    done
    [[ ${(t)LLM_ORDER} == array* ]] || { print -u2 "LLM_ORDER is not an array"; return 3 }
    local -a keys=(${(k)LLM_GGUF})
    print -rN -- llm-models "$LLM_DEFAULT_KEY" "$LLM_STATE_FILE"
    print -rN -- $#LLM_ORDER "${LLM_ORDER[@]}" $#keys
    for key in "${keys[@]}"; do
        print -rN -- "$key" "${LLM_GGUF[$key]}" "${LLM_ALIAS[$key]}" "${LLM_CTX[$key]}" \
            "${LLM_EXTRA[$key]}" "${LLM_DESC[$key]}"
    done
    print -rN -- end
}
source "$1" >&2 && __llm_manager_print
"#;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error("cannot read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("{} is not valid UTF-8 text", path.display())]
    NotText { path: PathBuf },
    #[error("cannot start zsh: {0}")]
    Start(io::Error),
    #[error("zsh did not finish reading {} in time", path.display())]
    Timeout { path: PathBuf },
    #[error("zsh cannot read {}: {message}", path.display())]
    Failed { path: PathBuf, message: String },
    #[error("zsh returned something unexpected for {}: {detail}", path.display())]
    Unexpected { path: PathBuf, detail: &'static str },
    #[error("{key}: the context \"{value}\" is not a number")]
    Context { key: String, value: String },
}

/// Something in the zsh list that was not taken over as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// Listed in `LLM_ORDER`, but there is no file for it. The entry was left out.
    NoEntry(String),
    /// Not listed in `LLM_ORDER`. The entry was added at the end.
    NotInOrder(String),
    /// `LLM_DEFAULT_KEY` names no entry, so there is no default model now.
    UnknownDefault(String),
    /// `LLM_STATE_FILE` is not the usual file. The app only uses the usual one.
    OtherStateFile(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub registry: Registry,
    /// Set if the list was imported just now
    pub imported: Option<Vec<Notice>>,
}

/// Opens the app's model list. If there is none yet, it is created from the zsh list; if there is
/// no zsh list either, the result is empty and nothing is written.
pub fn open(paths: &Paths) -> Result<Opened, ImportError> {
    if let Some(registry) = Registry::load(paths)? {
        return Ok(Opened {
            registry,
            imported: None,
        });
    }
    let list = paths.zsh_list();
    if let Err(error) = fs::metadata(&list) {
        return match error.kind() {
            io::ErrorKind::NotFound => Ok(Opened {
                registry: Registry::default(),
                imported: None,
            }),
            _ => Err(ImportError::Read {
                path: list,
                source: error,
            }),
        };
    }
    let (registry, notices) = import(paths, TIMEOUT)?;
    registry.save(paths)?;
    Ok(Opened {
        registry,
        imported: Some(notices),
    })
}

/// The list as `llama-serve` sees it right now. Writes nothing.
pub(crate) fn read(paths: &Paths) -> Result<(Registry, Vec<Notice>), ImportError> {
    import(paths, TIMEOUT)
}

/// The same for a list that is not in its place yet.
pub(crate) fn read_file(
    path: &Path,
    paths: &Paths,
) -> Result<(Registry, Vec<Notice>), ImportError> {
    import_file(path.to_owned(), paths, TIMEOUT)
}

fn import(paths: &Paths, timeout: Duration) -> Result<(Registry, Vec<Notice>), ImportError> {
    import_file(paths.zsh_list(), paths, timeout)
}

fn import_file(
    path: PathBuf,
    paths: &Paths,
    timeout: Duration,
) -> Result<(Registry, Vec<Notice>), ImportError> {
    let bytes = fs::read(&path).map_err(|source| ImportError::Read {
        path: path.clone(),
        source,
    })?;
    let text = String::from_utf8(bytes).map_err(|_| ImportError::NotText { path: path.clone() })?;
    let comments = comments_by_key(&text);
    let values = evaluate(&path, &paths.home, timeout)?;

    let mut notices = Vec::new();
    let mut raw = values.entries;
    let mut ordered = Vec::new();
    let mut seen = HashSet::new();
    for key in values.order {
        match raw.iter().position(|entry| entry.key == key) {
            Some(index) => ordered.push(raw.swap_remove(index)),
            None if seen.contains(&key) => {}
            None => notices.push(Notice::NoEntry(key.clone())),
        }
        seen.insert(key);
    }
    // zsh gives the rest in no useful order.
    raw.sort_by_key(|entry| {
        let position = comments.iter().position(|(key, _)| *key == entry.key);
        (position.unwrap_or(usize::MAX), entry.key.clone())
    });
    notices.extend(
        raw.iter()
            .map(|entry| Notice::NotInOrder(entry.key.clone())),
    );
    ordered.extend(raw);

    let entries: Vec<Entry> = ordered
        .into_iter()
        .map(|raw| to_entry(raw, &comments))
        .collect::<Result<_, _>>()?;
    let default_key = Some(values.default_key).filter(|key| !key.is_empty());
    let known = |key: &String| entries.iter().any(|entry| entry.key == *key);
    if let Some(key) = default_key.iter().find(|key| !known(key)) {
        notices.push(Notice::UnknownDefault(key.clone()));
    }
    let state_file = PathBuf::from(values.state_file);
    if state_file != paths.selected_file() {
        notices.push(Notice::OtherStateFile(state_file));
    }
    let registry = Registry {
        default_key: default_key.filter(known),
        entries,
    };
    Ok((registry, notices))
}

fn to_entry(raw: RawEntry, comments: &[(String, String)]) -> Result<Entry, ImportError> {
    let notes = comments.iter().find(|(key, _)| *key == raw.key);
    let context = match raw.context.trim().parse() {
        Ok(context) => context,
        Err(_) => {
            return Err(ImportError::Context {
                key: raw.key,
                value: raw.context,
            });
        }
    };
    Ok(Entry {
        runner: Runner::LlamaCpp {
            file: raw.file.into(),
        },
        alias: raw.alias,
        context,
        // The characters at which llama-serve splits the flags
        extra_flags: raw
            .extra
            .split([' ', '\t', '\n'])
            .filter(|flag| !flag.is_empty())
            .map(str::to_owned)
            .collect(),
        description: raw.description,
        notes: notes.map(|(_, notes)| notes.clone()).unwrap_or_default(),
        key: raw.key,
    })
}

/// The comments that belong to each key, in the order of the file: all comments since the
/// previous entry, also if a helper variable is in between, and those between its own lines.
///
/// Comments in front of the general settings (`typeset`, `LLM_ORDER` and so on) explain the file
/// format and belong to no model.
pub(crate) fn comments_by_key(text: &str) -> Vec<(String, String)> {
    let mut by_key: Vec<(String, Vec<&str>)> = Vec::new();
    let mut waiting: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(comment) = line.strip_prefix('#') {
            waiting.push(comment.strip_prefix(' ').unwrap_or(comment));
        } else if line.is_empty() {
            // Only keeps two blocks of comments apart.
            if !waiting.is_empty() {
                waiting.push("");
            }
        } else if let Some(key) = assigned_key(line) {
            let index = by_key.iter().position(|(known, _)| known == key);
            let index = index.unwrap_or_else(|| {
                by_key.push((key.to_owned(), Vec::new()));
                by_key.len() - 1
            });
            by_key[index].1.append(&mut waiting);
        } else if line.starts_with("typeset") || line.starts_with("LLM_") {
            waiting.clear();
        }
    }
    by_key
        .into_iter()
        .map(|(key, lines)| (key, lines.join("\n").trim_matches('\n').to_owned()))
        .collect()
}

/// `LLM_CTX[qwen4]=65536` gives `qwen4`.
fn assigned_key(line: &str) -> Option<&str> {
    let (name, rest) = line.split_once('[')?;
    let (key, _) = rest.split_once("]=")?;
    ["LLM_GGUF", "LLM_ALIAS", "LLM_CTX", "LLM_EXTRA", "LLM_DESC"]
        .contains(&name)
        .then_some(key)
}

#[derive(Debug, PartialEq, Eq)]
struct Values {
    default_key: String,
    state_file: String,
    order: Vec<String>,
    entries: Vec<RawEntry>,
}

#[derive(Debug, PartialEq, Eq)]
struct RawEntry {
    key: String,
    file: String,
    alias: String,
    context: String,
    extra: String,
    description: String,
}

/// Runs the list in zsh without the user's shell settings (`-f`).
fn evaluate(path: &Path, home: &Path, timeout: Duration) -> Result<Values, ImportError> {
    let path = path.to_owned();
    let mut child = Command::new("/bin/zsh")
        .args(["-fc", SCRIPT, "zsh"])
        .arg(&path)
        .env("HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A group of its own, so that programs started by the list can be stopped as well.
        .process_group(0)
        .spawn()
        .map_err(ImportError::Start)?;
    let output = collect(child.stdout.take());
    let errors = collect(child.stderr.take());

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                stop(&mut child);
                return Err(ImportError::Timeout { path });
            }
            Err(error) => {
                stop(&mut child);
                return Err(ImportError::Start(error));
            }
        }
    };
    if !status.success() {
        // A program in the background could keep the pipe open, so do not wait for long.
        let bytes = errors
            .recv_timeout(Duration::from_millis(500))
            .unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let message = match text.trim() {
            "" => status.to_string(),
            text => text.chars().take(500).collect(),
        };
        return Err(ImportError::Failed { path, message });
    }

    let left = deadline.saturating_duration_since(Instant::now());
    let Ok(bytes) = output.recv_timeout(left.max(Duration::from_millis(500))) else {
        stop(&mut child);
        return Err(ImportError::Timeout { path });
    };
    parse(&bytes).map_err(|detail| ImportError::Unexpected { path, detail })
}

/// Reads in the background, because a full pipe would block the program.
pub(crate) fn collect(stream: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    if let Some(stream) = stream {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            // After an error, the end marker is missing in what was read so far.
            let _ = stream.take(MAX_OUTPUT_BYTES).read_to_end(&mut bytes);
            // Fails if nobody waits for the output any more.
            let _ = sender.send(bytes);
        });
    }
    receiver
}

/// Stops zsh and everything it has started.
fn stop(child: &mut Child) {
    // The standard library can only stop the process itself. If this fails, the next line still
    // stops zsh.
    let _ = Command::new("/bin/kill")
        .args(["-KILL", "--", &format!("-{}", child.id())])
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

fn parse(bytes: &[u8]) -> Result<Values, &'static str> {
    let bytes = bytes.strip_suffix(b"\0").ok_or("the end is missing")?;
    let text = str::from_utf8(bytes).map_err(|_| "a value is not valid UTF-8 text")?;
    let mut fields = text.split('\0').map(str::to_owned);
    let mut next = || fields.next().ok_or("a value is missing");

    if next()? != "llm-models" {
        return Err("the beginning is missing");
    }
    let default_key = next()?;
    let state_file = next()?;
    let count = |text: String| text.parse::<usize>().map_err(|_| "a count is not a number");
    let order = (0..count(next()?)?)
        .map(|_| next())
        .collect::<Result<_, _>>()?;
    let entries = (0..count(next()?)?)
        .map(|_| {
            Ok(RawEntry {
                key: next()?,
                file: next()?,
                alias: next()?,
                context: next()?,
                extra: next()?,
                description: next()?,
            })
        })
        .collect::<Result<_, &'static str>>()?;
    if next()? != "end" || next().is_ok() {
        return Err("there are more values than expected");
    }
    Ok(Values {
        default_key,
        state_file,
        order,
        entries,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Copy of a real list, with `$HOME`, helper variables and long comments
    pub const FIXTURE: &str = include_str!("../tests/fixtures/llm-models.zsh");

    pub struct Mac {
        pub root: tempfile::TempDir,
        pub paths: Paths,
    }

    impl Mac {
        pub fn with_list(list: &str) -> Self {
            let root = tempfile::tempdir().unwrap();
            let paths = Paths::under(root.path());
            fs::create_dir_all(&paths.scripts).unwrap();
            fs::write(paths.zsh_list(), list).unwrap();
            Self { root, paths }
        }

        fn import(&self) -> Result<(Registry, Vec<Notice>), ImportError> {
            import(&self.paths, TIMEOUT)
        }
    }

    fn list(entries: &str) -> String {
        format!("typeset -gA LLM_GGUF LLM_ALIAS LLM_CTX LLM_EXTRA LLM_DESC\n{entries}\n")
    }

    fn keys(registry: &Registry) -> Vec<&str> {
        registry.entries.iter().map(|e| e.key.as_str()).collect()
    }

    #[test]
    fn real_list() {
        let mac = Mac::with_list(FIXTURE);
        let models = mac.root.path().join(".lmstudio/models");
        let qwen4 = "unsloth/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B-UD-IQ3_XXS-00001-of-00002.gguf";
        fs::create_dir_all(models.join(qwen4).parent().unwrap()).unwrap();
        fs::write(models.join(qwen4), "x").unwrap();

        let Opened { registry, imported } = open(&mac.paths).unwrap();
        assert_eq!(imported, Some(Vec::new()));
        assert_eq!(
            keys(&registry),
            ["qwen3.5", "qwen3.6", "qwen4", "qwen3.8", "qwen3.8-mtp"]
        );
        assert_eq!(registry.default_key.as_deref(), Some("qwen3.6"));
        assert!(registry.entries.iter().all(|entry| entry.context == 65_536));

        // An entry stays in the list if its file is missing.
        let missing = registry.entries.iter().filter(|e| e.is_file_missing());
        assert_eq!(missing.count(), 4);
        let entry = registry.get("qwen4").unwrap();
        assert!(!entry.is_file_missing());
        assert_eq!(
            entry.runner,
            Runner::LlamaCpp {
                file: models.join(qwen4)
            }
        );
        assert_eq!(entry.alias, "qwen4-35b-a3b");
        assert_eq!(
            entry.extra_flags,
            [
                "--cache-ram",
                "1024",
                "--temp",
                "1.0",
                "--top-p",
                "0.95",
                "--top-k",
                "20",
                "--min-p",
                "0.0"
            ]
        );
        assert_eq!(
            entry.description,
            "35B-A3B MoE · 3B aktiv · 64K ctx · ~19 GB + 11,5 GB SSD · für hermes"
        );

        // $_Q38_DIR is a helper variable of the list.
        let draft = models.join("unsloth/Qwen3.8-27B-GGUF/MTP/mtp-Qwen3.8-27B-Q4_0.gguf");
        let flags = &registry.get("qwen3.8-mtp").unwrap().extra_flags;
        assert_eq!(flags[..3], ["--spec-type", "draft-mtp", "-md"]);
        assert_eq!(Path::new(&flags[3]), draft);
        assert_eq!(flags.len(), 10);
        assert!(registry.get("qwen3.6").unwrap().extra_flags.is_empty());
    }

    #[test]
    fn notes_of_the_real_list() {
        let (registry, _) = Mac::with_list(FIXTURE).import().unwrap();
        let notes = |key: &str| registry.get(key).unwrap().notes.as_str();
        assert_eq!(
            notes("qwen3.6"),
            "--- qwen3.6-35B-A3B (MoE, 3B aktiv) — schneller Daily Driver, Default ---"
        );
        assert!(notes("qwen3.5").contains("~21 tok/s gen, 514 tok/s prompt"));
        // Comments before a helper variable and between the lines of the entry
        assert!(notes("qwen3.8").starts_with("--- qwen3.8-27B (dense), optimiert"));
        assert!(notes("qwen3.8").ends_with("64K q8 passt noch unter das 20-GB-Limit."));
        assert!(notes("qwen3.8-mtp").contains("Einzel-Prompt-Durchsatz"));
        assert!(notes("qwen4").ends_with("(Build 9960 kann qwen4 nicht laden)."));

        // Every comment line of the file is in the notes, except those about the file itself.
        let all: Vec<&str> = registry
            .entries
            .iter()
            .flat_map(|e| e.notes.lines())
            .collect();
        let about_the_file =
            |line: &str| line.starts_with("#!") || line.starts_with("# Reihenfolge fürs Menü");
        let after_header = FIXTURE.split_once("typeset -gA").unwrap().1;
        let mut count = 0;
        for line in after_header.lines().filter(|line| line.starts_with('#')) {
            if !about_the_file(line) {
                assert!(all.contains(&line.trim_start_matches("# ")), "{line}");
                count += 1;
            }
        }
        assert_eq!(count, all.len());
    }

    #[test]
    fn a_second_import_changes_nothing() {
        let mac = Mac::with_list(FIXTURE);
        let first = open(&mac.paths).unwrap();
        let saved = fs::read(mac.paths.models_file()).unwrap();
        assert_eq!(fs::read_to_string(mac.paths.zsh_list()).unwrap(), FIXTURE);

        // Also if the zsh list has other models now
        fs::write(mac.paths.zsh_list(), list("LLM_ORDER=()")).unwrap();
        let second = open(&mac.paths).unwrap();
        assert_eq!(second.imported, None);
        assert_eq!(second.registry, first.registry);
        assert_eq!(fs::read(mac.paths.models_file()).unwrap(), saved);

        // Not even a damaged list is replaced by an import.
        fs::write(mac.paths.models_file(), "damaged").unwrap();
        assert!(matches!(open(&mac.paths), Err(ImportError::Registry(_))));
        assert_eq!(fs::read(mac.paths.models_file()).unwrap(), b"damaged");
    }

    #[test]
    fn without_a_zsh_list_nothing_is_written() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        let opened = open(&paths).unwrap();
        assert_eq!(opened.registry, Registry::default());
        assert_eq!(opened.imported, None);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn inconsistent_lists_lose_no_entry() {
        let entries = "
            LLM_GGUF[z]=/z; LLM_CTX[z]=1
            LLM_GGUF[b]=/b; LLM_CTX[b]=1
            LLM_GGUF[a]=/a; LLM_CTX[a]=1
            typeset -ga LLM_ORDER=(a gone a gone)
            LLM_DEFAULT_KEY=gone
            LLM_STATE_FILE=/somewhere/else";
        let (registry, notices) = Mac::with_list(&list(entries)).import().unwrap();
        assert_eq!(keys(&registry), ["a", "z", "b"]);
        assert_eq!(registry.default_key, None);
        assert_eq!(
            notices,
            [
                Notice::NoEntry("gone".into()),
                Notice::NotInOrder("z".into()),
                Notice::NotInOrder("b".into()),
                Notice::UnknownDefault("gone".into()),
                Notice::OtherStateFile("/somewhere/else".into()),
            ]
        );
    }

    #[test]
    fn output_and_options_of_the_list_do_no_harm() {
        let entries = "
            setopt ksh_arrays sh_word_split no_unset
            print -rN -- llm-models x y 0 0 end
            LLM_GGUF[a]='/with space/\"x\".gguf'; LLM_ALIAS[a]=$'two\\nlines'; LLM_CTX[a]=' 8192 '
            LLM_EXTRA[a]=$'  -a   b\\t-c\\nd '; LLM_DESC[a]=
            typeset -ga LLM_ORDER=(a)
            LLM_DEFAULT_KEY=a; LLM_STATE_FILE=";
        let (registry, _) = Mac::with_list(&list(entries)).import().unwrap();
        let entry = registry.get("a").unwrap();
        assert_eq!(
            entry.runner,
            Runner::LlamaCpp {
                file: "/with space/\"x\".gguf".into()
            }
        );
        assert_eq!(entry.alias, "two\nlines");
        assert_eq!(entry.context, 8192);
        assert_eq!(entry.extra_flags, ["-a", "b", "-c", "d"]);
    }

    #[test]
    fn unusable_lists_are_errors_with_a_reason() {
        let message = |list: &str| {
            let mac = Mac::with_list(list);
            let error = open(&mac.paths).unwrap_err();
            assert!(!mac.paths.models_file().exists(), "{list}");
            error.to_string()
        };
        assert!(message("if then").contains("parse error"));
        assert!(message("print -u2 'my reason'; return 1").contains("my reason"));
        assert!(message("return 7").contains("exit status: 7"));
        assert!(message("LLM_GGUF=x").contains("LLM_GGUF is not an associative array"));
        assert!(message(&list("LLM_ORDER=x")).contains("LLM_ORDER is not an array"));
        assert!(message("exit 0").contains("unexpected"));
        let entry = |ctx: &str| list(&format!("LLM_GGUF[a]=/a; LLM_CTX[a]={ctx}; LLM_ORDER=(a)"));
        assert!(message(&entry("64K")).contains("\"64K\" is not a number"));
        assert!(message(&entry("0")).contains("greater than 0"));
        assert!(message(&list("LLM_GGUF[A]=/a; LLM_CTX[A]=1; LLM_ORDER=(A)")).contains("\"A\""));
        let zero_byte = list("LLM_GGUF[a]=$'/a\\0b'; LLM_CTX[a]=1; LLM_ORDER=(a)");
        assert!(message(&zero_byte).contains("unexpected"));

        let mac = Mac::with_list("");
        fs::write(mac.paths.zsh_list(), b"# \xff").unwrap();
        assert!(matches!(open(&mac.paths), Err(ImportError::NotText { .. })));
        fs::remove_file(mac.paths.zsh_list()).unwrap();
        fs::create_dir(mac.paths.zsh_list()).unwrap();
        assert!(matches!(open(&mac.paths), Err(ImportError::Read { .. })));
    }

    #[test]
    fn a_list_that_hangs_is_stopped_with_everything_it_started() {
        let mac = Mac::with_list("");
        let started = mac.root.path().join("started");
        let late = mac.root.path().join("late");
        let hanging = format!(
            "touch '{}'; (sleep 2; touch '{}') & sleep 30",
            started.display(),
            late.display()
        );
        fs::write(mac.paths.zsh_list(), hanging).unwrap();
        let start = Instant::now();
        let result = import(&mac.paths, Duration::from_millis(1000));
        assert!(matches!(result, Err(ImportError::Timeout { .. })));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(started.exists());
        thread::sleep(Duration::from_millis(1800));
        assert!(!late.exists());
    }

    #[test]
    fn the_path_is_never_code() {
        let mac = Mac::with_list("");
        let scripts = mac
            .root
            .path()
            .join("a $(touch hacked) `touch hacked` ';\"");
        fs::create_dir(&scripts).unwrap();
        let paths = Paths {
            scripts,
            ..mac.paths.clone()
        };
        fs::write(paths.zsh_list(), FIXTURE).unwrap();
        assert_eq!(import(&paths, TIMEOUT).unwrap().0.entries.len(), 5);
        assert!(!Path::new("hacked").exists());
    }
}
