//! Commands in every phase, what is there already, a full disk and a second copy of the app.

use std::os::unix::fs::symlink;

use super::*;
use crate::gguf::testing::GgufBuilder;
use crate::model::Status;
use crate::scan::scan;

/// Slow enough that a test can do something in the middle
const SLOW: Option<(usize, Duration)> = Some((2500, Duration::from_millis(5)));

/// Usually less than 0.5 s, but a Mac that has much to do takes longer to write the last block.
/// Without the pause it would be more than 10 s.
const SOON: Duration = Duration::from_secs(3);

fn slow_hub(size: usize) -> Hub {
    let hub = Hub::new(&[(ONE, size)]);
    hub.world().pace = SLOW;
    hub
}

fn full_name() -> String {
    format!("maker/Model/{ONE}")
}

#[test]
fn one_after_the_other() {
    let (desk, hub) = (Desk::new(), slow_hub(95_000));
    let downloads = desk.open(&hub).unwrap();
    let ids = ["A", "B", "C"].map(|name| downloads.add(hub.order_of(name, Format::Gguf)).unwrap());
    let phases = || ids.map(|id| downloads.phase(id));
    downloads.wait_until_loading(ids[0], 20_000);
    assert_eq!(phases(), [Phase::Loading, Phase::Waiting, Phase::Waiting]);
    assert_eq!(desk.files(), [format!("maker/A/{ONE}.part")]);

    // The next one takes over, and the first one waits for the end of it.
    downloads.pause(ids[0]);
    downloads.wait_until_loading(ids[1], 20_000);
    assert_eq!(
        phases(),
        [Phase::Paused(None), Phase::Loading, Phase::Waiting]
    );
    downloads.resume(ids[0]).unwrap();
    assert_eq!(phases(), [Phase::Waiting, Phase::Loading, Phase::Waiting]);
    downloads.wait_until_loading(ids[0], 20_000);
    assert_eq!(phases(), [Phase::Loading, Phase::Done, Phase::Waiting]);
    downloads.wait_until(ids[2], |download| download.phase == Phase::Done);
    assert_eq!(phases(), [Phase::Done, Phase::Done, Phase::Done]);
    assert_eq!(
        desk.files(),
        ["A", "B", "C"].map(|name| format!("maker/{name}/{ONE}"))
    );

    // Only the entry in the list disappears.
    downloads.cancel(ids[1]);
    while downloads.get(ids[1]).is_some() {
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(desk.files().len(), 3);
}

/// A pause and the end of the app are fast, also if nothing arrives.
#[test]
fn a_pause_in_every_phase() {
    let (mut desk, hub) = (Desk::new(), slow_hub(195_000));
    desk.options.silence = Duration::from_secs(1000);
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    let other = downloads.add(hub.order_of("Other", Format::Gguf)).unwrap();
    let pause = |id: Id| {
        let start = Instant::now();
        downloads.pause(id);
        downloads.wait_until(id, |download| download.phase == Phase::Paused(None));
        assert!(start.elapsed() < SOON);
    };
    pause(other);
    let before = downloads.wait_until_loading(id, 50_000);
    assert!(desk.awake.load(Ordering::Relaxed) == 1);
    pause(id);
    assert!(desk.awake.load(Ordering::Relaxed) == 0);
    let paused = downloads.get(id).unwrap();
    assert!(paused.loaded_bytes >= before.loaded_bytes);
    assert_eq!((paused.bytes_per_second, paused.time_left), (None, None));

    // Nobody answers.
    hub.world().always = Some(Fault::Silent(0));
    downloads.resume(id).unwrap();
    let asked = hub.server.requests().len();
    while hub.server.requests().len() < asked + 3 {
        thread::sleep(Duration::from_millis(2));
    }
    pause(id);
    downloads.resume(id).unwrap();
    thread::sleep(Duration::from_millis(50));
    let start = Instant::now();
    drop(downloads);
    assert!(start.elapsed() < SOON);

    // After a restart, nothing happens until somebody asks for it.
    hub.world().always = None;
    let requests = hub.server.requests().len();
    let downloads = desk.open(&hub).unwrap();
    let state = downloads.watch().borrow().clone();
    let paused = |download: &Download| download.phase == Phase::Paused(None);
    assert!(state.downloads.len() == 2 && state.downloads.iter().all(paused));
    thread::sleep(Duration::from_millis(100));
    assert_eq!(hub.server.requests().len(), requests);
    downloads.resume(id).unwrap();
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    assert_eq!(fs::read(desk.path(&full_name())).unwrap(), hub.content(ONE));
}

/// Also the blocks that are only half there, and also after the end of the app.
#[test]
fn a_pause_keeps_everything_that_is_loaded() {
    let size = 395_000;
    let (desk, hub) = (Desk::new(), slow_hub(size));
    // Writing a block to the disk must not take longer than loading it, or there is never a half one.
    hub.world().pace = Some((1700, Duration::from_millis(20)));
    let mut downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    let mut loaded = 0;
    let mut halves = 0;
    for round in 0..6 {
        let before = downloads.wait_until_loading(id, loaded + 12_000);
        assert!(before.loaded_bytes >= loaded);
        if round % 2 == 0 {
            downloads.pause(id);
            downloads.wait_for_end(id);
        } else {
            drop(downloads);
            downloads = desk.open(&hub).unwrap();
        }
        let paused = downloads.get(id).unwrap();
        assert_eq!(paused.phase, Phase::Paused(None));
        assert!(paused.loaded_bytes >= before.loaded_bytes);
        loaded = paused.loaded_bytes;
        assert_eq!(desk.check_list(&hub), loaded);
        halves += usize::from(desk.journal().contains("\nbegun = "));
        hub.world().sent.clear();
        downloads.resume(id).unwrap();
    }
    assert!(halves >= 3, "{halves}");
    // Nothing at all is loaded twice.
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    assert_eq!(hub.sent_bytes(), size as u64 - loaded);
    assert_eq!(fs::read(desk.path(&full_name())).unwrap(), hub.content(ONE));
    assert!(!desk.journal().contains("\nbegun = "));
}

/// The numbers for the unfinished blocks can be missing, as in an old list, or wrong.
#[test]
fn a_list_with_other_numbers_for_unfinished_blocks() {
    let (desk, hub) = (Desk::new(), slow_hub(195_000));
    hub.world().pace = Some((1700, Duration::from_millis(20)));
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    downloads.wait_until_loading(id, 50_000);
    drop(downloads);
    let journal = desk.journal();
    let line = journal.lines().find(|line| line.starts_with("begun = "));
    let line = format!("{}\n", line.unwrap());
    let set = |text: &str| {
        let journal = journal.replace(&line, text);
        fs::write(desk.paths.downloads_file(), journal).unwrap();
    };

    set("");
    let whole_blocks = desk.check_list(&hub);
    assert!(whole_blocks.is_multiple_of(BLOCK) && whole_blocks > 0);
    let downloads = desk.open(&hub).unwrap();
    assert_eq!(downloads.get(id).unwrap().loaded_bytes, whole_blocks);
    drop(downloads);

    // More than there is on the disk: the end of the file would never be loaded. The checksum
    // notices it, and nothing gets the final name.
    let last = 195_000 / BLOCK;
    set(&format!("begun = \"{last}:4999\"\n"));
    let part = desk.path(&format!("{}.part", full_name()));
    let file = File::options().write(true).open(&part).unwrap();
    file.set_len(195_000).unwrap();
    hub.world().pace = None;
    let downloads = desk.open(&hub).unwrap();
    downloads.resume(id).unwrap();
    let wrong = Phase::Failed(Problem::WrongChecksum(ONE.to_owned()));
    assert_eq!(downloads.wait_for_end(id), wrong);
    assert!(desk.files().is_empty());
    downloads.resume(id).unwrap();
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    assert_eq!(fs::read(desk.path(&full_name())).unwrap(), hub.content(ONE));
}

/// What follows a finished download, such as an entry in the model list, happens once.
#[test]
fn what_follows_is_noted() {
    let (desk, hub) = (Desk::new(), slow_hub(95_000));
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    // Not before it is finished
    downloads.settle(id);
    downloads.wait_until_loading(id, 20_000);
    assert!(!downloads.get(id).unwrap().is_settled);
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    assert!(!desk.journal().contains("settled"));
    drop(downloads);
    let downloads = desk.open(&hub).unwrap();
    assert!(!downloads.get(id).unwrap().is_settled);
    downloads.settle(id);
    downloads.wait_until(id, |download| download.is_settled);
    drop(downloads);
    let downloads = desk.open(&hub).unwrap();
    assert!(downloads.get(id).unwrap().is_settled);
    assert!(desk.journal().contains("\nsettled = true\n"));
}

/// The check of a large file on another thread ends too.
#[test]
fn a_pause_and_the_end_during_a_check() {
    let (desk, hub) = (Desk::new(), slow_hub(100));
    let size = 8 << 30;
    let mut order = hub.order(Format::Gguf);
    order.version.files[0].size_bytes = size;
    desk.write(&full_name(), "");
    let file = File::options()
        .write(true)
        .open(desk.path(&full_name()))
        .unwrap();
    file.set_len(size).unwrap();

    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(order).unwrap();
    let is_checking = |download: &Download| matches!(download.phase, Phase::Checking { checked_bytes } if checked_bytes > 0);
    downloads.wait_until(id, is_checking);
    let start = Instant::now();
    downloads.pause(id);
    downloads.wait_until(id, |download| download.phase == Phase::Paused(None));
    downloads.resume(id).unwrap();
    downloads.wait_until(id, is_checking);
    drop(downloads);
    assert!(start.elapsed() < 2 * SOON);
    assert_eq!(desk.files(), [full_name()]);
}

#[test]
fn cancelling_only_deletes_what_it_has_created() {
    let (desk, hub) = (Desk::new(), slow_hub(195_000));
    let downloads = desk.open(&hub).unwrap();
    let gone = |id: Id| {
        let start = Instant::now();
        downloads.cancel(id);
        while downloads.get(id).is_some() {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(2));
        }
    };
    // While it loads: the folders were not there before.
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    downloads.wait_until_loading(id, 50_000);
    gone(id);
    assert!(!desk.path("maker").exists() && desk.paths.lmstudio_models.exists());

    // Files of others in the same folder, and one of them also unfinished
    desk.write("maker/Model/Model-Q4_0.gguf", "other");
    desk.write("maker/Model/Model-Q4_1.gguf.part", "other");
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    downloads.wait_until_loading(id, 50_000);
    downloads.pause(id);
    downloads.wait_for_end(id);
    assert_eq!(desk.files().len(), 3);
    gone(id);
    let others = [
        "maker/Model/Model-Q4_0.gguf",
        "maker/Model/Model-Q4_1.gguf.part",
    ];
    assert_eq!(desk.files(), others);

    // While another one runs, and it has not begun. Numbers do not come back.
    let first = downloads.add(hub.order_of("First", Format::Gguf)).unwrap();
    assert!(first > id);
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    gone(id);
    assert_eq!(desk.files()[1..], others);
    gone(first);
    assert_eq!(desk.files(), others);

    // Somebody has replaced the unfinished file.
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    downloads.wait_until_loading(id, 50_000);
    downloads.pause(id);
    downloads.wait_for_end(id);
    let part = format!("{}.part", full_name());
    fs::rename(desk.path(&part), desk.path("moved")).unwrap();
    desk.write(&part, "of somebody else");
    downloads.resume(id).unwrap();
    let foreign = Phase::Failed(Problem::ForeignPart(real(&desk, &part)));
    assert_eq!(downloads.wait_for_end(id), foreign);
    gone(id);
    assert_eq!(fs::read(desk.path(&part)).unwrap(), b"of somebody else");
}

