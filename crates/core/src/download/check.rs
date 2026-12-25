//! Compares a file with the checksum that Hugging Face has announced.

use std::fs::File;
use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, Ordering};

use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::control::Cancel;
use crate::hugging_face::Checksum;

/// Large enough that reading does not slow down the SSD
const PIECE_BYTES: usize = 4 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Checked {
    Right,
    Wrong,
    Cancelled,
}

enum Hasher {
    Sha256(Sha256, [u8; 32]),
    GitSha1(Sha1, [u8; 20]),
}

impl Hasher {
    fn new(checksum: Checksum, size_bytes: u64) -> Self {
        match checksum {
            Checksum::Sha256(wanted) => Self::Sha256(Sha256::new(), wanted),
            Checksum::GitSha1(wanted) => {
                let start = format!("blob {size_bytes}\0");
                Self::GitSha1(Sha1::new_with_prefix(start), wanted)
            }
        }
    }

    fn add(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha256(hasher, _) => hasher.update(bytes),
            Self::GitSha1(hasher, _) => hasher.update(bytes),
        }
    }

    fn finish(self) -> bool {
        match self {
            Self::Sha256(hasher, wanted) => hasher.finalize()[..] == wanted,
            Self::GitSha1(hasher, wanted) => hasher.finalize()[..] == wanted,
        }
    }
}

/// Reads the whole file, which nobody has read from before. The bytes that are done are added to
/// `progress`.
pub(super) fn check(
    file: &mut File,
    size_bytes: u64,
    checksum: Checksum,
    progress: &AtomicU64,
    cancel: &Cancel,
) -> io::Result<Checked> {
    if file.metadata()?.len() != size_bytes {
        return Ok(Checked::Wrong);
    }
    // Else 17 GB would push other files out of the memory, for example the model that is running.
    // Nothing else depends on it, so an error does not matter.
    let _ = rustix::fs::fcntl_nocache(&*file, true);
    let mut hasher = Hasher::new(checksum, size_bytes);
    let mut piece = vec![0; PIECE_BYTES];
    loop {
        if cancel.is_cancelled() {
            return Ok(Checked::Cancelled);
        }
        let read = match file.read(&mut piece) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.add(&piece[..read]);
        progress.fetch_add(read as u64, Ordering::Relaxed);
    }
    Ok(if hasher.finish() {
        Checked::Right
    } else {
        Checked::Wrong
    })
}

#[cfg(test)]
pub(super) mod tests {
    use std::io::Write;
    use std::time::Instant;

    use super::*;
    use crate::hugging_face::parse_hex;

    /// As Hugging Face announces it: SHA-256 for large files, SHA-1 of git for small ones
    pub fn checksum(content: &[u8], large: bool) -> Checksum {
        if large {
            Checksum::Sha256(Sha256::digest(content).into())
        } else {
            let start = format!("blob {}\0", content.len());
            Checksum::GitSha1(
                Sha1::new_with_prefix(start)
                    .chain_update(content)
                    .finalize()
                    .into(),
            )
        }
    }

    fn result(content: &[u8], checksum: Checksum) -> (Checked, u64) {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(content).unwrap();
        let progress = AtomicU64::new(0);
        let mut again = file.reopen().unwrap();
        let size = content.len() as u64;
        let checked = check(&mut again, size, checksum, &progress, &Cancel::default());
        (checked.unwrap(), progress.into_inner())
    }

    #[test]
    fn known_checksums() {
        // From `shasum -a 256` and `git hash-object`
        let sha256 = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let git = "b6fc4c620b67d95f953a5c1c1230aaab5db5a1b0";
        let empty = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";
        let sha256 = Checksum::Sha256(parse_hex(sha256).unwrap());
        assert_eq!(result(b"hello", sha256), (Checked::Right, 5));
        let git = Checksum::GitSha1(parse_hex(git).unwrap());
        assert_eq!(result(b"hello", git), (Checked::Right, 5));
        let empty = Checksum::GitSha1(parse_hex(empty).unwrap());
        assert_eq!(result(b"", empty), (Checked::Right, 0));
        for checksum in [sha256, git, empty] {
            assert_eq!(result(b"hellO", checksum).0, Checked::Wrong);
        }
    }

    #[test]
    fn more_than_one_piece_and_other_lengths() {
        let mut content = vec![7; PIECE_BYTES * 2 + 3];
        let right = checksum(&content, true);
        assert_eq!(
            result(&content, right),
            (Checked::Right, content.len() as u64)
        );
        content[PIECE_BYTES] = 8;
        assert_eq!(result(&content, right).0, Checked::Wrong);

        // The right start of a file is not the file.
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"hello").unwrap();
        for size in [4, 6] {
            let progress = AtomicU64::new(0);
            let checksum = checksum(b"hello", true);
            let checked = check(&mut file, size, checksum, &progress, &Cancel::default());
            assert_eq!(checked.unwrap(), Checked::Wrong);
        }
    }

    #[test]
    fn a_check_can_be_cancelled() {
        let mut file = tempfile::tempfile().unwrap();
        file.set_len(1 << 40).unwrap();
        let cancel = Cancel::default();
        cancel.cancel();
        let checksum = checksum(b"", true);
        let checked = check(&mut file, 1 << 40, checksum, &AtomicU64::new(0), &cancel);
        assert_eq!(checked.unwrap(), Checked::Cancelled);
    }

    /// `LLM_CHECK_FILE=<large file> cargo test --release -p llm-core -- --ignored --nocapture speed_of`
    #[test]
    #[ignore = "needs a large file"]
    fn speed_of_a_check() {
        let Some(path) = std::env::var_os("LLM_CHECK_FILE") else {
            return;
        };
        for checksum in [checksum(b"", true), checksum(b"", false)] {
            let mut file = File::open(&path).unwrap();
            let size = file.metadata().unwrap().len();
            let (start, progress) = (Instant::now(), AtomicU64::new(0));
            check(&mut file, size, checksum, &progress, &Cancel::default()).unwrap();
            let speed = progress.into_inner() as f64 / 1e9 / start.elapsed().as_secs_f64();
            println!("{size} bytes in {:.2?}: {speed:.2} GB/s", start.elapsed());
        }
    }
}
