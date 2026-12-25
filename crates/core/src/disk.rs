//! Free space on the disk with the models.

use std::io;
use std::path::Path;

use crate::paths::Paths;

/// Bytes that can be written right now. The Finder may show more, because it also counts files
/// that macOS would delete when space runs out.
pub fn free_bytes(paths: &Paths) -> io::Result<u64> {
    match free_at(&paths.lmstudio_models) {
        // Without LM Studio, the home folder tells the same.
        Err(error) if error.kind() == io::ErrorKind::NotFound => free_at(&paths.home),
        result => result,
    }
}

/// The same for the disk on which `path` is
pub(crate) fn free_at(path: &Path) -> io::Result<u64> {
    let disk = rustix::fs::statvfs(path)?;
    Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_with_and_without_the_model_folder() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        assert!(free_bytes(&paths).unwrap() > 0);
        std::fs::create_dir_all(&paths.lmstudio_models).unwrap();
        assert!(free_bytes(&paths).unwrap() > 0);

        let nowhere = Paths::under(&root.path().join("missing"));
        assert!(free_bytes(&nowhere).is_err());
    }
}
