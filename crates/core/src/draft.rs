//! What somebody types about an entry of the model list, and whether it can be saved.

use std::path::Path;

use crate::flags::{self, FlagError, FlagWarning, KnownFlags, Server};
use crate::memory::DEFAULT_CONTEXT;
use crate::registry::{Entry, Runner, is_valid_key};

/// llama-server reads the context into a number of this size.
const MAX_CONTEXT: u64 = i32::MAX as u64;
/// Splash refuses a larger one.
const MAX_CONTEXT_IN_SPLASH: u64 = 1 << 20;

/// The fields in the order of the form
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Input {
    Key,
    Alias,
    Context,
    Flags,
    Description,
    Notes,
}

impl Input {
    pub const ALL: [Self; 6] = [
        Self::Key,
        Self::Alias,
        Self::Context,
        Self::Flags,
        Self::Description,
        Self::Notes,
    ];
}

/// The text of every field, exactly as it was typed
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub key: String,
    pub alias: String,
    pub context: String,
    pub flags: String,
    pub description: String,
    pub notes: String,
    pub is_default: bool,
}

/// Why a field cannot be saved
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wrong {
    KeyMissing,
    KeyInvalid,
    KeyTaken(String),
    AliasMissing,
    AliasInvalid,
    ContextInvalid,
    ContextTooLarge,
    /// LM Studio does not load a model with more than its maximum.
    ContextAboveMax(u64),
    /// A zero byte, which no program argument can have
    TextInvalid,
    Flag(FlagError),
}

/// What a draft means
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// With the values that can be read. Save it only if there are no errors.
    pub entry: Entry,
    /// `None` if the field does not contain a possible number
    pub context: Option<u64>,
    /// Maximum of the model if the context is larger, which llama-server allows
    pub above_max: Option<u64>,
    pub errors: Vec<(Input, Wrong)>,
    /// Saving is possible in spite of them.
    pub warnings: Vec<FlagWarning>,
}

impl Checked {
    pub fn first_error(&self) -> Option<Input> {
        let has_error = |input: &Input| self.errors.iter().any(|(other, _)| other == input);
        Input::ALL.into_iter().find(has_error)
    }

    /// hermes refuses to work with less than 64K.
    pub fn is_too_small_for_hermes(&self) -> bool {
        self.context
            .is_some_and(|context| context < DEFAULT_CONTEXT)
    }
}

impl Draft {
    pub fn new(entry: &Entry, is_default: bool) -> Self {
        Self {
            key: entry.key.clone(),
            alias: entry.alias.clone(),
            context: entry.context.to_string(),
            flags: entry.extra_flags.join(" "),
            description: entry.description.clone(),
            notes: entry.notes.clone(),
            is_default,
        }
    }

