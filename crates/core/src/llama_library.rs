//! Whether the installed llama.cpp knows the type of a model, before it is downloaded.
//!
//! llama-server has no question for this. But its library contains the names of all types as texts,
//! so a name that is not among them is a strong hint. It is only a hint: a text can be there for
//! another reason, and the way the library is built can change. So nothing is ever refused because
//! of it.

use std::collections::HashSet;
use std::path::Path;
use std::{fs, io};

use crate::paths::Paths;

/// The longest name so far has 16 characters.
const MAX_NAME_BYTES: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Yes,
    ProbablyNot,
    /// llama.cpp is not installed, or its library looks different than expected.
    Unknown,
}

/// Every text in the library that could be the name of a type. Reading it takes some milliseconds,
/// so once per run of the app is enough.
#[derive(Debug, Clone, Default)]
pub struct LlamaLibrary {
    texts: HashSet<String>,
}

impl LlamaLibrary {
    pub fn read(paths: &Paths) -> Self {
        let library = read_library(&paths.llama_server).unwrap_or_default();
        let is_name = |text: &&[u8]| {
            let allowed = |byte: &u8| byte.is_ascii_alphanumeric() || b"-_.".contains(byte);
            (1..=MAX_NAME_BYTES).contains(&text.len()) && text.iter().all(allowed)
        };
        let texts = library.split(|&byte| byte == 0).filter(is_name);
        let texts = texts.map(|text| String::from_utf8_lossy(text).into_owned());
        Self {
            texts: texts.collect(),
        }
    }

    /// `architecture` as in the header of a GGUF file, for example `qwen35moe`
    pub fn supports(&self, architecture: &str) -> Support {
        if !self.texts.contains("llama") {
            // This one is always known, so the texts are not where they should be.
            Support::Unknown
        } else if self.texts.contains(architecture) {
            Support::Yes
        } else {
            Support::ProbablyNot
        }
    }
}

/// `llama-server` is a link into the folder of the installed version.
fn read_library(llama_server: &Path) -> io::Result<Vec<u8>> {
    let program = fs::canonicalize(llama_server)?;
    let version = program.parent().and_then(Path::parent);
    let version = version.ok_or(io::ErrorKind::NotFound)?;
    fs::read(version.join("lib/libllama.dylib"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(paths: &Paths, library: &[u8]) {
        let version = paths.home.join("Cellar/1.2.0");
        for folder in ["bin", "lib"] {
            fs::create_dir_all(version.join(folder)).unwrap();
        }
        let program = version.join("bin/llama-server");
        fs::write(&program, "").unwrap();
        fs::write(version.join("lib/libllama.dylib"), library).unwrap();
        fs::create_dir_all(paths.llama_server.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(program, &paths.llama_server).unwrap();
    }

    #[test]
    fn names_in_the_library() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        assert_eq!(
            LlamaLibrary::read(&paths).supports("llama"),
            Support::Unknown
        );

        install(
            &paths,
            b"\xcf\xfa\xed\xfe\0llama\0qwen35moe\0gpt-oss\0unknown type qwen5\0",
        );
        let library = LlamaLibrary::read(&paths);
        for known in ["llama", "qwen35moe", "gpt-oss"] {
            assert_eq!(library.supports(known), Support::Yes);
        }
        for unknown in ["qwen35", "qwen5", "", "unknown type qwen5"] {
            assert_eq!(library.supports(unknown), Support::ProbablyNot);
        }
    }

    #[test]
    fn a_library_without_the_names_says_nothing() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        install(&paths, b"\xcf\xfa\xed\xfe\0qwen35moe\0");
        assert_eq!(
            LlamaLibrary::read(&paths).supports("qwen35moe"),
            Support::Unknown
        );
    }
}