/// Temporary folders of macOS are behind a link.
fn real(desk: &Desk, path: &str) -> PathBuf {
    desk.paths
        .lmstudio_models
        .canonicalize()
        .unwrap()
        .join(path)
}

#[test]
fn files_that_are_there_already() {
    let hub = Hub::new(&[(PARTS[0], 25_000), (PARTS[1], 35_000)]);
    let names = PARTS.map(|path| path.replace("Q8_0/", "maker/Model/"));
    let refused = |name: &str, content: &[u8]| {
        let desk = Desk::new();
        desk.write(name, content);
        let downloads = desk.open(&hub).unwrap();
        let result = downloads.add(hub.order(Format::Gguf));
        let result = result.map(|id| (downloads.wait_for_end(id), hub.sent_bytes()));
        assert_eq!(fs::read(desk.path(name)).unwrap(), content);
        assert_eq!(desk.files(), [name]);
        let without_root = |path: PathBuf| {
            let root = desk.paths.lmstudio_models.canonicalize().unwrap();
            path.strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        };
        match result {
            Err(Problem::OtherContent(path)) => ("before", without_root(path)),
            Err(Problem::ForeignPart(path)) => ("part", without_root(path)),
            Ok((Phase::Failed(Problem::OtherContent(path)), 0)) => ("check", without_root(path)),
            other => panic!("{other:?}"),
        }
    };
    // Another state of the same version: other size, or only other content
    let expected = |why, name: &str| (why, name.to_owned());
    assert_eq!(refused(&names[1], b"old"), expected("before", &names[1]));
    assert_eq!(
        refused(&names[1], &[0; 35_000]),
        expected("check", &names[1])
    );
    let upper = names[1].replace("Model-Q8_0", "MODEL-q8_0");
    assert_eq!(refused(&upper, b"old"), expected("before", &names[1]));
    let part = format!("{}.part", names[0]);
    assert_eq!(refused(&part, b"half"), expected("part", &part));
    assert_eq!(refused(&part, b""), expected("part", &part));

    // The same content counts as loaded, also with another case in the name.
    for name in [&names[1], &upper] {
        let desk = Desk::new();
        desk.write(name, hub.content(PARTS[1]));
        hub.world().sent.clear();
        assert_eq!(desk.load(&hub, Format::Gguf), Phase::Done);
        assert_eq!(hub.sent_bytes(), 25_000);
        assert_eq!(desk.files().len(), 2);
        assert!(desk.files().contains(name));
        // Everything is there now, so nothing is loaded.
        let requests = hub.server.requests().len();
        assert_eq!(desk.load(&hub, Format::Gguf), Phase::Done);
        assert_eq!(hub.server.requests().len(), requests);
    }
}

