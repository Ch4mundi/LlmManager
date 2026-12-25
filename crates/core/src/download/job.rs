//! One download from its start to the final names of its files.
//!
//! 1. Look at what is there already. Another file with one of the names ends the download before it
//!    has begun.
//! 2. Load the missing blocks into `.part` files, one file after the other.
//! 3. Compare every file with its checksum.
//! 4. Give all files their final names.
//!
//! It always begins with step 1, also after a restart. So every step only relies on what is really
//! on the disk, and an end between two of the final names is nothing special.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::Mutex;
use tokio::task;

use super::check::{Checked, check};
use super::journal::{Entry, FileEntry, Journal, Place, Stage};
use super::place::{Folder, Found, Identity, Root, part_name};
use super::transfer::{Live, Transfer};
use super::{Id, Problem, Setup};
use crate::control::Cancel;
use crate::hugging_face::Pieces;

/// Why a job has ended without a finished model
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stop {
    Problem(Problem),
    /// Something would have to be loaded, but the user has not asked for it since the start of the
    /// app.
    NotAsked,
}

impl<E: Into<Problem>> From<E> for Stop {
    fn from(problem: E) -> Self {
        Self::Problem(problem.into())
    }
}

/// Whether this download has created the `.part` file. Nothing else is ever written or deleted.
fn is_own(entry: &Entry, file: &FileEntry, part: &Found) -> bool {
    part.is_file
        && match file.part {
            Some(identity) => identity.is_same(part.identity),
            // The app has ended between creating it and writing that down. It has no content.
            None => entry.stage != Stage::New && part.size_bytes == 0,
        }
}

/// Which files have their final name already, as far as names and sizes tell it. An error if there
/// is something in the way.
pub(super) fn look(root: &Root, entry: &Entry) -> Result<Vec<bool>, Problem> {
    let mut named = Vec::new();
    for file in &entry.files {
        let place = entry.place(file);
        let Some(folder) = root.folder(&place.folder)? else {
            named.push(false);
            continue;
        };
        let path = || root.path().join(place.path());
        let found = folder.find(&place.name)?;
        if found.is_some_and(|found| !found.is_file || found.size_bytes != file.size_bytes) {
            return Err(Problem::OtherContent(path()));
        }
        let part = folder.find(&part_name(&place.name))?;
        if part.is_some_and(|part| !is_own(entry, file, &part)) {
            let part = root.path().join(part_name(&place.path()));
            return Err(Problem::ForeignPart(part));
        }
        named.push(found.is_some());
    }
    Ok(named)
}

/// Deletes the `.part` files of this download, and the folders that it has created if they are empty.
pub(super) fn clean_up(root: &Root, entry: &Entry) -> Result<(), Problem> {
    for file in &entry.files {
        let place = entry.place(file);
        if let Some(folder) = root.folder(&place.folder)? {
            delete_part(&folder, entry, file, &place)?;
        }
    }
    // From the inside to the outside
    let mut folders = entry.folders.clone();
    folders.sort();
    for folder in folders.iter().rev() {
        root.delete_empty_folder(folder)?;
    }
    Ok(())
}

fn delete_part(
    folder: &Folder,
    entry: &Entry,
    file: &FileEntry,
    place: &Place,
) -> Result<(), Problem> {
    let name = part_name(&place.name);
    let part = folder.find(&name)?;
    if part.is_some_and(|part| is_own(entry, file, &part)) {
        folder.delete(&name)?;
    }
    Ok(())
}

/// Ends a check on another thread when nobody waits for it any more.
struct CancelOnDrop(Cancel);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub(super) struct Job {
    pub setup: Rc<Setup>,
    pub pieces: Rc<Pieces>,
    pub journal: Rc<RefCell<Journal>>,
    pub live: Rc<Live>,
    pub id: Id,
    pub may_load: bool,
}

impl Job {
    pub async fn run(self) -> Result<(), Stop> {
        let entry = self.entry()?;
        let root = Root::open(&self.setup.models, entry.stage == Stage::New)?;
        let open = self.find_missing(&root).await?;
        self.begin(&root, &open)?;
        for &index in &open {
            self.load(&root, index).await?;
        }
        self.live.is_checking.set(true);
        let rest: u64 = open
            .iter()
            .map(|&index| entry.files[index].size_bytes)
            .sum();
        let done = entry.size_bytes() - rest;
        self.live.checked.store(done, Ordering::Relaxed);
        for &index in &open {
            self.check(&root, index).await?;
        }
        self.finish(&root, &open)
    }

