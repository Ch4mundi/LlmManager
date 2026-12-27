use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Barrier;
use std::sync::atomic::AtomicUsize;

use rustix::process::{Pid, Signal, kill_process};

use super::*;

/// Where [`a_copy_for_the_other_tests`] finds its home folder
const HOME: &str = "LLM_MANAGER_TEST_HOME";

/// Nobody waits that long in a test, unless something is wrong.
const PATIENT: Timing = Timing {
    poll: Duration::from_millis(5),
    limit: Duration::from_secs(60),
    grace: Duration::from_secs(60),
};

/// For copies that do not react
const HASTY: Timing = Timing {
    limit: Duration::from_millis(300),
    ..PATIENT
};

fn home() -> (tempfile::TempDir, Paths) {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::under(root.path());
    (root, paths)
}

fn first(paths: &Paths, timing: Timing) -> First {
    match start(paths, Wish::Window, timing).unwrap() {
        Start::First(first) => first,
        other => panic!("{}", name(&other)),
    }
}

fn name(start: &Start) -> &'static str {
    match start {
        Start::First(_) => "first",
        Start::AlreadyThere => "already there",
        Start::Opened => "opened",
        Start::Silent => "silent",
    }
}

fn second(paths: &Paths, timing: Timing) -> &'static str {
    name(&start(paths, Wish::Window, timing).unwrap())
}

/// Opens its window each time, and counts how often.
fn listen(first: &First) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let opened = Arc::clone(&count);
    let on_request = move |request: Request| {
        if request.accept() {
            opened.fetch_add(1, Ordering::SeqCst);
        }
    };
    first.listen(on_request).unwrap();
    count
}

#[test]
fn a_second_copy_opens_the_window_of_the_first() {
    let (_root, paths) = home();
    let one = first(&paths, PATIENT);
    let opened = listen(&one);
    for count in 1..=3 {
        assert_eq!(second(&paths, PATIENT), "opened");
        assert_eq!(opened.load(Ordering::SeqCst), count);
    }
    // A copy with another home folder is another app.
    let (_root, other) = home();
    first(&other, PATIENT);
}

#[test]
fn a_copy_that_was_opened_at_login_leaves_the_first_one_alone() {
    let (_root, paths) = home();
    let at_login = || start(&paths, Wish::Presence, PATIENT).unwrap();
    let one = match at_login() {
        Start::First(first) => first,
        other => panic!("{}", name(&other)),
    };
    // Also while the first one is still starting, or if it does not react at all.
    assert_eq!(name(&at_login()), "already there");
    let opened = listen(&one);
    assert_eq!(name(&at_login()), "already there");
    assert_eq!(second(&paths, PATIENT), "opened");
    // The question of the last one is the only one that has arrived.
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    drop(one);
    assert_eq!(name(&at_login()), "first");
}

#[test]
fn only_one_of_many_copies_is_the_first() {
    const COPIES: usize = 8;
    let (_root, paths) = home();
    let (at_once, at_end) = (Barrier::new(COPIES), Barrier::new(COPIES));
    let opened = AtomicUsize::new(0);
    let results = thread::scope(|scope| {
        let copy = || {
            at_once.wait();
            let result = start(&paths, Wish::Window, PATIENT).unwrap();
            let count = match &result {
                Start::First(first) => Some(listen(first)),
                _ => None,
            };
            at_end.wait();
            if let Some(count) = count {
                opened.store(count.load(Ordering::SeqCst), Ordering::SeqCst);
            }
            name(&result)
        };
        let copies: Vec<_> = (0..COPIES).map(|_| scope.spawn(copy)).collect();
        let results = copies.into_iter().map(|copy| copy.join().unwrap());
        results.collect::<Vec<_>>()
    });
    let count = |wanted| results.iter().filter(|name| **name == wanted).count();
    assert_eq!((count("first"), count("opened")), (1, COPIES - 1));
    assert_eq!(opened.into_inner(), COPIES - 1);
}

#[test]
fn a_second_copy_waits_for_one_that_is_starting() {
    let (_root, paths) = home();
    let one = first(&paths, PATIENT);
    thread::scope(|scope| {
        let two = scope.spawn(|| second(&paths, PATIENT));
        // Until here, there is a lock, but nobody to ask.
        thread::sleep(Duration::from_millis(20));
        listen(&one);
        assert_eq!(two.join().unwrap(), "opened");
    });
}

#[test]
fn a_second_copy_takes_the_place_of_one_that_is_ending() {
    let (_root, paths) = home();
    let one = first(&paths, PATIENT);
    let (asked, was_asked) = mpsc::channel();
    // Its window is already gone.
    one.listen(move |request| {
        drop(request);
        let _ = asked.send(());
    })
    .unwrap();
    thread::scope(|scope| {
        let two = scope.spawn(|| second(&paths, PATIENT));
        was_asked.recv().unwrap();
        assert!(!two.is_finished());
        drop(one);
        assert_eq!(two.join().unwrap(), "first");
    });
}

#[test]
fn a_question_that_took_too_long_is_not_carried_out() {
    let (_root, paths) = home();
    let one = first(&paths, HASTY);
    let (asked, was_asked) = mpsc::channel();
    one.listen(move |request| asked.send(request).unwrap())
        .unwrap();
    // The first copy gives up before the second one.
    assert_eq!(second(&paths, PATIENT), "silent");
    assert!(!was_asked.recv().unwrap().accept());
}

