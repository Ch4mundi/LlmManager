//! The extra flags of an entry: reads what somebody has typed, refuses what must not be there, and
//! compares the rest with the help text of llama-server.
//!
//! `llama-serve` puts the extra flags last, so they win over its own ones. Two kinds are
//! therefore **refused**: flags that say something else than the other fields of the entry (file,
//! context, alias, address), and flags that give others access to this Mac (network, tools, files).
//! Everything else is at most a **warning**, because the flags change with every version of
//! llama.cpp.
//!
//! Only the form for an entry checks this. A list that somebody has written by hand still works.

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::import_zsh::collect;

const HELP_TIMEOUT: Duration = Duration::from_secs(10);
/// Default of `--cache-ram` in llama-server 1.2.0: 8192 MiB
pub const OLD_PROMPTS: u64 = 8192 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WhyRefused {
    /// The entry already names the file.
    File,
    /// There is a field for it, and the memory estimate and the window use that one.
    Context,
    /// There is a field for it.
    Alias,
    /// The app and the terminal commands would look for the server at the wrong place.
    Address,
    /// Others could reach the server, or the server others.
    Network,
    /// Everybody who can send a request could run programs or change files on this Mac. Web pages in
    /// the browser can do that too, because llama-server answers them by default.
    Tools,
    /// The same with reading the files of a folder.
    Folder,
    /// llama-server would download a model or choose one itself.
    OtherModel,
    /// llama-server prints something and ends.
    Ends,
    /// `NAME=value` has no effect behind the name of a program.
    Variable,
}

