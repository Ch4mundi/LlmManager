//! Replaces a file in one step, so a crash or a full disk never leaves half a file behind.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes `content` to a temporary file in the same folder and renames it to `target`.
/// Creates the folder if it is missing. On an error, `target` keeps its old content.
pub fn write(target: &Path, content: &[u8]) -> io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let (Some(folder), Some(name)) = (target.parent(), target.file_name()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target is not a file path",
        ));
    };
    fs::create_dir_all(folder)?;

    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = folder.join(format!(
        ".{}.{}-{unique}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));

    let result = write_and_rename(&temp, target, content);
    if result.is_err() {
        // The original error matters more than a leftover temporary file.
        let _ = fs::remove_file(&temp);
    }
    result
}

fn write_and_rename(temp: &Path, target: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(temp)?;
    file.write_all(content)?;
    file.sync_all()?;
    fs::rename(temp, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(folder: &Path) -> Vec<String> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    #[test]
    fn creates_the_folder_and_replaces_content() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("a/b/file.toml");
        write(&target, b"one").unwrap();
        write(&target, b"two").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"two");
        assert_eq!(names(target.parent().unwrap()), ["file.toml"]);
    }

    #[test]
    fn a_failed_write_leaves_no_temporary_file() {
        let root = tempfile::tempdir().unwrap();
        // A folder with content cannot be replaced by a file, so the rename fails.
        let target = root.path().join("occupied");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep"), b"x").unwrap();

        assert!(write(&target, b"new").is_err());
        assert_eq!(names(root.path()), ["occupied"]);
        assert_eq!(fs::read(target.join("keep")).unwrap(), b"x");
    }
}
