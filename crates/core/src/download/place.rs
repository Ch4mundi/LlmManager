//! Where the files of a download go. The only part of the downloads that creates, renames and
//! deletes something in the model folder. [`crate::removal`] uses it for the same reason.
//!
//! The model folder itself can be a symbolic link or on another disk. Below it, no link is followed:
//! the scanner does not follow them either, and one could lead anywhere. macOS checks that itself
//! each time a folder is opened, and everything else happens relative to the open folder. So nobody
//! can exchange a part of the path in between.

use std::fs::{self, File};
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, RenameFlags, Stat};
use rustix::io::Errno;

use super::Problem;

pub(super) fn part_name(name: &str) -> String {
    format!("{name}.part")
}

/// Tells a file from another one that has the same name later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Identity {
    pub inode: u64,
    /// Nanoseconds since 1970
    pub created: i64,
}

impl Identity {
    fn new(stat: &Stat) -> Self {
        let seconds = stat.st_birthtime.saturating_mul(1_000_000_000);
        Self {
            inode: stat.st_ino,
            created: seconds.saturating_add(stat.st_birthtime_nsec),
        }
    }

    pub fn of(file: &File) -> io::Result<Self> {
        Ok(Self::new(&rustix::fs::fstat(file)?))
    }

    /// Of something that may be anywhere. Does not follow a link at the end of the path.
    pub fn at(path: &Path) -> io::Result<Self> {
        Ok(Self::new(&rustix::fs::lstat(path)?))
    }

    /// Decides what may be written and deleted, so one number alone is not enough: another disk can
    /// have the same inode, and some disks have no exact time. Only an exact time can stand alone,
    /// because a file that comes back from a backup has another inode.
    pub fn is_same(self, other: Self) -> bool {
        const SECOND: i64 = 1_000_000_000;
        let is_exact = self.created % SECOND != 0;
        let is_near = self.created.abs_diff(other.created) < 2 * SECOND.unsigned_abs();
        is_exact && self.created == other.created || is_near && self.inode == other.inode
    }
}

/// Something with the wanted name
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub is_file: bool,
    pub is_folder: bool,
    pub size_bytes: u64,
    pub identity: Identity,
}

impl Found {
    fn new(stat: &Stat) -> Self {
        let kind = FileType::from_raw_mode(stat.st_mode);
        Self {
            is_file: kind.is_file(),
            is_folder: kind.is_dir(),
            size_bytes: u64::try_from(stat.st_size).unwrap_or(0),
            identity: Identity::new(stat),
        }
    }
}

/// The model folder, without links in its path
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Root(PathBuf);