/// Somebody puts a file there while the download runs.
#[test]
fn a_name_that_is_taken_in_the_meantime() {
    let (desk, hub) = (Desk::new(), slow_hub(95_000));
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    downloads.wait_until_loading(id, 20_000);
    desk.write(&full_name(), "of somebody else");
    let taken = Phase::Failed(Problem::OtherContent(real(&desk, &full_name())));
    assert_eq!(downloads.wait_for_end(id), taken);
    assert_eq!(
        fs::read(desk.path(&full_name())).unwrap(),
        b"of somebody else"
    );

    // Nothing is loaded again after the file is gone.
    fs::remove_file(desk.path(&full_name())).unwrap();
    let requests = hub.server.requests().len();
    downloads.resume(id).unwrap();
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    assert_eq!(hub.server.requests().len(), requests);
    assert_eq!(fs::read(desk.path(&full_name())).unwrap(), hub.content(ONE));
}

/// The app has ended after the first of two final names.
#[test]
fn the_next_start_finishes_the_names() {
    let names = PARTS.map(|path| path.replace("Q8_0/", "maker/Model/"));
    for renamed in [None, Some(1), Some(0)] {
        let hub = Hub::new(&[(PARTS[0], 25_000), (PARTS[1], 35_000)]);
        let desk = Desk::new();
        assert_eq!(desk.load(&hub, Format::Gguf), Phase::Done);
        // Back to the moment in between
        let journal = desk.journal().replace("\"done\"", "\"placing\"");
        fs::write(desk.paths.downloads_file(), journal).unwrap();
        for (index, name) in names.iter().enumerate() {
            if renamed != Some(index) {
                let part = desk.path(&format!("{name}.part"));
                fs::rename(desk.path(name), part).unwrap();
            }
        }
        let requests = hub.server.requests().len();
        let downloads = desk.open(&hub).unwrap();
        let id = downloads.state.borrow().downloads[0].id;
        assert_eq!(downloads.wait_for_end(id), Phase::Done, "{renamed:?}");
        assert_eq!(desk.files(), names);
        assert_eq!(hub.server.requests().len(), requests);
        drop(downloads);

        // If something is missing, it is not loaded unasked.
        let journal = desk.journal().replace("\"done\"", "\"placing\"");
        fs::write(desk.paths.downloads_file(), journal).unwrap();
        fs::remove_file(desk.path(&names[0])).unwrap();
        let downloads = desk.open(&hub).unwrap();
        assert_eq!(downloads.wait_for_end(id), Phase::Paused(None));
        assert_eq!(hub.server.requests().len(), requests);
        downloads.resume(id).unwrap();
        assert_eq!(downloads.wait_for_end(id), Phase::Done);
        assert_eq!(desk.files(), names);
    }
}