    fn entry(&self) -> Result<Entry, Problem> {
        let journal = self.journal.borrow();
        let entry = journal.get(self.id).cloned();
        entry.ok_or_else(|| Problem::System("the download is gone".to_owned()))
    }

    /// Changes the list in memory and in the file.
    fn change(&self, change: impl FnOnce(&mut Entry)) -> Result<(), Problem> {
        let mut journal = self.journal.borrow_mut();
        let entry = journal.get_mut(self.id);
        change(entry.ok_or_else(|| Problem::System("the download is gone".to_owned()))?);
        Ok(journal.save()?)
    }

    /// The numbers of the files that do not have their final name yet. A file that has it must be the
    /// same one that would be loaded.
    async fn find_missing(&self, root: &Root) -> Result<Vec<usize>, Stop> {
        let entry = self.entry()?;
        let named = look(root, &entry)?;
        let mut open = Vec::new();
        for (index, file) in entry.files.iter().enumerate() {
            if !named[index] {
                open.push(index);
                continue;
            }
            let place = entry.place(file);
            let folder = self.folder(root, &place)?;
            self.live.is_checking.set(true);
            if self.compare(&folder, &place.name, file).await? != Checked::Right {
                return Err(Problem::OtherContent(root.path().join(place.path())).into());
            }
            delete_part(&folder, &entry, file, &place)?;
            // Counts as loaded.
            let count = file.block_count(entry.block_bytes);
            self.change(|entry| {
                entry.files[index].forget_content();
                entry.files[index].blocks = (0..count).collect();
            })?;
        }
        self.live.is_checking.set(false);
        Ok(open)
    }

    fn folder(&self, root: &Root, place: &Place) -> Result<Folder, Problem> {
        let folder = root.folder(&place.folder)?;
        folder.ok_or_else(|| Problem::NoFolder(root.path().join(&place.folder)))
    }

    /// Reads the file on another thread. Even with 3 GB per second, a large one takes seconds.
    async fn compare(
        &self,
        folder: &Folder,
        name: &str,
        file: &FileEntry,
    ) -> Result<Checked, Problem> {
        let mut content = folder.read(name)?;
        let (size_bytes, checksum) = (file.size_bytes, file.checksum);
        let progress = Arc::clone(&self.live.checked);
        let cancel = Cancel::default();
        let _guard = CancelOnDrop(cancel.clone());
        let compare = move || check(&mut content, size_bytes, checksum, &progress, &cancel);
        match task::spawn_blocking(compare).await {
            Ok(checked) => Ok(checked?),
            Err(error) => Err(Problem::System(error.to_string())),
        }
    }

    /// Makes the list agree with the disk, and creates the folders.
    fn begin(&self, root: &Root, open: &[usize]) -> Result<(), Stop> {
        let mut entry = self.entry()?;
        let block_bytes = entry.block_bytes;
        for &index in open {
            let file = &entry.files[index];
            let place = entry.place(file);
            let part = match root.folder(&place.folder)? {
                Some(folder) => folder.find(&part_name(&place.name))?,
                None => None,
            };
            let file = &mut entry.files[index];
            let length = part.map_or(0, |part| part.size_bytes);
            if part.is_none() {
                file.part = None;
            }
            // The file was deleted or cut off, so these blocks are gone.
            let ends = |block: &u64| (block + 1).saturating_mul(block_bytes).min(file.size_bytes);
            file.blocks.retain(|block| ends(block) <= length);
            let ends = |block: &u64, bytes: &u64| block * block_bytes + bytes;
            file.begun
                .retain(|block, bytes| ends(block, bytes) <= length);
        }

        let rest = entry.rest_bytes();
        if rest > 0 {
            if !self.may_load {
                return Err(Stop::NotAsked);
            }
            let free = (self.setup.mac.free_bytes)(root.path())?;
            let needed = rest.saturating_add(self.setup.options.reserve_bytes);
            if free < needed {
                return Err(Problem::DiskFull { needed, free }.into());
            }
        }
        if entry.stage == Stage::New || rest > 0 {
            entry.stage = Stage::Begun;
        }
        let folders = entry.all_folders();
        for folder in &folders {
            if root.folder(folder)?.is_none() && !entry.folders.contains(folder) {
                entry.folders.push(folder.clone());
            }
        }
        // Before anything is created: so there is never a file that nobody knows.
        self.change(|known| *known = entry)?;
        for folder in &folders {
            root.create_folder(folder)?;
        }
        Ok(())
    }

