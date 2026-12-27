//! Moves files of LM Studio into the Trash and back again.
//!
//! No link is followed below the model folder, also not in the middle of a path: every folder is
//! opened by [`Root::folder`], and macOS checks the whole path itself. Only the Trash takes a path and
//! not an open folder. So what arrives there is compared with what was meant, and goes back if it is
//! something else.

use std::collections::{BTreeSet, HashSet};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::{fs, mem};

use super::plan::{FINDER_FILE, Plan};
use super::{Failure, Trash, UndoError, Why};
use crate::atomic_file;
use crate::download::Problem;
use crate::download::place::{Folder, Identity, Root};
use crate::paths::Paths;
use crate::scan::walk;

/// What the Finder notes about a folder has some KB. Something larger is not from the Finder.
const MAX_FINDER_FILE: u64 = 1 << 20;

/// What was moved, and which folders were removed because nothing was left in them
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Taken {
    moved: Vec<Moved>,
    /// From the inside to the outside
    emptied: Vec<Emptied>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Moved {
    /// Below the model folder
    folder: String,
    name: String,
    /// In the Trash
    place: PathBuf,
    identity: Identity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Emptied {
    folder: String,
    permissions: u32,
    /// What the Finder has noted about it
    finder_file: Option<Vec<u8>>,
}

pub(super) fn open(paths: &Paths) -> Result<Root, Failure> {
    Root::open(&paths.lmstudio_models, false).map_err(|problem| why(problem).into())
}

fn why(problem: Problem) -> Why {
    match problem {
        Problem::SymbolicLink(path) => Why::SymbolicLink(path),
        problem => Why::System(problem.to_string()),
    }
}

/// Moves everything or, after an error, nothing. `occupied` are the folders in which a download wants
/// to go on.
pub(super) fn take(
    root: &Root,
    trash: &Trash,
    plan: &Plan,
    occupied: &HashSet<String>,
) -> Result<Taken, Failure> {
    let mut taken = Taken::default();
    let result = choose(root, plan, occupied).and_then(|items| {
        items
            .iter()
            .try_for_each(|item| taken.take(root, trash, item))
    });
    if let Err(why) = result {
        let stuck = taken.put_back(root);
        return Err(Failure { why, stuck });
    }
    for index in 0..taken.moved.len() {
        let folder = taken.moved[index].folder.clone();
        taken.remove_empty(root, &folder, occupied);
    }
    Ok(taken)
}

/// Whole folders where everything in them belongs to the plan, else single files. Without the folder
/// of the publisher: in the Trash, nobody would know what is in it.
fn choose(root: &Root, plan: &Plan, occupied: &HashSet<String>) -> Result<Vec<String>, Why> {
    let outside = |path: &Path| Why::System(format!("{} is not a model", path.display()));
    let mut files = BTreeSet::new();
    for file in &plan.files {
        // The path of the scan can lead over a link to the model folder, the one of `root` does not.
        let relative = file.path.strip_prefix(&plan.root);
        let relative = relative.ok().and_then(Path::to_str);
        let is_name = |part: Component| matches!(part, Component::Normal(_));
        let relative = relative.filter(|path| Path::new(path).components().all(is_name));
        files.insert(relative.ok_or_else(|| outside(&file.path))?.to_owned());
    }
    let is_whole = |folder: &str| {
        let is_used = |other: &String| Path::new(other).starts_with(folder.to_lowercase());
        let mut problems = Vec::new();
        let found = walk(&root.path().join(folder), &mut problems);
        let belongs = |path: &PathBuf| {
            path.ends_with(FINDER_FILE)
                || (path.to_str()).is_some_and(|path| files.contains(&format!("{folder}/{path}")))
        };
        // A link is a problem for `walk`, so a folder with one is not whole.
        problems.is_empty() && found.keys().all(belongs) && !occupied.iter().any(is_used)
    };
    let mut items: Vec<String> = Vec::new();
    for file in &files {
        let is_inside = |item: &String| Path::new(file).starts_with(item);
        if items.iter().any(is_inside) {
            continue;
        }
        let folders = file.match_indices('/').map(|(end, _)| &file[..end]).skip(1);
        let whole = folders.into_iter().find(|folder| is_whole(folder));
        items.push(whole.unwrap_or(file).to_owned());
    }
    Ok(items)
}

fn parts(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn folder_of(root: &Root, folder: &str) -> Result<Folder, Why> {
    let open = root.folder(folder).map_err(why)?;
    open.ok_or_else(|| Why::System(format!("{} is gone", root.path().join(folder).display())))
}

impl Taken {
    pub fn places(&self) -> impl Iterator<Item = &Path> {
        self.moved.iter().map(|moved| moved.place.as_path())
    }

    fn take(&mut self, root: &Root, trash: &Trash, item: &str) -> Result<(), Why> {
        let system = |error: io::Error| Why::System(error.to_string());
        let (folder, name) = parts(item);
        let path = root.path().join(item);
        let found = folder_of(root, folder)?.find(name).map_err(system)?;
        let found = found.ok_or_else(|| Why::System(format!("{} is gone", path.display())))?;
        if !found.is_file && !found.is_folder {
            return Err(Why::SymbolicLink(path));
        }
        let place = trash
            .take(&path)
            .map_err(|error| Why::Trash(error.to_string()))?;
        self.moved.push(Moved {
            folder: folder.to_owned(),
            name: name.to_owned(),
            identity: found.identity,
            place: place.clone(),
        });
        match Identity::at(&place) {
            Ok(identity) if !identity.is_same(found.identity) => {
                // Somebody has exchanged the file or a folder above it at this moment.
                Err(Why::System(format!("{} was exchanged", path.display())))
            }
            // Without the right to look into the Trash, nobody can compare them.
            _ => Ok(()),
        }
    }

    /// Removes this folder and those above it, as long as nothing is in them.
    fn remove_empty(&mut self, root: &Root, folder: &str, occupied: &HashSet<String>) {
        let mut folder = folder;
        while !folder.is_empty() && !occupied.contains(&folder.to_lowercase()) {
            let Some(emptied) = remove_if_empty(root, folder) else {
                return;
            };
            self.emptied.push(emptied);
            folder = parts(folder).0;
        }
    }

    /// After an error. The result are the places in the Trash of everything that did not come back.
    pub fn put_back(mut self, root: &Root) -> Vec<PathBuf> {
        create_folders(root, &self.emptied);
        let moved = mem::take(&mut self.moved).into_iter().rev();
        let stuck = moved.filter(|moved| moved.bring_back(root).is_err());
        stuck.map(|moved| moved.place).collect()
    }

    /// Whether everything can come back. Whatever is back already is fine, so an undo can be repeated.
    pub fn check(&self, root: &Root) -> Result<(), UndoError> {
        for moved in &self.moved {
            if moved.is_back(root) {
                continue;
            }
            match Identity::at(&moved.place) {
                Ok(identity) if !identity.is_same(moved.identity) => return Err(UndoError::Gone),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(UndoError::Gone);
                }
                // Without the right to look into the Trash, moving it back will tell.
                _ => {}
            }
            let folder = root.folder(&moved.folder);
            let folder = folder.map_err(|problem| super::failed(why(problem).to_string()))?;
            let found = folder.map(|folder| folder.find(&moved.name)).transpose();
            match found {
                Ok(None | Some(None)) => {}
                Ok(Some(Some(_))) => return Err(UndoError::Taken(moved.path(root))),
                Err(error) => return Err(super::failed(error.to_string())),
            }
        }
        Ok(())
    }

    /// Everything or, after an error, nothing
    pub fn bring_back(&self, root: &Root) -> Result<(), UndoError> {
        let mut created = create_folders(root, &self.emptied);
        // Somebody else may have removed a folder since.
        for moved in &self.moved {
            created.extend(create_missing(root, &moved.folder));
        }
        let mut done: Vec<&Moved> = Vec::new();
        for moved in self.moved.iter().filter(|moved| !moved.is_back(root)) {
            let Err(error) = moved.bring_back(root) else {
                done.push(moved);
                continue;
            };
            let again = done.iter().filter(|moved| moved.take_again(root).is_err());
            let stuck = again.map(|moved| moved.path(root)).collect();
            for folder in created.iter().rev() {
                remove_if_empty(root, folder);
            }
            return Err(match error.kind() {
                io::ErrorKind::NotFound => UndoError::Gone,
                io::ErrorKind::AlreadyExists => UndoError::Taken(moved.path(root)),
                _ => UndoError::Files {
                    message: error.to_string(),
                    stuck,
                },
            });
        }
        Ok(())
    }
}

impl Moved {
    fn path(&self, root: &Root) -> PathBuf {
        root.path().join(&self.folder).join(&self.name)
    }

    fn folder(&self, root: &Root) -> io::Result<Folder> {
        folder_of(root, &self.folder).map_err(io::Error::other)
    }

    fn is_back(&self, root: &Root) -> bool {
        let found = self.folder(root).and_then(|folder| folder.find(&self.name));
        matches!(found, Ok(Some(found)) if found.identity.is_same(self.identity))
    }

    fn bring_back(&self, root: &Root) -> io::Result<()> {
        self.folder(root)?.bring(&self.place, &self.name)
    }

    fn take_again(&self, root: &Root) -> io::Result<()> {
        // The place was free until a moment ago, and only this app knows it.
        fs::rename(self.path(root), &self.place)
    }
}

/// `None` if something is in the folder, or if it cannot be removed. Then it is as before.
fn remove_if_empty(root: &Root, folder: &str) -> Option<Emptied> {
    let path = root.path().join(folder);
    let open = root.folder(folder).ok()??;
    let permissions = fs::symlink_metadata(&path).ok()?.permissions().mode();
    let names = open.names().ok()?;
    let finder_file = match &names[..] {
        [] => None,
        [name] if name == FINDER_FILE => {
            let found = open.find(name).ok()??;
            let is_known = found.is_file && found.size_bytes <= MAX_FINDER_FILE;
            let content = fs::read(path.join(name)).ok().filter(|_| is_known)?;
            open.delete(name).ok()?;
            Some(content)
        }
        _ => return None,
    };
    let emptied = Emptied {
        folder: folder.to_owned(),
        permissions,
        finder_file,
    };
    let _ = root.delete_empty_folder(folder);
    if root.folder(folder).is_ok_and(|folder| folder.is_none()) {
        return Some(emptied);
    }
    // Somebody has put something into it at this moment.
    emptied.write_finder_file(root);
    None
}

/// The result are those that did not exist, from the outside to the inside. If one cannot be created,
/// the files in it cannot come back, and that is the error to report.
fn create_folders(root: &Root, emptied: &[Emptied]) -> Vec<String> {
    let mut created = Vec::new();
    for emptied in emptied.iter().rev() {
        let is_there = root.folder(&emptied.folder);
        if !matches!(is_there, Ok(None)) || root.create_folder(&emptied.folder).is_err() {
            continue;
        }
        let path = root.path().join(&emptied.folder);
        let _ = fs::set_permissions(path, PermissionsExt::from_mode(emptied.permissions));
        emptied.write_finder_file(root);
        created.push(emptied.folder.clone());
    }
    created
}

/// The folder and those above it, with the usual rights. The result are those that did not exist.
fn create_missing(root: &Root, folder: &str) -> Vec<String> {
    let above = folder.match_indices('/').map(|(end, _)| &folder[..end]);
    let missing = above.chain([folder]).filter(|folder| {
        let is_missing = matches!(root.folder(folder), Ok(None));
        is_missing && root.create_folder(folder).is_ok()
    });
    missing.map(str::to_owned).collect()
}

impl Emptied {
    fn write_finder_file(&self, root: &Root) {
        if let Some(content) = &self.finder_file {
            // Only how the Finder shows the folder
            let path = root.path().join(&self.folder).join(FINDER_FILE);
            let _ = atomic_file::write(&path, content);
        }
    }
}