/// The list says more than there is on the disk.
#[test]
fn files_that_were_cut_off_or_deleted_are_loaded_again() {
    let (desk, hub) = (Desk::new(), slow_hub(195_000));
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    let pause = |bytes| {
        downloads.wait_until_loading(id, bytes);
        downloads.pause(id);
        downloads.wait_for_end(id);
    };
    pause(90_000);
    let part = desk.path(&format!("{}.part", full_name()));
    File::options()
        .write(true)
        .open(&part)
        .unwrap()
        .set_len(35_000)
        .unwrap();
    hub.world().sent.clear();
    downloads.resume(id).unwrap();
    // Until then, the old number is shown.
    while hub.world().sent.is_empty() {
        thread::sleep(Duration::from_millis(2));
    }
    pause(100_000);
    let first = hub.world().sent.iter().map(|(_, range)| range.start).min();
    assert_eq!(first, Some(30_000));

    // With all its folders
    fs::remove_dir_all(desk.path("maker")).unwrap();
    hub.world().sent.clear();
    downloads.resume(id).unwrap();
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
    assert_eq!(hub.sent_bytes(), 195_000);
    assert_eq!(fs::read(desk.path(&full_name())).unwrap(), hub.content(ONE));
}

#[test]
fn a_disk_that_is_not_connected() {
    let (desk, hub) = (Desk::new(), slow_hub(195_000));
    let models = &desk.paths.lmstudio_models;
    let disk = desk.paths.home.join("disk");
    fs::rename(models, &disk).unwrap();
    symlink(&disk, models).unwrap();
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    downloads.wait_until_loading(id, 90_000);
    downloads.pause(id);
    downloads.wait_for_end(id);
    let loaded = downloads.get(id).unwrap().loaded_bytes;

    let away = desk.paths.home.join("away");
    fs::rename(&disk, &away).unwrap();
    let missing = Problem::NoFolder(models.clone());
    assert_eq!(downloads.resume(id), Err(missing.clone()));
    assert_eq!(
        downloads.add(hub.order_of("Other", Format::Gguf)),
        Err(missing)
    );
    assert!(!disk.exists());
    // Nothing is forgotten.
    fs::rename(&away, &disk).unwrap();
    assert_eq!(downloads.get(id).unwrap().loaded_bytes, loaded);
    downloads.resume(id).unwrap();
    assert_eq!(downloads.wait_for_end(id), Phase::Done);

    // Without any folder, it is created.
    fs::remove_file(models).unwrap();
    fs::remove_dir_all(&disk).unwrap();
    let other = downloads.add(hub.order_of("Other", Format::Gguf)).unwrap();
    assert_eq!(downloads.wait_for_end(other), Phase::Done);
}