/// Every spelling of llama-server 1.2.0, also the negated ones: whoever writes them expects an
/// effect that this app does not want to promise. Longer names are compared without regard to
/// capital letters and `_`, which llama-server itself reads as `-`.
const REFUSED: [(WhyRefused, &[&str]); 9] = [
    (WhyRefused::File, &["-m", "--model"]),
    (
        WhyRefused::Context,
        &["-c", "--ctx-size", "--kv-unified-per-slot"],
    ),
    (WhyRefused::Alias, &["-a", "--alias"]),
    (
        WhyRefused::Address,
        &[
            "--port",
            "--reuse-port",
            "--api-prefix",
            "--ssl-key-file",
            "--ssl-cert-file",
        ],
    ),
    (
        WhyRefused::Network,
        &[
            "--host",
            "--connect",
            "--connect-code",
            "--rpc",
            "--ui-mcp-proxy",
            "--webui-mcp-proxy",
            "--no-ui-mcp-proxy",
            "--no-webui-mcp-proxy",
            "--ui-mcp-proxy-allow-private-urls",
            "--allow-unauthenticated-tools",
            "--media-allow-private-urls",
        ],
    ),
    (
        WhyRefused::Tools,
        &[
            "--tools",
            "--tools-runtime",
            "--mcp-servers-config",
            "--mcp-servers-json",
            "-ag",
            "--agent",
            "-no-ag",
            "--no-agent",
        ],
    ),
    (WhyRefused::Folder, &["--path", "--media-path"]),
    (
        WhyRefused::OtherModel,
        &[
            "-mu",
            "--model-url",
            "-dr",
            "--docker-repo",
            "-hf",
            "-hfr",
            "--hf-repo",
            "-hff",
            "--hf-file",
            "-hft",
            "--hf-token",
            "-mmu",
            "--mmproj-url",
            "--spec-draft-hf",
            "-hfd",
            "-hfrd",
            "--hf-repo-draft",
            "--models-dir",
            "--models-preset",
            "--models-max",
            "--models-memory-margin",
            "--models-autoload",
            "--no-models-autoload",
            "--service-sock",
            "--embd-gemma-default",
            "--fim-qwen-1.5b-default",
            "--fim-qwen-3b-default",
            "--fim-qwen-7b-default",
            "--fim-qwen-7b-spec",
            "--fim-qwen-14b-spec",
            "--fim-qwen-30b-default",
            "--gpt-oss-20b-default",
            "--gpt-oss-120b-default",
            "--vision-gemma-4b-default",
            "--vision-gemma-12b-default",
        ],
    ),
    (
        WhyRefused::Ends,
        &[
            "-h",
            "--help",
            "--usage",
            "--version",
            "-cl",
            "--cache-list",
            "--completion-bash",
            "--list-devices",
        ],
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WhyUnusual {
    /// `llama-serve` sets it too, and the value here wins.
    SetTwice,
    /// The value can be read in both lists and in the process list.
    Secret,
    /// The server writes to a file or folder, some of them with everything that is asked.
    WritesFiles,
    /// The app cannot say any more why a start has failed.
    HidesLog,
    /// It loads another file that is missing in the memory estimate.
    NotCounted,
    /// The server starts the program in this folder.
    RunsProgram,
}

const UNUSUAL: [(WhyUnusual, &[&str]); 6] = [
    (
        WhyUnusual::SetTwice,
        &[
            "-ngl",
            "--gpu-layers",
            "--n-gpu-layers",
            "-np",
            "--parallel",
            "--jinja",
            "--no-jinja",
            "--cache-reuse",
        ],
    ),
    (WhyUnusual::Secret, &["--api-key"]),
    (
        WhyUnusual::WritesFiles,
        &[
            "--log-file",
            "--log-prompts-dir",
            "--slot-save-path",
            "-lcd",
            "--lookup-cache-dynamic",
        ],
    ),
    (
        WhyUnusual::HidesLog,
        &["--log-disable", "--log-jsonl", "--log-colors"],
    ),
    (
        WhyUnusual::NotCounted,
        &[
            "--ple",
            "--shard",
            "--lora",
            "--lora-scaled",
            "--control-vector",
            "--control-vector-scaled",
        ],
    ),
    (WhyUnusual::RunsProgram, &["--video-ffmpeg-dir"]),
];

/// The text cannot be saved like this.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FlagError {
    Refused {
        flag: String,
        why: WhyRefused,
    },
    /// `llama-serve` splits the flags at every space, whatever the quotes say.
    Space(String),
    /// Quotes would become a part of the value.
    Quotes(String),
    /// Only a shell replaces `~` and `$HOME`. This is the whole path.
    Home(String),
}

/// Can be saved, but probably does not do what is expected.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FlagWarning {
    /// This version of llama-server does not have the flag and would not start.
    Unknown(String),
    /// llama-server says that it no longer has the flag.
    Removed(String),
    NoValue(String),
    /// A value without a flag in front of it
    Stray(String),
    /// `--flag=value`, but llama-server wants a space
    EqualsSign(String),
    Unusual {
        flag: String,
        why: WhyUnusual,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    pub flags: Vec<String>,
    pub errors: Vec<FlagError>,
    pub warnings: Vec<FlagWarning>,
}

/// Splits the text like `llama-serve` does and checks every flag. Without `known`, there are fewer
/// warnings, but the same errors. `home` is what `~` stands for.
pub fn check(text: &str, known: Option<&KnownFlags>, home: &Path) -> Checked {
    let mut checked = Checked {
        flags: text
            .split_whitespace()
            // Continues a line in commands from a web page.
            .filter(|token| *token != "\\")
            .map(str::to_owned)
            .collect(),
        ..Checked::default()
    };
    for flag in &checked.flags {
        let error = malformed(flag, home).or_else(|| {
            let why = why_refused(flag, known)?;
            let flag = name_of(flag).to_owned();
            Some(FlagError::Refused { flag, why })
        });
        if let Some(error) = error.filter(|error| !checked.errors.contains(error)) {
            checked.errors.push(error);
        }
    }
    let mut warnings = match known {
        Some(known) => known.compare(&checked.flags),
        None => Vec::new(),
    };
    for flag in checked.flags.iter().filter(|flag| flag.starts_with('-')) {
        if let Some(why) = find(&UNUSUAL, flag) {
            let flag = name_of(flag).to_owned();
            warnings.push(FlagWarning::Unusual { flag, why });
        }
    }
    let is_refused = |warning: &FlagWarning| {
        let (FlagWarning::Unknown(flag) | FlagWarning::EqualsSign(flag)) = warning else {
            return false;
        };
        // One message for each flag is enough.
        why_refused(flag, known).is_some()
    };
    for warning in warnings {
        if !is_refused(&warning) && !checked.warnings.contains(&warning) {
            checked.warnings.push(warning);
        }
    }
    checked
}

/// Whether the flags say how much memory llama-server may use for old prompts. Without them, it is up
/// to [`OLD_PROMPTS`].
pub fn limit_old_prompts(flags: &[String]) -> bool {
    let names = ["--cache-ram", "-cram"];
    flags
        .iter()
        .any(|flag| names.contains(&normal(flag).as_str()))
}

/// `--port=80` gives `--port`.
fn name_of(flag: &str) -> &str {
    flag.split_once('=').map_or(flag, |(name, _)| name)
}

/// One spelling for `--ctx-size`, `--ctx_size` and `--CTX-SIZE=1`. A single letter stays as it is:
/// `-C` is another flag than `-c`.
fn normal(flag: &str) -> String {
    let name = name_of(flag);
    if name.starts_with("--") {
        name.replace('_', "-").to_lowercase()
    } else {
        name.to_owned()
    }
}

fn find<Why: Copy>(table: &[(Why, &[&str])], flag: &str) -> Option<Why> {
    let flag = normal(flag);
    let has_flag = |(_, names): &&(Why, &[&str])| names.contains(&flag.as_str());
    table.iter().find(has_flag).map(|(why, _)| *why)
}

/// Looks at every word, also where a value belongs: no value looks like one of these flags.
fn why_refused(flag: &str, known: Option<&KnownFlags>) -> Option<WhyRefused> {
    if is_variable(flag) {
        return Some(WhyRefused::Variable);
    }
    find(&REFUSED, flag).or_else(|| {
        // A new version may have a new name for the same flag.
        let names = &known?.get(flag)?.names;
        names.iter().find_map(|name| find(&REFUSED, name))
    })
}

/// `LLAMA_ARG_HOST=0.0.0.0`
fn is_variable(word: &str) -> bool {
    let is_name = |name: &str| {
        name.starts_with(|c: char| c.is_ascii_uppercase())
            && name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    };
    word.split_once('=').is_some_and(|(name, _)| is_name(name))
}

fn malformed(word: &str, home: &Path) -> Option<FlagError> {
    let value = word.split_once('=').map_or(word, |(_, value)| value);
    for value in [word, value] {
        for quote in ['"', '\''] {
            let inner = value
                .strip_prefix(quote)
                .and_then(|v| v.strip_suffix(quote));
            if inner.is_some_and(|inner| !inner.contains(quote)) {
                return Some(FlagError::Quotes(word.to_owned()));
            }
        }
        for start in ["~", "$HOME", "${HOME}"] {
            if let Some(rest) = value.strip_prefix(start)
                && (rest.is_empty() || rest.starts_with('/'))
            {
                let path = format!("{}{rest}", home.display());
                return Some(FlagError::Home(path));
            }
        }
    }
    let count = |c: char| word.chars().filter(|&other| other == c).count();
    // Only one end of a pair is in this word, so the other one is behind a space.
    let is_cut = !count('"').is_multiple_of(2)
        || !count('\'').is_multiple_of(2)
        || count('{') != count('}')
        || word.ends_with('\\');
    is_cut.then(|| FlagError::Space(word.to_owned()))
}

/// The flags in the help text of the llama-server on this Mac
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownFlags(Vec<Known>);

/// All names of one flag
#[derive(Debug, Clone, PartialEq, Eq)]
struct Known {
    names: Vec<String>,
    values: usize,
    is_removed: bool,
}

impl KnownFlags {
    /// Asks the program for its help text. This starts no server.
    pub fn read(program: &Path) -> io::Result<Self> {
        let mut child = Command::new(program)
            .arg("--help")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = collect(child.stdout.take());
        let deadline = Instant::now() + HELP_TIMEOUT;
        while child.try_wait()?.is_none() {
            if Instant::now() >= deadline {
                // Fails only if it has ended in the meantime.
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        let text = output
            .recv_timeout(HELP_TIMEOUT)
            .map_err(io::Error::other)?;
        let known = Self::parse(&String::from_utf8_lossy(&text));
        // Without these, it is no help text, and every flag would be "unknown".
        let is_help = known.get("--model").is_some() && known.get("--ctx-size").is_some();
        is_help
            .then_some(known)
            .ok_or_else(|| io::Error::other("the help text has an unknown format"))
    }

    /// A flag starts at the beginning of a line: `-c,    --ctx-size N       size of the …`. The
    /// description follows after several spaces or in the next line.
    fn parse(help: &str) -> Self {
        let mut flags: Vec<Known> = Vec::new();
        for line in help.lines() {
            // Not the lines between two sections, such as `----- sampling params -----`
            if !line.starts_with('-') || line.starts_with("---") {
                if let Some(flag) = flags.last_mut() {
                    flag.note_description(line.trim());
                }
                continue;
            }
            let mut names = Vec::new();
            let mut rest = line;
            while rest.starts_with('-') {
                let (name, after) = rest.split_once(' ').unwrap_or((rest, ""));
                let has_more = name.ends_with(',');
                names.push(normal(name.trim_end_matches(',')));
                rest = if has_more { after.trim_start() } else { after };
                if !has_more {
                    break;
                }
            }
            // One space, then the name of the value. More of them, then the description.
            let (value, description) = match rest.split_once("  ") {
                Some((value, description)) => (value, description.trim()),
                None => (rest, ""),
            };
            let words = value.split_whitespace();
            let is_word = |word: &str| word.bytes().all(|b| b.is_ascii_uppercase());
            let mut flag = Known {
                names,
                values: match words.clone().count() {
                    0 => 0,
                    // `START END`, but not `<tensor name pattern>=<buffer type>`
                    count if words.clone().all(is_word) => count,
                    _ => 1,
                },
                is_removed: false,
            };
            flag.note_description(description);
            flags.push(flag);
        }
        Self(flags)
    }

    fn get(&self, flag: &str) -> Option<&Known> {
        let flag = normal(flag);
        self.0.iter().find(|known| known.names.contains(&flag))
    }

    fn compare(&self, flags: &[String]) -> Vec<FlagWarning> {
        let mut warnings = Vec::new();
        let mut flags = flags.iter().peekable();
        while let Some(flag) = flags.next() {
            let is_number = flag.trim_start_matches('-').parse::<f64>().is_ok();
            if !flag.starts_with('-') || is_number {
                warnings.push(FlagWarning::Stray(flag.clone()));
                continue;
            }
            let name = name_of(flag).to_owned();
            // llama-server only accepts small letters.
            let is_exact = |known: &&Known| known.names.contains(&name.replace('_', "-"));
            let Some(known) = self.get(flag).filter(is_exact) else {
                warnings.push(FlagWarning::Unknown(name));
                // Its value cannot be told from a stray one.
                while flags.next_if(|next| !next.starts_with('-')).is_some() {}
                continue;
            };
            if known.is_removed {
                warnings.push(FlagWarning::Removed(name.clone()));
            }
            if flag.contains('=') {
                warnings.push(FlagWarning::EqualsSign(name));
                continue;
            }
            let has_all = (0..known.values).all(|_| {
                let is_value = |next: &&String| self.get(next).is_none();
                flags.next_if(is_value).is_some()
            });
            if !has_all {
                warnings.push(FlagWarning::NoValue(name));
            }
        }
        warnings
    }
}

impl Known {
    fn note_description(&mut self, line: &str) {
        if line.starts_with("the argument has been removed") {
            self.is_removed = true;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// Printed by llama-server 1.2.0
    pub const HELP: &str = include_str!("../tests/fixtures/llama-server-help.txt");

    fn known() -> KnownFlags {
        KnownFlags::parse(HELP)
    }

    fn check(text: &str) -> Checked {
        let home = Path::new("/home");
        let with_help = super::check(text, Some(&known()), home);
        let without = super::check(text, None, home);
        // The errors do not depend on the installed version.
        assert_eq!(with_help.errors, without.errors, "{text}");
        with_help
    }

    fn refused(text: &str) -> Option<WhyRefused> {
        match &check(text).errors[..] {
            [] => None,
            [FlagError::Refused { why, .. }] => Some(*why),
            errors => panic!("{text}: {errors:?}"),
        }
    }

    #[test]
    fn finds_the_limit_for_old_prompts() {
        let limited = |flags: &str| {
            let flags: Vec<String> = flags.split(' ').map(str::to_owned).collect();
            limit_old_prompts(&flags)
        };
        assert!(limited("--temp 1.0 --cache-ram 1024") && limited("-cram 0"));
        assert!(limited("--CACHE_RAM 1024"));
        assert!(!limited("--cache-type-k q8_0 -fa on") && !limited(""));
    }

    #[test]
    fn the_help_text_is_read_completely() {
        let KnownFlags(flags) = known();
        let names: Vec<&String> = flags.iter().flat_map(|flag| &flag.names).collect();
        // Counted with grep: lines that start with a flag, and names in them
        let lines = HELP
            .lines()
            .filter(|line| line.starts_with('-') && !line.starts_with("---") && line.len() > 1);
        assert_eq!(flags.len(), lines.count());
        assert!(names.len() > 300, "{}", names.len());
        for name in &names {
            let is_clean = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
            assert!(
                name.starts_with('-') && name.chars().all(is_clean),
                "{name}"
            );
        }
        let values = |name: &str| known().get(name).unwrap().values;
        for (name, count) in [
            ("--swa-full", 0),
            ("--no-perf", 0),
            ("-kvo", 0),
            ("-fa", 1),
            ("--temp", 1),
            ("-ot", 1),
            ("--spec-type", 1),
            ("--spec-draft-model", 1),
            ("-md", 1),
            ("--chat-template-file", 1),
            ("--control-vector-layer-range", 2),
            ("--cache_ram", 1),
        ] {
            assert_eq!(values(name), count, "{name}");
        }
        let removed: Vec<_> = flags.iter().filter(|flag| flag.is_removed).collect();
        assert_eq!(removed.len(), 5, "{removed:?}");
        assert!(removed[0].names.contains(&"--draft-max".to_owned()));
    }

    #[test]
    fn every_spelling_of_the_refused_flags() {
        let known = known();
        for (why, names) in REFUSED {
            for name in names {
                // No typing error in the table, and no name of the same flag is missing there.
                let spellings = &known.get(name).unwrap_or_else(|| panic!("{name}")).names;
                for spelling in spellings {
                    assert!(names.contains(&spelling.as_str()), "{spelling} is missing");
                }
                let mut texts = vec![
                    (*name).to_owned(),
                    format!("{name} x"),
                    format!("{name}=x"),
                    format!("--temp 1.0 {name} x"),
                    format!("--temp {name}"),
                    format!("--unknown {name} x"),
                ];
                if name.starts_with("--") {
                    let long = name.trim_start_matches('-');
                    texts.push(format!("--{} x", long.replace('-', "_")));
                    texts.push(format!("--{}=x", long.replace('-', "_")));
                    texts.push(format!("--{}", long.to_uppercase()));
                }
                for text in texts {
                    assert_eq!(refused(&text), Some(why), "{text}");
                }
            }
        }
        for name in UNUSUAL.iter().flat_map(|(_, names)| *names) {
            assert!(known.get(name).is_some(), "{name}");
        }
    }

    #[test]
    fn similar_flags_are_not_refused() {
        for text in [
            // Not the opposite of `--host`, but something about memory
            "--no-host",
            "-C 0xff",
            "-md /models/draft.gguf",
            "-mm /models/projector.gguf",
            "-cram 1024",
            "--cache-ram 1024",
            "--no-mmproj",
            "-ctk q8_0",
            "--spec-default",
            "--cors-origins localhost",
            "--fit-ctx 4096",
            "--no-ui",
            "--temp 1.0 --top-p 0.95 --top-k 20 --min-p 0.0",
            "-fa on --cache-type-k q8_0 --cache-type-v q8_0",
            "--spec-type draft-mtp -md /m.gguf --spec-draft-n-max 3",
            "--seed -1",
            "--reasoning-budget -1 --chat-template-kwargs {\"a\":\"b\"}",
            "--samplers penalties;dry;top_k --override-kv a.b=bool:false",
            "",
        ] {
            let checked = check(text);
            assert_eq!(checked.errors, [], "{text}");
            assert_eq!(checked.warnings, [], "{text}");
            assert_eq!(checked.flags.join(" "), text);
        }
    }

    #[test]
    fn a_new_name_for_a_refused_flag() {
        let help = "-c,    --ctx-size, --context-length N   size\n--model FNAME   model\n";
        let known = KnownFlags::parse(help);
        let checked = super::check("--context-length 5", Some(&known), Path::new("/"));
        let [FlagError::Refused { flag, why }] = &checked.errors[..] else {
            panic!("{checked:?}");
        };
        assert_eq!(
            (flag.as_str(), *why),
            ("--context-length", WhyRefused::Context)
        );
    }

    #[test]
    fn variables_have_no_effect() {
        for text in [
            "LLAMA_ARG_HOST=0.0.0.0",
            "--temp 1.0 LLAMA_ARG_PORT=80",
            "HF_TOKEN=x",
            "LLAMA_ARG_CTX_SIZE=",
        ] {
            assert_eq!(refused(text), Some(WhyRefused::Variable), "{text}");
        }
        assert_eq!(refused("-ot blk.1.ffn=CPU"), None);
    }

    #[test]
    fn values_with_spaces_and_quotes_are_explained() {
        let error = |text: &str| check(text).errors.into_iter().next();
        let space = |word: &str| Some(FlagError::Space(word.to_owned()));
        assert_eq!(error("--chat-template \"a b\""), space("\"a"));
        assert_eq!(error("--chat-template 'a b'"), space("'a"));
        assert_eq!(error("-md /my\\ models/a.gguf"), space("/my\\"));
        assert_eq!(error("-j {\"type\": \"object\"}"), space("{\"type\":"));
        let quotes = |word: &str| Some(FlagError::Quotes(word.to_owned()));
        for word in ["'q8_0'", "\"q8_0\"", "--x='a'"] {
            assert_eq!(error(&format!("-ctk {word}")), quotes(word));
        }
        let home = |path: &str| Some(FlagError::Home(path.to_owned()));
        assert_eq!(error("-md ~/a.gguf"), home("/home/a.gguf"));
        assert_eq!(error("-md $HOME/a.gguf"), home("/home/a.gguf"));
        assert_eq!(error("--x=${HOME}/a"), home("/home/a"));
        assert_eq!(error("-md /a~/b$HOME"), None);
    }

    #[test]
    fn text_from_a_web_page() {
        let checked = check(" -fa on \\\n\t--cache-ram\u{a0}1024\r\n");
        assert_eq!(checked.flags, ["-fa", "on", "--cache-ram", "1024"]);
        assert_eq!((checked.errors.len(), checked.warnings.len()), (0, 0));
    }

    #[test]
    fn warnings() {
        use FlagWarning::{EqualsSign, NoValue, Removed, Stray, Unknown, Unusual};
        let warnings = |text: &str| check(text).warnings;
        let text = str::to_owned;
        assert_eq!(warnings("--nope"), [Unknown(text("--nope"))]);
        assert_eq!(warnings("--nope 5 --temp 1"), [Unknown(text("--nope"))]);
        // llama-server only knows small letters.
        assert_eq!(warnings("--TEMP 1"), [Unknown(text("--TEMP"))]);
        assert_eq!(
            warnings("–temp 1"),
            [Stray(text("–temp")), Stray(text("1"))]
        );
        assert_eq!(warnings("--draft-max 5"), [Removed(text("--draft-max"))]);
        assert_eq!(warnings("--top-k=5"), [EqualsSign(text("--top-k"))]);
        assert_eq!(warnings("--temp"), [NoValue(text("--temp"))]);
        assert_eq!(warnings("--temp --top-k 5"), [NoValue(text("--temp"))]);
        assert_eq!(warnings("--swa-full on"), [Stray(text("on"))]);
        assert_eq!(warnings("5"), [Stray(text("5"))]);
        for (flags, why) in [
            ("-ngl 5", WhyUnusual::SetTwice),
            ("--no-jinja", WhyUnusual::SetTwice),
            ("--n_gpu_layers 5", WhyUnusual::SetTwice),
            ("--api-key x", WhyUnusual::Secret),
            ("--log-prompts-dir /x", WhyUnusual::WritesFiles),
            ("--log-disable", WhyUnusual::HidesLog),
            ("--lora /x", WhyUnusual::NotCounted),
            ("--video-ffmpeg-dir /x", WhyUnusual::RunsProgram),
        ] {
            let flag = text(flags.split(' ').next().unwrap());
            assert_eq!(warnings(flags), [Unusual { flag, why }], "{flags}");
        }
        // Without a help text, only what is always true
        let without = super::check("--nope --temp -np 2", None, Path::new("/"));
        let flag = text("-np");
        let why = WhyUnusual::SetTwice;
        assert_eq!(without.warnings, [Unusual { flag, why }]);
    }

    #[test]
    fn the_program_is_asked_for_its_help() {
        let folder = tempfile::tempdir().unwrap();
        let program = |name: &str, script: &str| {
            let path = folder.path().join(name);
            fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
            path
        };
        let help = folder.path().join("help.txt");
        fs::write(&help, HELP).unwrap();
        let good = program(
            "good",
            &format!("[ \"$*\" = --help ] && cat '{}'", help.display()),
        );
        assert_eq!(KnownFlags::read(&good).unwrap(), known());
        let error = KnownFlags::read(&folder.path().join("missing")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(KnownFlags::read(&program("other", "echo hello")).is_err());
    }
}