    async fn load(&self, root: &Root, index: usize) -> Result<(), Stop> {
        let entry = self.entry()?;
        let file = &entry.files[index];
        let place = entry.place(file);
        let folder = self.folder(root, &place)?;
        let name = part_name(&place.name);
        let part = match folder.find(&name)? {
            Some(found) if is_own(&entry, file, &found) => folder.open(&name)?,
            Some(_) => {
                let part = root.path().join(part_name(&place.path()));
                return Err(Problem::ForeignPart(part).into());
            }
            None => {
                let part = folder.create(&name)?;
                if !folder.can_rename(&name)? {
                    folder.delete(&name)?;
                    return Err(Problem::UnsuitableDisk.into());
                }
                part
            }
        };
        let identity = Identity::of(&part)?;
        if file.part != Some(identity) {
            // Somebody can have deleted the old one while another file was loading.
            self.change(|entry| {
                entry.files[index].part = Some(identity);
                entry.files[index].forget_content();
            })?;
        }
        let entry = self.entry()?;
        let file = &entry.files[index];
        let count = file.block_count(entry.block_bytes);
        let missing = (0..count).filter(|block| !file.blocks.contains(block));
        *self.live.part.borrow_mut() = Some((index, part.try_clone()?));
        let link = None;
        #[cfg(test)]
        let link = self.first_link().or(link);
        let transfer = Transfer {
            setup: Rc::clone(&self.setup),
            pieces: Rc::clone(&self.pieces),
            journal: Rc::clone(&self.journal),
            live: Rc::clone(&self.live),
            root: root.clone(),
            id: self.id,
            index,
            repo: entry.repo.clone(),
            sha: entry.sha.clone(),
            path: file.path.clone(),
            size_bytes: file.size_bytes,
            block_bytes: entry.block_bytes,
            part,
            missing: RefCell::new(missing.collect()),
            begun: file.begun.clone(),
            link: Mutex::new(link),
        };
        if !transfer.missing.borrow().is_empty() {
            Rc::new(transfer).load().await?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn first_link(&self) -> Option<(crate::hugging_face::Link, super::Since)> {
        let link = crate::hugging_face::Link::parse(self.setup.first_link.as_ref()?);
        Some((link, self.setup.mac.start_clock()))
    }

    /// Something wrong is deleted at once, so the next try loads it again.
    async fn check(&self, root: &Root, index: usize) -> Result<(), Stop> {
        let entry = self.entry()?;
        let file = &entry.files[index];
        let place = entry.place(file);
        let folder = self.folder(root, &place)?;
        if self.compare(&folder, &part_name(&place.name), file).await? == Checked::Right {
            return Ok(());
        }
        delete_part(&folder, &entry, file, &place)?;
        self.change(|entry| {
            entry.files[index].forget_content();
            entry.files[index].part = None;
        })?;
        Err(Problem::WrongChecksum(file.path.clone()).into())
    }

    /// Everything is complete and right. Does not wait for anything, so no command can come in
    /// between. If the app ends here, the next start does the rest.
    fn finish(&self, root: &Root, open: &[usize]) -> Result<(), Stop> {
        let entry = self.entry()?;
        let place = |index: usize| entry.place(&entry.files[index]);
        let taken = |index| Problem::OtherContent(root.path().join(place(index).path()));
        // Somebody else can have put a file there in the meantime. The next try compares it.
        let named = look(root, &entry)?;
        if let Some(&index) = open.iter().find(|&&index| named[index]) {
            return Err(taken(index).into());
        }
        self.change(|entry| entry.stage = Stage::Placing)?;
        // The first one comes last, because programs find the model by it.
        for &index in open.iter().rev() {
            let place = place(index);
            let folder = self.folder(root, &place)?;
            let renamed = folder.rename(&part_name(&place.name), &place.name);
            renamed.map_err(|error| match error.kind() {
                io::ErrorKind::AlreadyExists => taken(index),
                _ => error.into(),
            })?;
        }
        for folder in entry.all_folders() {
            if let Some(folder) = root.folder(&folder)? {
                folder.sync()?;
            }
        }
        // If this cannot be written, the next start compares the files once more. The model is
        // finished in any case.
        let _ = self.change(|entry| entry.stage = Stage::Done);
        Ok(())
    }
}