#[test]
fn links_in_the_model_folder_are_not_followed() {
    let (desk, hub) = (Desk::new(), Hub::new(&[(ONE, 5000)]));
    let outside = desk.paths.home.join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, desk.path("maker")).unwrap();
    let downloads = desk.open(&hub).unwrap();
    let refused = Err(Problem::SymbolicLink(real(&desk, "maker/Model")));
    assert_eq!(downloads.add(hub.order(Format::Gguf)), refused);
    // And a link with the name of the file
    fs::remove_file(desk.path("maker")).unwrap();
    fs::create_dir_all(desk.path("maker/Model")).unwrap();
    symlink(outside.join("x"), desk.path(&full_name())).unwrap();
    let taken = Err(Problem::OtherContent(real(&desk, &full_name())));
    assert_eq!(downloads.add(hub.order(Format::Gguf)), taken);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(hub.server.requests().len(), 0);
}

#[test]
fn a_full_disk() {
    let (desk, hub) = (Desk::new(), slow_hub(195_000));
    let reserve = desk.options.reserve_bytes;
    let set_free = |bytes| desk.free.store(bytes, Ordering::Relaxed);
    let full = |needed, free| Problem::DiskFull { needed, free };
    let downloads = desk.open(&hub).unwrap();
    set_free(reserve + 194_999);
    let order = hub.order(Format::Gguf);
    let refused = Err(full(reserve + 195_000, reserve + 194_999));
    assert_eq!(downloads.add(order.clone()), refused);
    assert!(downloads.watch().borrow().downloads.is_empty());

    // The ones that wait count too.
    set_free(reserve + 2 * 195_000);
    let first = downloads.add(order).unwrap();
    let second = downloads.add(hub.order_of("Second", Format::Gguf)).unwrap();
    let refused = downloads.add(hub.order_of("Third", Format::Gguf));
    assert!(
        matches!(refused, Err(Problem::DiskFull { .. })),
        "{refused:?}"
    );

    // In the middle: another program needs the space, then not even one byte can be written.
    downloads.pause(second);
    downloads.wait_until_loading(first, 50_000);
    set_free(5000);
    let is_full = |download: &Download| {
        matches!(
            download.phase,
            Phase::Paused(Some(Problem::DiskFull { .. }))
        )
    };
    let paused = downloads.wait_until(first, is_full);
    assert!(paused.loaded_bytes > 0);
    let needed = reserve + 195_000 - paused.loaded_bytes;
    assert_eq!(paused.phase, Phase::Paused(Some(full(needed, 5000))));
    assert_eq!(downloads.resume(first), Err(full(needed, 5000)));
    set_free(FREE);
    desk.is_full.store(true, Ordering::Relaxed);
    downloads.resume(first).unwrap();
    let paused = downloads.wait_until(first, is_full).loaded_bytes;
    desk.is_full.store(false, Ordering::Relaxed);

    hub.world().sent.clear();
    downloads.resume(first).unwrap();
    assert_eq!(downloads.wait_for_end(first), Phase::Done);
    assert_eq!(hub.sent_bytes(), 195_000 - paused);
    assert_eq!(fs::read(desk.path(&full_name())).unwrap(), hub.content(ONE));
}