    /// `former` is the entry that the draft was made from, `taken` are the keys of all others.
    /// `max_context` belongs to the model.
    pub fn check(
        &self,
        former: &Entry,
        taken: &[&str],
        max_context: Option<u64>,
        known: Option<&KnownFlags>,
        home: &Path,
    ) -> Checked {
        let mut errors = Vec::new();
        let key = self.key.trim();
        if key.is_empty() {
            errors.push((Input::Key, Wrong::KeyMissing));
        } else if !is_valid_key(key) {
            errors.push((Input::Key, Wrong::KeyInvalid));
        } else if taken.contains(&key) {
            errors.push((Input::Key, Wrong::KeyTaken(key.to_owned())));
        }

        let alias = self.alias.trim();
        if alias.is_empty() {
            errors.push((Input::Alias, Wrong::AliasMissing));
        } else if alias != former.alias && !is_good_alias(alias, &former.runner) {
            errors.push((Input::Alias, Wrong::AliasInvalid));
        }

        let above_max = |context: u64| max_context.filter(|&max| context > max);
        let is_lm_studio = matches!(former.runner, Runner::LmStudio { .. });
        let largest = match former.runner {
            Runner::Splash { .. } => MAX_CONTEXT_IN_SPLASH,
            Runner::LlamaCpp { .. } | Runner::LmStudio { .. } => MAX_CONTEXT,
        };
        let context = match parse_context(&self.context) {
            Some(0) | None => Err(Wrong::ContextInvalid),
            Some(context) if context > largest => Err(Wrong::ContextTooLarge),
            Some(context) => match above_max(context) {
                Some(max) if is_lm_studio => Err(Wrong::ContextAboveMax(max)),
                _ => Ok(context),
            },
        };
        let context = context
            .map_err(|wrong| errors.push((Input::Context, wrong)))
            .ok();

        let checked = match former.runner {
            Runner::LlamaCpp { .. } => flags::check(&self.flags, Server::Llama, known, home),
            Runner::Splash { .. } => flags::check(&self.flags, Server::Splash, known, home),
            // Nothing reads them there.
            Runner::LmStudio { .. } => flags::Checked {
                flags: former.extra_flags.clone(),
                ..flags::Checked::default()
            },
        };
        let flag_errors = checked.errors.into_iter();
        errors.extend(flag_errors.map(|error| (Input::Flags, Wrong::Flag(error))));

        for (input, text) in [
            (Input::Alias, &self.alias),
            (Input::Flags, &self.flags),
            (Input::Description, &self.description),
            (Input::Notes, &self.notes),
        ] {
            if text.contains('\0') {
                errors.push((input, Wrong::TextInvalid));
            }
        }

        Checked {
            entry: Entry {
                key: key.to_owned(),
                runner: former.runner.clone(),
                alias: alias.to_owned(),
                context: context.unwrap_or(former.context),
                extra_flags: checked.flags,
                description: self.description.trim().to_owned(),
                notes: self.notes.trim_end().to_owned(),
            },
            context,
            above_max: context.and_then(above_max),
            errors,
            warnings: checked.warnings,
        }
    }
}

/// llama-server takes a comma for the end of a name, and a hyphen at the start looks like a flag.
/// For Splash, it also has to be a part of an address.
fn is_good_alias(alias: &str, runner: &Runner) -> bool {
    let splits = |c: char| c == ',' || c.is_whitespace() || c.is_control();
    let is_good = !alias.starts_with('-') && !alias.contains(splits);
    match runner {
        Runner::Splash { .. } => is_good && is_splash_alias(alias),
        Runner::LlamaCpp { .. } | Runner::LmStudio { .. } => is_good,
    }
}

/// The rule of Splash 1.9.3 for `--served-model-name`
pub(crate) fn is_splash_alias(alias: &str) -> bool {
    let is_wrong = |c: char| c.is_whitespace() || c.is_control() || "\\%?#".contains(c);
    !alias.contains(is_wrong) && !alias.split('/').any(|part| matches!(part, "" | "." | ".."))
}

