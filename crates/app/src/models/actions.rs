//! What the buttons of the details do outside the app. They start programs, so call them in
//! `spawn_blocking`.

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Tests click buttons too, but the Finder and the clipboard belong to the person at this Mac.
fn not_in_tests() -> io::Result<()> {
    if cfg!(test) {
        return Err(io::Error::other("not in tests"));
    }
    Ok(())
}

/// Opens a Finder window with the file or folder selected.
pub fn show_in_finder(path: &Path) -> io::Result<()> {
    not_in_tests()?;
    let output = finder_command(path).output()?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr);
    Err(io::Error::other(message.trim().to_owned()))
}

/// The path is an argument of its own and never goes through a shell.
fn finder_command(path: &Path) -> Command {
    let mut command = Command::new("/usr/bin/open");
    command.arg("-R").arg(path);
    command
}

pub fn copy_path(path: &Path) -> io::Result<()> {
    let text = path
        .to_str()
        .ok_or_else(|| io::Error::other("the path is not valid text"))?;
    copy_text(text)
}

/// Copies the text and reads it back, so "copied" is only said if it is true.
pub fn copy_text(text: &str) -> io::Result<()> {
    not_in_tests()?;
    copy_to(text, Pasteboard::General)
}

/// Not a text, because `pbcopy` takes the usual clipboard for every name it does not know. A
/// typing error in a test would then overwrite what the user has copied.
#[derive(Clone, Copy)]
enum Pasteboard {
    General,
    /// For rulers in text programs. Nobody misses its content.
    #[cfg(test)]
    Ruler,
}

impl Pasteboard {
    fn name(self) -> &'static str {
        match self {
            Self::General => "general",
            #[cfg(test)]
            Self::Ruler => "ruler",
        }
    }
}

fn copy_to(text: &str, pasteboard: Pasteboard) -> io::Result<()> {
    let program = |path: &str| {
        let mut command = Command::new(path);
        // Apps started from the Finder have no language settings. Without them, these programs
        // damage every letter that is not ASCII.
        command
            .args(["-pboard", pasteboard.name()])
            .env("LC_ALL", "en_US.UTF-8");
        command
    };
    let mut copy = program("/usr/bin/pbcopy").stdin(Stdio::piped()).spawn()?;
    // Dropping the pipe tells pbcopy that the text is complete.
    let written = match copy.stdin.take() {
        Some(mut pipe) => pipe.write_all(text.as_bytes()),
        None => Err(io::Error::other("pbcopy has no input")),
    };
    let status = copy.wait()?;
    written?;
    if !status.success() {
        return Err(io::Error::other(format!("pbcopy failed: {status}")));
    }
    let pasted = program("/usr/bin/pbpaste").output()?;
    if pasted.stdout != text.as_bytes() {
        return Err(io::Error::other("the clipboard has another content"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_finder_gets_the_path_as_one_argument() {
        let path = Path::new("/models/with space; and $(more)/x.gguf");
        let command = finder_command(path);
        assert_eq!(command.get_program(), "/usr/bin/open");
        let arguments: Vec<_> = command.get_args().collect();
        assert_eq!(arguments, ["-R".as_ref(), path.as_os_str()]);
    }

    #[test]
    fn copied_text_arrives_unchanged() {
        copy_to("/Modelle/Größe „x“/a b.gguf", Pasteboard::Ruler).unwrap();
    }

    #[test]
    fn tests_reach_neither_the_finder_nor_the_clipboard() {
        assert!(
            show_in_finder(Path::new("/nonexistent"))
                .is_err_and(|e| e.to_string() == "not in tests")
        );
        assert!(
            copy_path(Path::new("/nonexistent")).is_err_and(|e| e.to_string() == "not in tests")
        );
        assert!(copy_text("x").is_err_and(|e| e.to_string() == "not in tests"));
    }
}