#[test]
fn nothing_else_can_be_asked_for() {
    let (_root, paths) = home();
    let one = first(&paths, PATIENT);
    let opened = listen(&one);
    let connect = || {
        let socket = paths.instance_socket();
        let mut stream = with_short_path(&socket, |path| UnixStream::connect(path)).unwrap();
        let until = Instant::now() + PATIENT.limit;
        assert_eq!(receive(&mut stream, until).unwrap(), GREETING);
        stream
    };
    let long = vec![b'x'; 1 << 20];
    let questions: [&[u8]; 6] = [b"quit\n", b"OPEN\n", b"\0\0\0\0\0", b"op", b"", &long];
    for question in questions {
        let mut stream = connect();
        // Fails for the long one, because nobody reads all of it.
        let _ = stream.write_all(question);
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        assert_eq!(rest, b"", "{question:?}");
    }
    // Neither one that says nothing nor one that has gone keeps the next one waiting forever.
    let silent = connect();
    drop(connect());
    assert_eq!(second(&paths, PATIENT), "opened");
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    drop(silent);
}

#[test]
fn only_the_same_user_can_ask() {
    let (_root, paths) = home();
    let one = first(&paths, PATIENT);
    listen(&one);
    let socket = paths.instance_socket();
    let mode = fs::metadata(&socket).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // macOS looks at these rights.
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o000)).unwrap();
    let error = with_short_path(&socket, |path| UnixStream::connect(path)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn the_path_of_the_home_folder_can_have_any_length() {
    let short = tempfile::tempdir_in("/tmp").unwrap();
    let long = tempfile::tempdir().unwrap();
    let deep = long.path().join("a long name/".repeat(20));
    for root in [short.path(), &deep] {
        let paths = Paths::under(root);
        let one = first(&paths, PATIENT);
        let opened = listen(&one);
        assert_eq!(second(&paths, PATIENT), "opened");
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        assert!(paths.instance_socket().symlink_metadata().is_ok());
    }

    let socket = Paths::under(&deep).instance_socket();
    let look = |path: &Path| {
        assert!(path.as_os_str().len() <= LONGEST_SOCKET_PATH);
        assert!(path.symlink_metadata().is_ok());
        Ok(path.parent().unwrap().to_owned())
    };
    let link = with_short_path(&socket, look).unwrap();
    assert!(link.symlink_metadata().is_err(), "the link is still there");
}

#[test]
fn an_answer_counts_although_the_other_side_has_already_gone() {
    let (mut ours, mut theirs) = UnixStream::pair().unwrap();
    theirs.write_all(&IS_OPEN).unwrap();
    drop(theirs);
    let until = Instant::now() + PATIENT.limit;
    assert_eq!(receive(&mut ours, until).unwrap(), IS_OPEN);
    let error = receive(&mut ours, until).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
}

/// Another process with the first copy in it. Tells how often its window was opened.
struct Copy {
    process: Child,
    lines: BufReader<ChildStdout>,
}

impl Copy {
    fn start(paths: &Paths) -> Self {
        let mut process = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "instance::tests::a_copy_for_the_other_tests"])
            .args(["--ignored", "--nocapture"])
            .env(HOME, &paths.home)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(process.stdout.take().unwrap());
        let mut copy = Self { process, lines };
        copy.wait_for("ready");
        copy
    }

    fn wait_for(&mut self, wanted: &str) {
        loop {
            let mut line = String::new();
            assert_ne!(self.lines.read_line(&mut line).unwrap(), 0, "it has ended");
            // The first line of the test program itself has no end.
            if line.trim_end().ends_with(wanted) {
                return;
            }
            assert!(!line.contains("opened"), "{line}");
        }
    }

    fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.process), signal).unwrap();
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
#[ignore = "started by other tests as a process of its own"]
fn a_copy_for_the_other_tests() {
    let Some(home) = std::env::var_os(HOME) else {
        return;
    };
    let one = first(&Paths::under(Path::new(&home)), PATIENT);
    let count = AtomicUsize::new(0);
    one.listen(move |request| {
        if request.accept() {
            println!("opened {}", count.fetch_add(1, Ordering::SeqCst) + 1);
        }
    })
    .unwrap();
    println!("ready");
    // Until it is killed. If the other test has crashed, nobody else would do that.
    thread::sleep(Duration::from_secs(300));
}

#[test]
fn a_crash_locks_nobody_out() {
    let (_root, paths) = home();
    let mut copy = Copy::start(&paths);
    assert_eq!(second(&paths, PATIENT), "opened");
    copy.signal(Signal::KILL);
    copy.process.wait().unwrap();
    // Both are still there, but they mean nothing.
    assert!(paths.instance_lock().exists() && paths.instance_socket().exists());
    let one = first(&paths, PATIENT);
    listen(&one);
    assert_eq!(second(&paths, PATIENT), "opened");
}

#[test]
fn a_copy_that_hangs_does_not_open_its_window_later() {
    let (_root, paths) = home();
    let mut copy = Copy::start(&paths);
    copy.signal(Signal::STOP);
    for _ in 0..3 {
        assert_eq!(second(&paths, HASTY), "silent");
    }
    copy.signal(Signal::CONT);
    // Fails if there is a line from one of the old questions before.
    assert_eq!(second(&paths, PATIENT), "opened");
    copy.wait_for("opened 1");
}