/// `65536`, `65.536`, `65,536`, `64K` or `1M`
fn parse_context(text: &str) -> Option<u64> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let (number, factor) = match text.strip_suffix(['k', 'K']) {
        Some(number) => (number, 1024),
        None => match text.strip_suffix(['m', 'M']) {
            Some(number) => (number, 1024 * 1024),
            None => (text.as_str(), 1),
        },
    };
    let mut groups = number.split(['.', ',']);
    let first = groups.next()?;
    let mut digits = first.to_owned();
    for group in groups {
        // `1.5K` is not 15K.
        if group.len() != 3 || first.len() > 3 {
            return None;
        }
        digits.push_str(group);
    }
    if first.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // Too many digits are a number, but one that is too large.
    let number: u64 = digits.parse().unwrap_or(u64::MAX);
    Some(number.saturating_mul(factor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flags::WhyRefused;

    fn former() -> Entry {
        Entry::for_llama_cpp(Path::new("/m/a.gguf"), "Qwen 4", 65_536, &[])
    }

    fn check(change: impl FnOnce(&mut Draft)) -> Checked {
        let mut draft = Draft::new(&former(), false);
        change(&mut draft);
        draft.check(
            &former(),
            &["taken"],
            Some(131_072),
            None,
            Path::new("/home/me"),
        )
    }

    #[test]
    fn an_unchanged_draft_is_the_same_entry() {
        let checked = check(|_| {});
        assert_eq!(checked.entry, former());
        assert_eq!(checked.entry.extra_flags, ["--cache-ram", "1024"]);
        assert!(checked.errors.is_empty() && checked.warnings.is_empty());
        assert_eq!(checked.first_error(), None);
        assert!(!checked.is_too_small_for_hermes());
    }

    #[test]
    fn an_entry_for_splash() {
        let former = Entry {
            runner: Runner::Splash {
                file: "/m/a.gguf".into(),
            },
            extra_flags: Vec::new(),
            ..former()
        };
        let check = |change: &dyn Fn(&mut Draft)| {
            let mut draft = Draft::new(&former, false);
            change(&mut draft);
            draft.check(&former, &[], Some(262_144), None, Path::new("/"))
        };
        let checked = check(&|draft| draft.flags = "--max-memory 18G".into());
        assert_eq!(checked.errors, []);
        assert_eq!(checked.entry.runner, former.runner);
        assert_eq!(checked.entry.extra_flags, ["--max-memory", "18G"]);

        let checked = check(&|draft| draft.flags = "--host 0.0.0.0".into());
        let why = WhyRefused::Network;
        let flag = "--host".to_owned();
        let refused = Wrong::Flag(FlagError::Refused { flag, why });
        assert_eq!(checked.errors, [(Input::Flags, refused)]);

        for (context, expected) in [("1M", None), ("1048577", Some(Wrong::ContextTooLarge))] {
            let errors = check(&|draft| draft.context = context.into()).errors;
            let errors: Vec<_> = errors.into_iter().map(|(_, wrong)| wrong).collect();
            assert_eq!(errors, expected.into_iter().collect::<Vec<_>>());
        }
        for alias in ["a/b", "qwen:4"] {
            assert_eq!(check(&|draft| draft.alias = alias.into()).errors, []);
        }
        for alias in [
            "a b", "a?b", "a#b", "50%", "a\\b", "a//b", "/a", "a/..", ".",
        ] {
            let errors = check(&|draft| draft.alias = alias.into()).errors;
            assert_eq!(errors, [(Input::Alias, Wrong::AliasInvalid)], "{alias}");
        }
    }

    #[test]
    fn numbers_of_tokens() {
        for (text, expected) in [
            ("65536", Some(65_536)),
            (" 65.536 ", Some(65_536)),
            ("65,536", Some(65_536)),
            ("65 536", Some(65_536)),
            ("64K", Some(65_536)),
            ("64 k", Some(65_536)),
            ("1M", Some(1_048_576)),
            ("1.048.576", Some(1_048_576)),
            ("0", Some(0)),
            ("99999999999999999999999", Some(u64::MAX)),
            ("1.5K", None),
            ("65.53", None),
            ("6553.600", None),
            (".536", None),
            ("", None),
            ("K", None),
            ("-1", None),
            ("+5", None),
            ("0x10", None),
            ("64KB", None),
            ("٦٤", None),
        ] {
            assert_eq!(parse_context(text), expected, "{text:?}");
        }
    }

    #[test]
    fn every_field_says_what_is_wrong() {
        type Change = fn(&mut Draft);
        let cases: [(Change, Input, Wrong); 14] = [
            (|d| d.key = " ".into(), Input::Key, Wrong::KeyMissing),
            (|d| d.key = "Qwen".into(), Input::Key, Wrong::KeyInvalid),
            (|d| d.key = "-l".into(), Input::Key, Wrong::KeyInvalid),
            (
                |d| d.key = "taken".into(),
                Input::Key,
                Wrong::KeyTaken("taken".into()),
            ),
            (|d| d.alias.clear(), Input::Alias, Wrong::AliasMissing),
            (
                |d| d.alias = "a,b".into(),
                Input::Alias,
                Wrong::AliasInvalid,
            ),
            (
                |d| d.alias = "a b".into(),
                Input::Alias,
                Wrong::AliasInvalid,
            ),
            (|d| d.alias = "-a".into(), Input::Alias, Wrong::AliasInvalid),
            (
                |d| d.context = "much".into(),
                Input::Context,
                Wrong::ContextInvalid,
            ),
            (
                |d| d.context = "0".into(),
                Input::Context,
                Wrong::ContextInvalid,
            ),
            (
                |d| d.context = "2147483648".into(),
                Input::Context,
                Wrong::ContextTooLarge,
            ),
            (
                |d| d.flags = "--temp 1 --host 0.0.0.0".into(),
                Input::Flags,
                Wrong::Flag(FlagError::Refused {
                    flag: "--host".into(),
                    why: WhyRefused::Network,
                }),
            ),
            (
                |d| d.description = "a\0b".into(),
                Input::Description,
                Wrong::TextInvalid,
            ),
            (|d| d.notes = "\0".into(), Input::Notes, Wrong::TextInvalid),
        ];
        for (change, input, wrong) in cases {
            let checked = check(change);
            assert_eq!(checked.errors, [(input, wrong)]);
            assert_eq!(checked.first_error(), Some(input));
        }
        let checked = check(|draft| {
            draft.flags = "-m x".into();
            draft.context = "?".into();
        });
        // The first one in the form, not the first one found
        assert_eq!(checked.first_error(), Some(Input::Context));
        assert_eq!(checked.context, None);
    }

    #[test]
    fn spaces_around_a_value_do_not_count() {
        let checked = check(|draft| {
            draft.key = " new ".into();
            draft.alias = " new-name ".into();
            draft.flags = "  --temp   0.7\n--top-k 20 ".into();
            draft.description = " Text ".into();
            draft.notes = "  indented\nsecond\n\n".into();
        });
        assert!(checked.errors.is_empty());
        let entry = checked.entry;
        assert_eq!(entry.key, "new");
        assert_eq!(entry.alias, "new-name");
        assert_eq!(entry.extra_flags, ["--temp", "0.7", "--top-k", "20"]);
        assert_eq!(entry.description, "Text");
        assert_eq!(entry.notes, "  indented\nsecond");
        assert!(entry.validate().is_ok());
    }

    #[test]
    fn a_former_alias_may_stay_whatever_it_is() {
        let former = Entry {
            alias: "My model".into(),
            ..former()
        };
        let draft = Draft::new(&former, true);
        let checked = draft.check(&former, &[], Some(131_072), None, Path::new("/home/me"));
        assert!(checked.errors.is_empty());
    }

    #[test]
    fn flags_belong_to_llama_server_only() {
        let former = Entry::for_lm_studio("google/gemma", 32_768, &[]);
        let mut draft = Draft::new(&former, false);
        draft.flags = "--host 0.0.0.0".into();
        let checked = draft.check(&former, &[], Some(131_072), None, Path::new("/home/me"));
        assert!(checked.errors.is_empty());
        assert_eq!(checked.entry, former);
        assert!(check(|draft| draft.context = "32K".into()).is_too_small_for_hermes());
        assert!(!check(|draft| draft.context = "128K".into()).is_too_small_for_hermes());

        // A context above the maximum is a problem of the model there, but not of llama-server.
        draft.context = "256K".into();
        let checked = draft.check(&former, &[], Some(131_072), None, Path::new("/home/me"));
        let wrong = Wrong::ContextAboveMax(131_072);
        assert_eq!(checked.errors, [(Input::Context, wrong)]);
        let checked = check(|draft| draft.context = "256K".into());
        assert_eq!(checked.above_max, Some(131_072));
        assert!(checked.errors.is_empty());
        assert_eq!(check(|_| {}).above_max, None);
    }
}
