use std::cell::RefCell;
use std::os::unix::fs::symlink;
use std::process::Command;

use super::*;
use crate::fake_launchd::{Server, free_port, listen};
use crate::fake_splash::{FakeSplash, MODEL, Process, Step, write_leftovers, write_record};
use crate::gguf::testing::GgufBuilder;

const FAST: Timing = Timing {
    poll: Duration::from_millis(5),
    stop_poll: Duration::from_millis(5),
    appear: Duration::from_millis(300),
    stall: Duration::from_secs(20),
    stop: Duration::from_secs(20),
};
const DRAFT: &str = "models--incoai--Qwen4-35B-A3B-DFlash2";

/// A Mac with Splash, a model in two parts and its draft model
struct Mac {
    _root: tempfile::TempDir,
    paths: Paths,
    fake: FakeSplash,
    splash: Splash,
    entry: Entry,
}

impl Mac {
    fn new() -> Self {
        Self::with_timing(FAST)
    }

    fn with_timing(timing: Timing) -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        let fake = FakeSplash::install(root.path(), &paths.splash_runtime(), &paths.splash_log());
        write(&paths.splash, b"#!/bin/sh\n");
        let folder = paths.lmstudio_models.join("unsloth/Qwen4-35B-A3B-GGUF");
        let part = |part| folder.join(format!("Qwen4-35B-A3B-UD-IQ3_XXS-0000{part}-of-00002.gguf"));
        write(&part(1), &GgufBuilder::model("qwen4exp").build());
        write(&part(2), b"the rest");
        let mac = Self {
            splash: Splash::new(paths.clone(), fake.launchctl.clone(), fake.port, timing),
            entry: Entry {
                key: "qwen4-splash".to_owned(),
                runner: Runner::Splash { file: part(1) },
                alias: "qwen4-splash".to_owned(),
                context: 65_536,
                extra_flags: vec!["--max-memory".to_owned(), "18G".to_owned()],
                description: String::new(),
                notes: String::new(),
            },
            _root: root,
            paths,
            fake,
        };
        mac.cache_draft(DRAFT);
        mac
    }

    /// Like `hf download`: the version has links to the files.
    fn cache_draft(&self, name: &str) {
        let folder = self.paths.hugging_face_cache().join(name);
        write(&folder.join("refs/main"), b"c57d1b");
        for file in ["config.json", "model.safetensors"] {
            let blob = folder.join("blobs").join(file);
            write(&blob, b"{}");
            let link = folder.join("snapshots/c57d1b").join(file);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(blob, link).unwrap();
        }
    }

    fn draft(&self, file: &str) -> PathBuf {
        self.paths.hugging_face_cache().join(DRAFT).join(file)
    }

    fn start(&self) -> Result<Outcome, Failure> {
        self.start_with(&Cancel::default(), &|_| {})
    }

    fn start_with(&self, cancel: &Cancel, progress: &dyn Fn(Phase)) -> Result<Outcome, Failure> {
        self.splash.start(&self.entry, cancel, progress)
    }

    fn refused(&self) -> Reason {
        let reason = self.start().unwrap_err().reason;
        // Nothing was touched.
        assert_eq!(self.fake.world().calls, [""; 0]);
        reason
    }

    fn status(&self) -> Status {
        self.splash.status().unwrap()
    }

    fn steps(&self, steps: Vec<Step>) {
        self.fake.world().steps = steps;
    }

    /// Nothing runs, and launchd knows nothing of it.
    fn assert_clean(&self) {
        let world = self.fake.world();
        assert!(!world.is_known && world.running.is_none());
        drop(world);
        let status = self.status();
        assert_eq!((status.state, status.pid), (State::Stopped, None));
        assert!(!self.paths.launch_agents.exists());
    }

    fn arguments(&self) -> Vec<String> {
        let output = Command::new("/usr/bin/plutil")
            .args(["-extract", "ProgramArguments", "json", "-o", "-", "--"])
            .arg(self.paths.splash_agent())
            .output()
            .unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn ready() -> State {
    State::Ready {
        context: Some(65_536),
    }
}

#[test]
fn a_whole_run() {
    let mac = Mac::new();
    mac.assert_clean();
    let phases = RefCell::new(Vec::new());
    let note = |phase| phases.borrow_mut().push(phase);
    let outcome = mac.start_with(&Cancel::default(), &note).unwrap();
    assert_eq!(outcome, Outcome::Ready);
    let warming = |done| Phase::WarmingUp { done, steps: 2 };
    assert_eq!(phases.take(), [Phase::Loading, warming(0), warming(1)]);

    let status = mac.status();
    assert_eq!(status.state, ready());
    assert_eq!(status.model.as_deref(), Some(MODEL));
    assert!(status.pid.is_some() && status.others.is_empty());
    assert!(runs(&mac.paths, &mac.entry));

    // The same again changes nothing.
    assert_eq!(mac.start().unwrap(), Outcome::Ready);
    assert_eq!(mac.fake.world().calls, ["bootstrap"]);

    // Another context needs a new start.
    let mut entry = mac.entry.clone();
    entry.context = 32_768;
    let outcome = mac.splash.start(&entry, &Cancel::default(), &note).unwrap();
    assert_eq!(outcome, Outcome::Ready);
    assert_eq!(phases.take()[..2], [Phase::StoppingOther, Phase::Loading]);
    assert_eq!(
        mac.fake.world().calls,
        ["bootstrap", "bootout", "bootstrap"]
    );
    assert_ne!(mac.status().pid, status.pid);

    mac.splash.stop().unwrap();
    mac.assert_clean();
    assert!(!runs(&mac.paths, &mac.entry));
    // Stopping twice is no error.
    mac.splash.stop().unwrap();
    assert_eq!(mac.fake.world().calls.len(), 4);
}

#[test]
fn what_launchd_gets() {
    let mut mac = Mac::new();
    mac.entry.alias = "a&b<c>".to_owned();
    mac.start().unwrap();
    let file = mac.entry.runner.file().unwrap().to_str().unwrap();
    let expected = [
        mac.paths.splash.to_str().unwrap(),
        "serve",
        "--max-memory",
        "18G",
        "--model",
        MODEL,
        "--model-dir",
        file,
        "--served-model-name",
        "a&b<c>",
        "--max-context",
        "65536",
        "--host",
        "127.0.0.1",
        "--port",
        &mac.fake.port.to_string(),
    ];
    assert_eq!(mac.arguments(), expected);

    let text = fs::read_to_string(mac.paths.splash_agent()).unwrap();
    assert!(text.contains(LABEL) && !text.contains("KeepAlive"));
    let mode = fs::metadata(mac.paths.splash_agent())
        .unwrap()
        .permissions();
    assert_eq!(mode.mode() & 0o777, 0o644);
    let lint = Command::new("/usr/bin/plutil")
        .arg("-lint")
        .arg(mac.paths.splash_agent())
        .output()
        .unwrap();
    assert!(lint.status.success());
}

#[test]
fn every_state() {
    let mac = Mac::new();
    // Nothing more happens by itself.
    mac.steps(vec![Step::Nothing]);
    mac.splash.write_agent(&mac.entry).unwrap();
    mac.splash.launchctl.bootstrap(&mac.splash.agent()).unwrap();
    let loading = |state: State, expected: Option<(u64, u64)>| match state {
        State::Loading { steps, running_for } => {
            assert_eq!(steps, expected);
            assert!(running_for.is_some());
        }
        state => panic!("{state:?}"),
    };
    loading(mac.status().state, None);

    mac.fake.world().steps = Vec::new();
    mac.splash.stop().unwrap();
    mac.steps(vec![Step::phase("starting")]);
    mac.splash.launchctl.bootstrap(&mac.splash.agent()).unwrap();
    loading(mac.status().state, None);
    let write = |phase: &str| mac.fake.world().running.as_ref().unwrap().write(phase);
    write(r#""loading""#);
    loading(mac.status().state, None);
    write(r#""warming","warmup":{"steps_done":3,"steps":9}"#);
    loading(mac.status().state, Some((3, 9)));
    write(r#""something new""#);
    loading(mac.status().state, None);

    mac.fake.world().running.as_ref().unwrap().set_ready(true);
    assert_eq!(mac.status().state, ready());
    write(r#""ready""#);
    assert_eq!(mac.status().state, ready());
    write(r#""recovering""#);
    assert_eq!(mac.status().state, State::Recovering);
    // The files can be a little behind.
    write(r#""ready""#);
    mac.fake.world().running.as_ref().unwrap().set_ready(false);
    assert_eq!(mac.status().state, State::Recovering);
    mac.fake.world().running.as_mut().unwrap().close_port();
    assert_eq!(mac.status().state, State::Silent);

    write(r#""failed","failure":{"kind":"stopped","message":"three times"}"#);
    let State::Failed(failure) = mac.status().state else {
        panic!("not failed");
    };
    assert_eq!(failure.reason, Problem::GaveUp.into());
    // Also after the process has ended
    mac.fake.world().end(1 << 8);
    assert_eq!(mac.status().state, State::Failed(failure));
    // A process that this app has never seen could have written the reason, or another one.
    let other = Splash::new(
        mac.paths.clone(),
        mac.fake.launchctl.clone(),
        mac.fake.port,
        FAST,
    );
    let State::Failed(failure) = other.status().unwrap().state else {
        panic!("not failed");
    };
    assert_eq!(failure.reason, Problem::Ended.into());
    // Somebody has stopped it.
    for calm in [0, 15, 2, 143 << 8, 130 << 8] {
        mac.fake.world().wait_status = calm;
        assert_eq!(mac.status().state, State::Stopped, "{calm}");
    }
    mac.fake.world().wait_status = 9;
    assert!(matches!(mac.status().state, State::Failed(_)));
}

#[test]
fn files_of_an_earlier_run_say_nothing() {
    let mac = Mac::new();
    let runtime = mac.paths.splash_runtime();
    let gone = {
        let process = Process::start();
        process.id()
    };
    write_leftovers(&runtime, mac.fake.port, gone);
    mac.assert_clean();
    assert_eq!(mac.status().others, []);

    // The id belongs to another program by now.
    let other = Process::start();
    write_leftovers(&runtime, mac.fake.port, other.id());
    write_leftovers(&runtime, free_port(), other.id());
    // Not written to the end, damaged, and something else
    for (name, text) in [
        ("serve-7001.lock", ""),
        ("serve-7002.lock", "{\"pid\":"),
        ("serve-7003.json", "{}"),
        ("serve.lock", ""),
        ("serve-x.lock", ""),
    ] {
        fs::write(runtime.join(name), text).unwrap();
    }
    mac.assert_clean();
    assert_eq!(mac.status().others, []);
    assert_eq!(mac.status().others, []);

    // They do not disturb a start, and a failure in them is not the one of this start.
    write_record(
        &runtime,
        mac.fake.port,
        other.id(),
        r#""failed","failure":{"kind":"model"}"#,
    );
    mac.steps(vec![Step::Ends(1 << 8)]);
    assert_eq!(mac.start().unwrap_err().reason, Problem::Ended.into());
    mac.steps(vec![Step::Nothing, Step::Ready]);
    assert_eq!(mac.start().unwrap(), Outcome::Ready);
}

#[test]
fn a_splash_of_somebody_else_is_never_touched() {
    let mac = Mac::new();
    for port in [mac.fake.port, free_port()] {
        let mut foreign = mac.fake.foreign(port);
        let holder = Holder {
            port,
            pid: Some(foreign.process.id()),
            model: Some(MODEL.to_owned()),
        };
        let status = mac.status();
        assert_eq!((status.state, status.pid), (State::Stopped, None));
        assert_eq!(status.others.first(), Some(&holder));
        assert!(runs(&mac.paths, &mac.entry));

        let reason = mac.refused();
        assert!(reason.to_string().contains(&port.to_string()), "{reason}");
        assert_eq!(reason, Problem::StartedElsewhere(holder).into());
        mac.splash.stop().unwrap();
        assert!(foreign.process.is_running());
    }
    mac.assert_clean();

    // Next to the own one
    mac.start().unwrap();
    let foreign = mac.fake.foreign(free_port());
    let status = mac.status();
    assert_eq!(status.state, ready());
    assert_eq!(status.others[0].pid, Some(foreign.process.id()));
}

#[test]
fn what_is_missing_is_found_before_anything_is_stopped() {
    let mut mac = Mac::new();
    let file = mac.entry.runner.file().unwrap().to_owned();
    let entry = mac.entry.clone();

    mac.entry.runner = Runner::LlamaCpp { file: file.clone() };
    assert_eq!(mac.refused(), Problem::OtherRunner.into());
    mac.entry = entry.clone();

    for flag in ["--host=0.0.0.0", "--allowed-origin", "--api-key", "--por"] {
        mac.entry.extra_flags = vec![flag.to_owned()];
        let name = flag.split('=').next().unwrap().to_owned();
        assert_eq!(mac.refused(), Problem::FlagNotAllowed(name).into());
    }
    mac.entry = entry;

    let other = Server::start(listen(mac.fake.port), |_, _| (404, String::new()));
    assert_eq!(mac.refused(), Problem::PortInUse(mac.fake.port).into());
    drop(other);

    let weights = mac.draft("blobs/model.safetensors");
    let missing = Reason::from(Problem::DraftMissing(
        "incoai/Qwen4-35B-A3B-DFlash2".to_owned(),
    ));
    fs::remove_file(&weights).unwrap();
    assert_eq!(mac.refused(), missing);
    fs::remove_dir_all(mac.draft("")).unwrap();
    assert_eq!(mac.refused(), missing);
    // One in a folder that the entry names
    let folder = mac.paths.home.join("draft");
    mac.entry.extra_flags = vec!["--draft-model".to_owned(), folder.display().to_string()];
    assert!(matches!(
        mac.refused(),
        Reason::Splash(Problem::DraftMissing(_))
    ));
    for name in ["config.json", "model-00001-of-00002.safetensors"] {
        write(&folder.join(name), b"{}");
    }
    assert!(mac.splash.check(&mac.entry, false).unwrap().is_some());
    mac.entry.extra_flags = vec![format!("--draft-model={}", folder.display())];
    assert!(mac.splash.check(&mac.entry, false).unwrap().is_some());
    mac.entry.extra_flags.clear();
    // The name that the same model had before
    mac.cache_draft("models--RadixArk--Qwen4-35B-A3B-Dflash2");
    assert!(mac.splash.check(&mac.entry, false).unwrap().is_some());

    let second = file.with_file_name("Qwen4-35B-A3B-UD-IQ3_XXS-00002-of-00002.gguf");
    fs::remove_file(&second).unwrap();
    assert_eq!(mac.refused(), Reason::FileMissing(second));
    fs::write(&file, "no model").unwrap();
    assert_eq!(mac.refused(), Reason::FileDamaged);
    fs::remove_file(&file).unwrap();
    assert_eq!(mac.refused(), Reason::FileMissing(file));
    fs::remove_file(&mac.paths.splash).unwrap();
    let program = mac.paths.splash.clone();
    assert_eq!(mac.refused(), Problem::ProgramMissing(program).into());
}

#[test]
fn too_little_memory_has_numbers() {
    let mac = Mac::new();
    let failure = r#"{"kind":"device","bound":"working_set","required_bytes":21500000000,
        "budget_bytes":18200000000,"plan_context_tokens":65536,"message":"the model needs more"}"#;
    mac.steps(vec![
        Step::phase("loading"),
        Step::Says("Error · the model needs more\n"),
        Step::failed(failure),
        Step::Ends(1 << 8),
    ]);
    let failure = mac.start().unwrap_err();
    let expected = Problem::TooLittleMemory {
        required: 21_500_000_000,
        budget: 18_200_000_000,
        context: Some(65_536),
    };
    assert_eq!(failure.reason, expected.into());
    let text = failure.reason.to_string();
    assert!(
        text.contains("21.5 GB") && text.contains("18.2 GB"),
        "{text}"
    );
    assert_eq!(
        failure.log,
        ["the model needs more", "Error · the model needs more"]
    );
    mac.assert_clean();
}

#[test]
fn every_kind_of_failure() {
    let reason = |kind: &str| {
        let refusal: Refusal =
            serde_json::from_str(&format!(r#"{{"kind":"{kind}","message":"m"}}"#)).unwrap();
        let failure = Failure::from(refusal);
        assert_eq!(failure.log, ["m"]);
        failure.reason
    };
    for (kind, problem) in [
        ("configuration", Problem::BadSetting),
        ("model", Problem::BadModel),
        ("device", Problem::BadDevice),
        ("upgrade", Problem::Updating),
        ("install", Problem::BadInstallation),
        ("stopped", Problem::GaveUp),
        ("internal", Problem::NotLoaded),
        ("something new", Problem::NotLoaded),
    ] {
        assert_eq!(reason(kind), problem.into(), "{kind}");
    }
}

#[test]
fn a_port_that_is_taken_during_the_start() {
    let mac = Mac::new();
    mac.steps(vec![
        Step::phase("starting"),
        Step::failed(r#"{"kind":"port","message":"port 8000 is in use"}"#),
        Step::Ends(1 << 8),
    ]);
    let failure = mac.start().unwrap_err();
    assert_eq!(failure.reason, Problem::PortInUse(mac.fake.port).into());
    assert_eq!(failure.log, ["port 8000 is in use"]);
    mac.assert_clean();
}

#[test]
fn what_is_missing_on_this_mac() {
    let mac = Mac::new();
    assert_eq!(mac.splash.lacks(), None);
    fs::remove_file(mac.draft("blobs/model.safetensors")).unwrap();
    let name = "incoai/Qwen4-35B-A3B-DFlash2".to_owned();
    assert_eq!(mac.splash.lacks(), Some(Problem::DraftMissing(name)));
    // One of the two is enough.
    mac.cache_draft("models--RadixArk--Qwen4-35B-A3B-Dflash2");
    assert_eq!(mac.splash.lacks(), None);
    fs::remove_file(&mac.paths.splash).unwrap();
    let missing = Problem::ProgramMissing(mac.paths.splash.clone());
    assert_eq!(mac.splash.lacks(), Some(missing));
}

#[test]
fn the_entry_that_was_started() {
    let mac = Mac::new();
    let entry = |key: &str, context| Entry {
        key: key.to_owned(),
        context,
        ..mac.entry.clone()
    };
    let in_llama_cpp = Entry {
        runner: Runner::LlamaCpp {
            file: mac.entry.runner.file().unwrap().to_owned(),
        },
        ..entry("qwen4", 65_536)
    };
    let others = [in_llama_cpp.clone(), entry("other", 32_768)];
    assert_eq!(mac.splash.started(&others), None);
    mac.start().unwrap();
    let list = [&others[0], &others[1], &mac.entry];
    assert_eq!(mac.splash.started(list), Some((&mac.entry, true)));
    // It was changed in the list since, so it is no longer the same as the one that runs.
    assert_eq!(mac.splash.started(&others), Some((&others[1], false)));
    assert_eq!(mac.splash.started([&in_llama_cpp]), None);
}

#[test]
fn released_memory() {
    let mac = Mac::new();
    assert!(!mac.splash.has_released());
    mac.start().unwrap();
    assert!(!mac.splash.has_released());
    mac.fake
        .world()
        .running
        .as_ref()
        .unwrap()
        .set_released(true);
    assert!(mac.splash.has_released());
    // It can answer all the same.
    assert_eq!(mac.status().state, ready());
}

#[test]
fn the_version_is_in_a_file_above_the_program() {
    let root = tempfile::tempdir().unwrap();
    let python = root.path().join("1.9.3/libexec/python/bin/python3.13");
    write(&python, b"");
    assert_eq!(version_of(&python), None);
    let release = root.path().join("1.9.3/libexec/release.json");
    write(&release, br#"{"version": "1.9.3", "clean": true}"#);
    assert_eq!(version_of(&python).as_deref(), Some("Splash 1.9.3"));
    write(&release, b"{}");
    assert_eq!(version_of(&python), None);
    assert_eq!(version(std::process::id()), None);
}

#[test]
fn a_splash_of_somebody_else_that_loads() {
    let mac = Mac::new();
    let other = mac.fake.foreign(free_port());
    assert_eq!(mac.status().others_loading, [0_u16; 0]);
    other.write(r#""loading""#);
    let status = mac.status();
    assert_eq!(status.others_loading, [status.others[0].port]);
}

#[test]
fn an_end_while_loading() {
    for (status, text, expected) in [
        (11, "", Problem::Crashed),
        (9, "", Problem::Crashed),
        (1 << 8, "something new\n", Problem::Ended),
    ] {
        let mac = Mac::new();
        // From an earlier run
        write(&mac.paths.splash_log(), b"old line\n");
        mac.steps(vec![
            Step::phase("loading"),
            Step::Says(text),
            Step::Nothing,
            Step::Ends(status),
        ]);
        let failure = mac.start().unwrap_err();
        assert_eq!(failure.reason, expected.into());
        assert_eq!(failure.log, text.lines().collect::<Vec<_>>());
        mac.assert_clean();
    }
}

#[test]
fn a_cancel_in_every_phase() {
    let steps = || {
        vec![
            Step::Nothing,
            Step::phase("starting"),
            Step::phase("loading"),
            Step::warming(1, 5),
        ]
    };
    for count in 1..=steps().len() {
        let mac = Mac::new();
        mac.steps(steps()[..count].to_vec());
        let cancel = Cancel::default();
        let for_event = cancel.clone();
        mac.fake.world().event = Some((count + 2, Box::new(move |_| for_event.cancel())));
        let phases = RefCell::new(Vec::new());
        let outcome = mac.start_with(&cancel, &|phase| phases.borrow_mut().push(phase));
        assert_eq!(outcome.unwrap(), Outcome::Cancelled, "{count}");
        assert_eq!(phases.take().last(), Some(&Phase::CleaningUp));
        mac.assert_clean();
    }
    // Before anything has started
    let mac = Mac::new();
    let cancel = Cancel::default();
    cancel.cancel();
    let outcome = mac.start_with(&cancel, &|_| {}).unwrap();
    assert_eq!(outcome, Outcome::Cancelled);
    assert_eq!(mac.fake.world().calls, [""; 0]);
}

#[test]
fn somebody_stops_it_while_it_loads() {
    let mac = Mac::new();
    mac.steps(vec![Step::phase("loading"), Step::Nothing, Step::Ends(15)]);
    assert_eq!(mac.start().unwrap(), Outcome::TakenOver);
    mac.assert_clean();

    // `launchctl bootout`
    mac.steps(vec![Step::phase("loading")]);
    mac.fake.world().event = Some((
        4,
        Box::new(|world| {
            world.end(15);
            world.is_known = false;
        }),
    ));
    assert_eq!(mac.start().unwrap(), Outcome::TakenOver);
    mac.assert_clean();
}

#[test]
fn a_slow_end() {
    let mac = Mac::new();
    mac.start().unwrap();
    mac.fake.world().ends_after = 20;
    mac.splash.stop().unwrap();
    mac.assert_clean();

    let mac = Mac::with_timing(Timing {
        stop: Duration::from_millis(200),
        ..FAST
    });
    mac.start().unwrap();
    mac.fake.world().ends_after = usize::MAX;
    assert_eq!(mac.splash.stop().unwrap_err().reason, Reason::NotStopped);
    assert_eq!(mac.status().state, ready());
}

#[test]
fn a_smaller_context_than_wanted_is_an_error() {
    let mac = Mac::new();
    mac.fake.world().context = 40_960;
    let expected = Problem::SmallerContext {
        wanted: 65_536,
        found: 40_960,
    };
    assert_eq!(mac.start().unwrap_err().reason, expected.into());
    mac.assert_clean();
}

#[test]
fn only_a_start_without_progress_takes_too_long() {
    let mac = Mac::with_timing(Timing {
        stall: Duration::from_millis(600),
        ..FAST
    });
    mac.steps(vec![Step::phase("loading"), Step::Says("Loading\n")]);
    let begin = Instant::now();
    let failure = mac.start().unwrap_err();
    assert_eq!(failure.reason, Reason::TimedOut);
    assert_eq!(failure.log, ["Loading"]);
    assert!(begin.elapsed() >= Duration::from_millis(600));
    mac.assert_clean();

    // Much longer, but something happens all the time.
    let steps = (0..150).map(|done| Step::warming(done, 150));
    mac.steps(steps.chain([Step::Ready]).collect());
    let begin = Instant::now();
    assert_eq!(mac.start().unwrap(), Outcome::Ready);
    assert!(begin.elapsed() >= Duration::from_millis(600));
}

#[test]
fn the_log_does_not_grow_forever() {
    let mac = Mac::new();
    let log = mac.paths.splash_log();
    let line = "2026-12-30 12:00:00 · Done · request 7 · input 1,234\n";
    write(&log, line.repeat(1_000).as_bytes());
    shorten_log(&log).unwrap();
    assert_eq!(llama_log::end(&log), 1_000 * line.len() as u64);

    write(&log, line.repeat(40_000).as_bytes());
    shorten_log(&log).unwrap();
    let text = fs::read_to_string(&log).unwrap();
    assert!(text.len() as u64 <= MAX_LOG_BYTES / 2 && text.len() > 1_000);
    assert!(text.lines().all(|rest| rest == line.trim_end()));
}

#[test]
fn names_of_models() {
    let paths = Paths::under(Path::new("/home/me"));
    let id = |file: &str| {
        let file = paths.lmstudio_models.join(file);
        let entry = Entry {
            runner: Runner::Splash { file },
            ..Entry::for_llama_cpp(Path::new("/x"), "My Key", 1, &[])
        };
        model_id(&paths, &entry)
    };
    for (file, expected) in [
        (
            "unsloth/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B-UD-IQ3_XXS-00001-of-00002.gguf",
            MODEL,
        ),
        ("a/b/Model-Q4_K_M.gguf", "a/b:Q4_K_M"),
        ("a/b/model.gguf", "a/b"),
        ("a/b c/model.gguf", "local/my-key"),
        ("a/model.gguf", "local/my-key"),
        ("/elsewhere/a/b/model.gguf", "local/my-key"),
    ] {
        assert_eq!(id(file), expected, "{file}");
    }
}

/// Only reads, and only what Splash has written on this Mac: without a Splash that runs, the files of
/// earlier ones must not look like one.
#[test]
#[ignore = "looks at the real Mac"]
fn this_mac() {
    let paths = Paths::real().unwrap();
    for holder in runtime::holders(&paths.splash_runtime()) {
        println!("{holder}");
    }
}