impl Root {
    /// Only creates the folder if `create` says so and if there is really nothing. A link that leads
    /// nowhere can mean that a disk is not connected.
    pub fn open(models: &Path, create: bool) -> Result<Self, Problem> {
        if create && fs::symlink_metadata(models).is_err() {
            fs::create_dir_all(models)?;
        }
        match models.canonicalize() {
            Ok(path) if path.is_dir() => Ok(Self(path)),
            Ok(_) => Err(Problem::NoFolder(models.to_owned())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err(Problem::NoFolder(models.to_owned()))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// `None` if it does not exist. `folder` is relative and was checked before.
    pub fn folder(&self, folder: &str) -> Result<Option<Folder>, Problem> {
        let path = self.0.join(folder);
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW_ANY | OFlags::CLOEXEC;
        match rustix::fs::openat(CWD, &path, flags, Mode::empty()) {
            Ok(folder) => Ok(Some(Folder(folder))),
            Err(Errno::NOENT) => Ok(None),
            Err(Errno::LOOP) => Err(Problem::SymbolicLink(path)),
            // A file has the name of the folder.
            Err(Errno::NOTDIR) => Err(Problem::OtherContent(path)),
            Err(error) => Err(io::Error::from(error).into()),
        }
    }

    /// The folder above it must exist.
    pub fn create_folder(&self, folder: &str) -> Result<(), Problem> {
        let (above, name) = folder.rsplit_once('/').unwrap_or(("", folder));
        let above = self.folder(above)?;
        let above = above.ok_or_else(|| Problem::NoFolder(self.0.clone()))?;
        match rustix::fs::mkdirat(&above.0, name, Mode::from_raw_mode(0o755)) {
            Ok(()) | Err(Errno::EXIST) => Ok(()),
            Err(error) => Err(io::Error::from(error).into()),
        }
    }

    /// macOS refuses it if there is anything in the folder. That is no error.
    pub fn delete_empty_folder(&self, folder: &str) -> Result<(), Problem> {
        let (above, name) = folder.rsplit_once('/').unwrap_or(("", folder));
        if let Some(above) = self.folder(above)? {
            let _ = rustix::fs::unlinkat(&above.0, name, AtFlags::REMOVEDIR);
        }
        Ok(())
    }
}

/// An open folder. All names are only names, without a path.
pub(crate) struct Folder(OwnedFd);

impl Folder {
    /// Ignores the case like the disks of most Macs, also on a disk that does not.
    pub fn find(&self, name: &str) -> io::Result<Option<Found>> {
        let look = |name: &str| match rustix::fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => Ok(Some(Found::new(&stat))),
            Err(Errno::NOENT) => Ok(None),
            Err(error) => Err(io::Error::from(error)),
        };
        if let Some(found) = look(name)? {
            return Ok(Some(found));
        }
        for entry in Dir::read_from(&self.0)? {
            let entry = entry?;
            let other = entry.file_name().to_str().unwrap_or_default();
            if other.eq_ignore_ascii_case(name) {
                return look(other);
            }
        }
        Ok(None)
    }

    /// Fails if there is anything with this name.
    pub fn create(&self, name: &str) -> io::Result<File> {
        self.file(name, OFlags::RDWR | OFlags::CREATE | OFlags::EXCL)
    }

    pub fn open(&self, name: &str) -> io::Result<File> {
        self.file(name, OFlags::RDWR)
    }

    /// Also works for a file that nobody may change.
    pub fn read(&self, name: &str) -> io::Result<File> {
        self.file(name, OFlags::RDONLY)
    }

    fn file(&self, name: &str, more: OFlags) -> io::Result<File> {
        let flags = more | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let file = rustix::fs::openat(&self.0, name, flags, Mode::from_raw_mode(0o644))?;
        Ok(file.into())
    }

    /// Never replaces anything: macOS checks and renames in one step.
    pub fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let flags = RenameFlags::NOREPLACE;
        Ok(rustix::fs::renameat_with(
            &self.0, from, &self.0, to, flags,
        )?)
    }

    /// Brings something from another folder of the same disk. Never replaces anything either.
    pub fn bring(&self, from: &Path, name: &str) -> io::Result<()> {
        match rustix::fs::renameat_with(CWD, from, &self.0, name, RenameFlags::NOREPLACE) {
            // Such a disk cannot do both in one step, see below.
            Err(Errno::NOTSUP | Errno::OPNOTSUPP | Errno::INVAL) if self.find(name)?.is_none() => {
                Ok(rustix::fs::renameat(CWD, from, &self.0, name)?)
            }
            result => Ok(result?),
        }
    }

    /// The names of everything in the folder
    pub fn names(&self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(&self.0)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name != "." && name != ".." {
                names.push(name);
            }
        }
        Ok(names)
    }

