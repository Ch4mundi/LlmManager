//! Replaces a file in one step, so a crash or a full disk never leaves half a file behind.

use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes `content` to a temporary file in the same folder and renames it to `target`.
/// Creates the folder if it is missing. On an error, `target` keeps its old content.
pub fn write(target: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(folder) = target.parent() {
        fs::create_dir_all(folder)?;
    }
    Pending::create(target, content, None)?.commit()
}

/// The new content of a file, complete on the disk, but still under a temporary name next to it.
/// So it can be checked before it replaces the old one. Without [`Self::commit`] it disappears.
pub struct Pending {
    temp: PathBuf,
    target: PathBuf,
}

impl Pending {
    /// The folder must exist. `permissions` are those of a new file if there are none.
    pub fn create(
        target: &Path,
        content: &[u8],
        permissions: Option<Permissions>,
    ) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);

        let (Some(folder), Some(name)) = (target.parent(), target.file_name()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "target is not a file path",
            ));
        };
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = folder.join(format!(
            ".{}.{}-{unique}.tmp",
            name.to_string_lossy(),
            std::process::id()
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        // From here on, the temporary file is deleted after every error.
        let pending = Self {
            temp,
            target: target.to_owned(),
        };
        #[cfg(test)]
        tests::fail_if_wanted(target, &mut file, content)?;
        file.write_all(content)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions)?;
        }
        file.sync_all()?;
        Ok(pending)
    }

    /// Where the new content is until then
    pub fn path(&self) -> &Path {
        &self.temp
    }

    pub fn commit(self) -> io::Result<()> {
        fs::rename(&self.temp, &self.target)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        // It is already gone after a commit. After an error, that error matters more than a
        // leftover file.
        let _ = fs::remove_file(&self.temp);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;
    use std::fs::File;

    use super::*;

    thread_local! {
        static FULL_DISK_FOR: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    /// Lets the disk be full in the middle of every file with this name, but only in this thread.
    /// `None` makes room again.
    pub fn full_disk_for(name: Option<&str>) {
        FULL_DISK_FOR.set(name.map(str::to_owned));
    }

    pub fn fail_if_wanted(target: &Path, file: &mut File, content: &[u8]) -> io::Result<()> {
        let name = target.file_name().and_then(|name| name.to_str());
        if FULL_DISK_FOR.with_borrow(|full| full.is_some() && full.as_deref() == name) {
            file.write_all(&content[..content.len() / 2])?;
            return Err(io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }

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

    #[test]
    fn a_full_disk_changes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("file");
        write(&target, b"old content").unwrap();
        full_disk_for(Some("file"));
        let error = write(&target, b"new content").unwrap_err();
        full_disk_for(None);
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(fs::read(&target).unwrap(), b"old content");
        assert_eq!(names(root.path()), ["file"]);
    }

    #[test]
    fn nothing_changes_before_the_commit() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("file");
        write(&target, b"old").unwrap();
        let pending = Pending::create(&target, b"new", None).unwrap();
        assert_eq!(fs::read(pending.path()).unwrap(), b"new");
        drop(pending);
        assert_eq!(names(root.path()), ["file"]);
        assert_eq!(fs::read(&target).unwrap(), b"old");
        let pending = Pending::create(&target, b"new", None).unwrap();
        pending.commit().unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(names(root.path()), ["file"]);
    }
}