#[test]
fn a_second_copy_of_the_app() {
    let (desk, hub) = (Desk::new(), Hub::new(&[(ONE, 5000)]));
    let first = desk.open(&hub).unwrap();
    assert_eq!(desk.open(&hub).err(), Some(OpenError::Busy));
    let id = first.add(hub.order(Format::Gguf)).unwrap();
    assert_eq!(first.wait_for_end(id), Phase::Done);
    drop(first);
    let second = desk.open(&hub).unwrap();
    assert_eq!(second.phase(id), Phase::Done);
}

#[test]
fn the_same_files_are_only_in_the_list_once() {
    let (desk, hub) = (Desk::new(), slow_hub(95_000));
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    let mut other_state = hub.order(Format::Gguf);
    other_state.sha = SHA.replace('a', "b");
    other_state.version.files[0].path = ONE.to_uppercase();
    for order in [hub.order(Format::Gguf), other_state] {
        assert_eq!(downloads.add(order), Err(Problem::AlreadyListed(id)));
    }
    // Something that nobody could check afterwards
    let mut order = hub.order_of("Other", Format::Gguf);
    order.version.files[0].checksum = None;
    assert!(matches!(downloads.add(order), Err(Problem::NotPossible(_))));
}

/// Neither the scanner nor LM Studio may take an unfinished model for a broken one.
#[test]
fn what_the_scanner_shows() {
    let hub = Hub::new(&[]);
    let model = GgufBuilder::model("test")
        .tensor("blk.0.x", 300_000)
        .build();
    hub.world().files.insert(ONE.to_owned(), model);
    hub.world().pace = SLOW;
    let desk = Desk::new();
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    for bytes in [30_000, 120_000] {
        downloads.wait_until_loading(id, bytes);
        downloads.pause(id);
        downloads.wait_for_end(id);
        let download = downloads.get(id).unwrap();
        let scan = scan(&desk.paths);
        let [model] = &scan.models[..] else {
            panic!("{scan:?}");
        };
        assert_eq!(
            (&model.status, &model.id),
            (&Status::Downloading, &download.model_id)
        );
        // The file only grows as far as blocks were begun.
        assert!(model.size_bytes >= download.loaded_bytes);
        assert!(model.size_bytes <= download.loaded_bytes + 4 * BLOCK);
        assert!(scan.unassigned.is_empty() && scan.problems.is_empty());
        downloads.resume(id).unwrap();
    }
    let done = downloads.wait_until(id, |download| download.phase == Phase::Done);
    let scan = scan(&desk.paths);
    assert_eq!(
        (&scan.models[0].status, &scan.models[0].id),
        (&Status::Ready, &done.model_id)
    );
}