    /// Whether [`Self::rename`] works on this disk. With exFAT it does not, and that has to be known
    /// before a download and not after it. Changes the case of the name and changes it back, because
    /// macOS always allows it if both names are the same.
    pub fn can_rename(&self, name: &str) -> io::Result<bool> {
        let (other, flags) = (name.to_ascii_uppercase(), RenameFlags::NOREPLACE);
        match rustix::fs::renameat_with(&self.0, name, &self.0, &other, flags) {
            Ok(()) => self.rename(&other, name).map(|()| true),
            Err(Errno::EXIST) => Ok(true),
            Err(Errno::NOTSUP | Errno::OPNOTSUPP | Errno::INVAL) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub fn delete(&self, name: &str) -> io::Result<()> {
        Ok(rustix::fs::unlinkat(&self.0, name, AtFlags::empty())?)
    }

    /// After this, renamed files keep their names also without power.
    pub fn sync(&self) -> io::Result<()> {
        Ok(rustix::fs::fcntl_fullfsync(&self.0)?)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn what_counts_as_the_same_file() {
        let file = |inode, created| Identity { inode, created };
        let exact = 1_798_157_865_021_703_606;
        let rounded = 1_798_157_865_000_000_000;
        let own = file(7, exact);
        assert!(own.is_same(own));
        // From a backup, and on a disk that rounds the time
        assert!(own.is_same(file(8, exact)));
        assert!(own.is_same(file(7, rounded)));
        assert!(!own.is_same(file(8, exact + 1)));
        assert!(!own.is_same(file(7, exact + 60_000_000_000)));
        // Created in the same second, or on a disk without any time
        assert!(!file(7, rounded).is_same(file(8, rounded)));
        assert!(!file(7, 0).is_same(file(8, 0)));
    }

    fn folder() -> (tempfile::TempDir, Root, Folder) {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::open(temp.path(), false).unwrap();
        let folder = root.folder("").unwrap().unwrap();
        (temp, root, folder)
    }

    #[test]
    fn a_rename_never_replaces_anything() {
        let (temp, _, folder) = folder();
        let path = |name: &str| temp.path().join(name);
        fs::write(path("new.part"), "new").unwrap();
        fs::write(path("old"), "old").unwrap();
        fs::create_dir(path("folder")).unwrap();
        symlink("nowhere", path("link")).unwrap();
        for name in ["old", "folder", "link"] {
            let error = folder.rename("new.part", name).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{name}");
        }
        if path("OLD").exists() {
            let error = folder.rename("new.part", "Old").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        }
        assert_eq!(fs::read(path("old")).unwrap(), b"old");
        assert!(folder.can_rename("new.part").unwrap());
        assert!(folder.can_rename("missing.part").is_err());
        folder.rename("new.part", "new").unwrap();
        folder.sync().unwrap();
        assert_eq!(fs::read(path("new")).unwrap(), b"new");
        assert!(!path("new.part").exists());
    }

    #[test]
    fn names_are_found_in_every_case() {
        let (temp, _, folder) = folder();
        fs::write(temp.path().join("Model-Q8_0.gguf"), "12345").unwrap();
        for name in ["Model-Q8_0.gguf", "model-q8_0.GGUF"] {
            let found = folder.find(name).unwrap().unwrap();
            assert!(found.is_file && found.size_bytes == 5, "{name}");
        }
        assert_eq!(folder.find("Model-Q8.gguf").unwrap(), None);
        symlink("Model-Q8_0.gguf", temp.path().join("link")).unwrap();
        assert!(!folder.find("link").unwrap().unwrap().is_file);
        assert!(folder.open("link").is_err());
        assert!(folder.create("link").is_err());
    }

    #[test]
    fn no_link_below_the_model_folder_is_followed() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real");
        fs::create_dir_all(real.join("a/b")).unwrap();
        fs::create_dir(temp.path().join("other")).unwrap();
        // The model folder itself may be one.
        let models = temp.path().join("models");
        symlink(&real, &models).unwrap();
        let root = Root::open(&models, false).unwrap();
        assert!(root.folder("a/b").unwrap().is_some());
        assert!(root.folder("a/c").unwrap().is_none());

        symlink(temp.path().join("other"), real.join("a/out")).unwrap();
        symlink("b", real.join("a/in")).unwrap();
        fs::write(real.join("a/file"), "").unwrap();
        for link in ["a/out", "a/in", "a/out/deeper"] {
            let refused = root.folder(link).map(|_| ());
            assert!(matches!(refused, Err(Problem::SymbolicLink(_))), "{link}");
        }
        assert!(root.create_folder("a/out/new").is_err());
        assert!(root.delete_empty_folder("a/out/new").is_err());
        let refused = root.folder("a/file").map(|_| ());
        assert!(matches!(refused, Err(Problem::OtherContent(_))));
        assert_eq!(fs::read_dir(temp.path().join("other")).unwrap().count(), 0);
    }

    #[test]
    fn folders_come_and_go() {
        let temp = tempfile::tempdir().unwrap();
        let models = temp.path().join("deep/models");
        let missing = Problem::NoFolder(models.clone());
        assert_eq!(Root::open(&models, false), Err(missing.clone()));
        let root = Root::open(&models, true).unwrap();
        for folder in ["a", "a/b", "a/b"] {
            root.create_folder(folder).unwrap();
        }
        root.delete_empty_folder("a").unwrap();
        assert!(models.join("a/b").exists());
        for folder in ["a/b", "a", "a", "x/y"] {
            root.delete_empty_folder(folder).unwrap();
        }
        assert!(!models.join("a").exists());

        // A disk that is not connected
        fs::remove_dir_all(&models).unwrap();
        symlink(temp.path().join("disk"), &models).unwrap();
        assert_eq!(Root::open(&models, true), Err(missing));
        assert!(!temp.path().join("disk").exists());
    }

    #[test]
    fn another_file_with_the_same_name_is_noticed() {
        let (temp, _, folder) = folder();
        let file = folder.create("a.part").unwrap();
        let first = Identity::of(&file).unwrap();
        assert!(folder.create("a.part").is_err());
        let found = folder.find("a.part").unwrap().unwrap();
        assert!(found.identity.is_same(first));
        fs::rename(temp.path().join("a.part"), temp.path().join("b.part")).unwrap();
        let second = Identity::of(&folder.create("a.part").unwrap()).unwrap();
        assert!(!second.is_same(first));
        let moved = folder.find("b.part").unwrap().unwrap();
        assert!(moved.identity.is_same(first));
    }
}