/// From the first small file on, the folder is one unfinished model.
#[test]
fn an_unfinished_mlx_model() {
    let files = [
        ("README.md", 25_000),
        ("config.json", 25_000),
        ("model.safetensors", 95_000),
        ("tokenizer.json", 25_000),
    ];
    let (desk, hub) = (Desk::new(), Hub::new(&files));
    hub.world().pace = SLOW;
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Mlx)).unwrap();
    for bytes in [1, 30_000, 90_000, 150_000] {
        downloads.wait_until_loading(id, bytes);
        let scan = scan(&desk.paths);
        assert!(scan.unassigned.is_empty(), "{scan:?}");
        assert_eq!(scan.models.len(), 1);
        assert_eq!(scan.models[0].status, Status::Downloading);
        assert_eq!(scan.models[0].id, downloads.get(id).unwrap().model_id);
    }
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
}

/// Nothing is deleted or replaced because of a list that nobody understands.
#[test]
fn a_damaged_list_stops_everything() {
    let (desk, hub) = (Desk::new(), slow_hub(95_000));
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    downloads.wait_until_loading(id, 30_000);
    drop(downloads);
    let good = desk.journal();
    assert!(!good.contains("/cdn/"));
    for (from, to) in [
        ("version = 1", "version = 2"),
        ("version = 1", ""),
        ("path = \"", "path = \"../"),
    ] {
        let text = good.replacen(from, to, 1);
        assert_ne!(text, good);
        fs::write(desk.paths.downloads_file(), &text).unwrap();
        assert!(matches!(desk.open(&hub).err(), Some(OpenError::Journal(_))));
        assert_eq!(desk.journal(), text);
        assert_eq!(desk.files(), [format!("{}.part", full_name())]);
    }
    fs::write(desk.paths.downloads_file(), good).unwrap();
    let downloads = desk.open(&hub).unwrap();
    downloads.resume(id).unwrap();
    assert_eq!(downloads.wait_for_end(id), Phase::Done);
}

/// The window may be asked to draw a few times per second, but not for every piece.
#[test]
fn the_state_changes_calmly_and_the_numbers_grow() {
    let (mut desk, hub) = (Desk::new(), slow_hub(495_000));
    desk.options.tell_every = Duration::from_millis(50);
    let downloads = desk.open(&hub).unwrap();
    let id = downloads.add(hub.order(Format::Gguf)).unwrap();
    let mut state = downloads.watch();
    let (start, mut changes, mut last) = (Instant::now(), 0, 0);
    while downloads.phase(id) != Phase::Done {
        if state.has_changed().unwrap() {
            let download = state.borrow_and_update().downloads[0].clone();
            assert!(download.loaded_bytes >= last);
            assert!(download.loaded_bytes <= download.size_bytes);
            last = download.loaded_bytes;
            changes += 1;
        }
        thread::sleep(Duration::from_millis(1));
    }
    let most = start.elapsed().as_millis() / 50 + 5;
    assert!(changes > 2 && changes <= most, "{changes} of {most}");
}
