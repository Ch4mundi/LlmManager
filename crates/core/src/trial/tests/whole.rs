//! From one click to the stored result, and what is left on the Mac afterwards.

use std::fs;
use std::process::Command;

use super::*;
use crate::control::{Failure, Occupant, Outcome, Phase, Reason, Target};
use crate::fake_launchd::LABEL;
use crate::gguf::testing::GgufBuilder;
use crate::results::Results;
use crate::trial::{Ending, Progress, Tested};

/// The parts between which something can happen. All of them come in every test.
const MOMENTS: [Part; 3] = [
    Part::WarmUp,
    Part::LongText,
    Part::Job {
        job: Job::CloseTickets,
        number: 3,
        of: 3,
        step: 2,
    },
];

/// Everything that a test must leave as it was
pub(super) fn files(desk: &Desk) -> Vec<(String, Option<Vec<u8>>)> {
    let paths = &desk.mac.paths;
    let files = [
        paths.selected_file(),
        paths.models_file(),
        paths.zsh_list(),
        paths.zsh_checksum(),
        paths.home.join(".hermes/config.yaml"),
        paths.home.join(".config/opencode/opencode.json"),
        paths.home.join(".lmstudio/settings.json"),
    ];
    let files = files.into_iter();
    files
        .map(|file| (paths.short(&file), fs::read(&file).ok()))
        .collect()
}

impl Desk {
    /// Nothing runs, and `big` was used last.
    fn idle(dialect: Dialect) -> Self {
        Self::new(dialect).at_rest()
    }

    pub(super) fn at_rest(self) -> Self {
        let desk = self;
        desk.mac.fake.outside(|world| {
            world.llm_stop();
            world.run = Started::Loads(2);
        });
        desk.studio.outside(|world| {
            let models = world.models.iter_mut();
            models.for_each(|model| model.instances.clear());
        });
        for name in [
            ".hermes/config.yaml",
            ".config/opencode/opencode.json",
            ".lmstudio/settings.json",
        ] {
            let file = desk.mac.paths.home.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, name).unwrap();
        }
        fs::create_dir_all(&desk.mac.paths.app_support).unwrap();
        Registry::default().save(&desk.mac.paths).unwrap();
        desk.select("big");
        desk
    }

    pub(super) fn select(&self, key: &str) {
        fs::write(self.mac.paths.selected_file(), format!("{key}\n")).unwrap();
    }

    pub(super) fn selected(&self) -> Option<String> {
        fs::read_to_string(self.mac.paths.selected_file()).ok()
    }

    fn whole(&self) -> Tested {
        self.whole_with(&Cancel::default(), &|_| {})
    }

    fn whole_with(&self, cancel: &Cancel, progress: &dyn Fn(Progress)) -> Tested {
        self.whole_after(&[], cancel, progress)
    }

    fn whole_after(
        &self,
        agreed: &[Occupant],
        cancel: &Cancel,
        progress: &dyn Fn(Progress),
    ) -> Tested {
        let (plan, options) = ((&self.entry).into(), self.options());
        self.control
            .test(plan, &self.model, agreed, &options, cancel, progress)
    }

    /// Does something when the test comes to this part.
    fn whole_and(&self, moment: Part, change: impl Fn(&Self)) -> Tested {
        self.whole_with(&Cancel::default(), &|progress| {
            if progress == Progress::Testing(moment) {
                change(self);
            }
        })
    }

    fn stored(&self) -> usize {
        let results = Results::load(&self.mac.paths).unwrap();
        assert_eq!(results.unreadable, 0);
        results.reports.len()
    }

    /// The models in memory, in both programs
    pub(super) fn loaded(&self) -> Vec<String> {
        let has_server = self.mac.fake.world().pid.is_some();
        // Without a server, it can also be the one that did not start.
        let in_llama = self.mac.running().filter(|_| has_server);
        let world = self.studio.world();
        let loaded = world.loaded().into_iter().map(str::to_owned);
        loaded.chain(in_llama).collect()
    }

    /// Nothing runs or comes back, and nobody can see that there was a test.
    pub(super) fn assert_as_before(&self, before: &[(String, Option<Vec<u8>>)]) {
        assert_eq!(files(self), before);
        assert_eq!(self.loaded(), [""; 0]);
        assert_eq!(self.mac.fake.world().restarts_left(), None);
    }
}

/// The same Mac with a Splash that the app can start, and an entry for it
pub(super) fn with_splash(desk: Desk) -> (Desk, FakeSplash, Entry) {
    let paths = &desk.mac.paths;
    let fake = FakeSplash::install(&paths.home, &paths.splash_runtime(), &paths.splash_log());
    fake.world().set_talk(desk.chat.talk());
    fs::create_dir_all(paths.splash.parent().unwrap()).unwrap();
    fs::write(&paths.splash, "#!/bin/sh\n").unwrap();
    // The folder tells the name that the fake Splash gives to its model.
    let file = "unsloth/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B-UD-IQ3_XXS.gguf";
    let file = paths.lmstudio_models.join(file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, GgufBuilder::model("qwen4exp").build()).unwrap();
    let draft = "models--incoai--Qwen4-35B-A3B-DFlash2";
    let draft = paths.hugging_face_cache().join(draft);
    for (file, content) in [
        ("refs/main", "c57d1b"),
        ("snapshots/c57d1b/config.json", "{}"),
        ("snapshots/c57d1b/model.safetensors", "{}"),
    ] {
        let file = draft.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }
    let timing = splash::Timing {
        poll: Duration::from_millis(5),
        stop_poll: Duration::from_millis(5),
        ..splash::Timing::default()
    };
    let server = Splash::new(paths.clone(), fake.launchctl.clone(), fake.port, timing);
    let control = Control::new(
        paths.clone(),
        desk.mac.server.clone(),
        desk.control.lm_studio().clone(),
        server,
        desk.studio.ollama_port,
        desk.control.memory().clone(),
    );
    let entry = Entry::for_splash(&file, "qwen4", 65_536, &[]);
    (Desk { control, ..desk }, fake, entry)
}

#[test]
fn a_test_in_splash_leaves_nothing_but_its_result() {
    let (desk, fake, entry) = with_splash(Desk::idle(Dialect::LlamaServer));
    let desk = Desk {
        model: model(&entry, entry.runner.file().unwrap()),
        entry,
        ..desk
    };
    let before = files(&desk);
    let seen = RefCell::new(Vec::new());
    let tested = desk.whole_with(&Cancel::default(), &|progress| {
        if let Progress::Starting(phase) = progress {
            seen.borrow_mut().push(phase);
        }
    });
    let Ending::Done { report, not_stored } = tested.ending else {
        panic!("{:?}", tested.ending);
    };
    assert_eq!((not_stored, tested.left), (None, None));
    assert_eq!(report.subject.program, Program::Splash);
    assert_eq!((report.passed(), report.jobs_done()), (10, 3));
    assert!(
        seen.borrow()
            .contains(&Phase::WarmingUp { done: 1, steps: 2 })
    );
    assert_eq!(desk.stored(), 1);
    assert!(!fake.world().is_known && fake.world().running.is_none());
    desk.assert_as_before(&before);

    // The part that computes crashes, or Splash ends with all of it.
    for ends in [false, true] {
        let tested = desk.whole_and(MOMENTS[1], |_| {
            let mut world = fake.world();
            let work = world.running.as_ref().unwrap().work();
            if ends {
                // Killed by macOS
                world.end(9);
            } else {
                work.restarts.fetch_add(1, Ordering::Relaxed);
            }
        });
        assert_eq!(tested, failed(TrialError::Crashed));
        assert!(!fake.world().is_known && fake.world().running.is_none());
        desk.assert_as_before(&before);
    }

    // Somebody stops it with the button, and then another model is started.
    let tested = desk.whole_and(MOMENTS[1], |desk| {
        desk.control.stop(&Target::Splash).unwrap();
    });
    assert_eq!(tested, failed(TrialError::Stopped));
    let tested = desk.whole_and(MOMENTS[1], |desk| {
        desk.control.stop(&Target::Splash).unwrap();
        desk.mac.fake.outside(|world| world.llm_start("small"));
    });
    assert_eq!(tested, failed(TrialError::Replaced));
    assert_eq!(desk.loaded(), ["small"]);
    assert_eq!(desk.stored(), 1);
}

fn failed(error: TrialError) -> Tested {
    Ending::Failed(error).into()
}

#[test]
fn a_test_leaves_nothing_but_its_result() {
    for dialect in BOTH {
        let desk = Desk::idle(dialect);
        let before = files(&desk);
        let seen = RefCell::new(Vec::new());
        let tested = desk.whole_with(&Cancel::default(), &|now| seen.borrow_mut().push(now));
        let Ending::Done { report, not_stored } = tested.ending else {
            panic!("{:?}", tested.ending);
        };
        assert_eq!((not_stored, tested.left), (None, None));
        assert_eq!((report.passed(), report.jobs_done()), (10, 3));
        let results = Results::load(&desk.mac.paths).unwrap();
        assert_eq!(results.reports, [*report]);
        assert!(results.of(&desk.model).next().is_some());
        desk.assert_as_before(&before);

        let seen = seen.into_inner();
        assert_eq!(seen[0], Progress::Starting(Phase::Loading));
        assert_eq!(seen[1], Progress::Testing(Part::WarmUp));
        assert_eq!(seen.last(), Some(&Progress::Stopping));

        // Only this file and some empty ones for the locks
        let folder = fs::read_dir(&desk.mac.paths.app_support).unwrap();
        let names = folder.map(|file| file.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<String> = names.filter(|name| !name.ends_with(".lock")).collect();
        names.sort_unstable();
        assert_eq!(names, ["models.toml", "test-results.jsonl"]);

        // Without a last model, there is none afterwards either.
        fs::remove_file(desk.mac.paths.selected_file()).unwrap();
        assert!(matches!(desk.whole().ending, Ending::Done { .. }));
        assert_eq!((desk.selected(), desk.stored()), (None, 2));
    }
}

#[test]
fn a_model_that_ran_before_goes_on_running() {
    for dialect in BOTH {
        // Its server runs from the beginning.
        let desk = Desk::new(dialect);
        let (before, loaded) = (files(&desk), desk.loaded());
        let pid = desk.mac.fake.world().pid;
        let end = |tested: Tested| {
            assert_eq!(tested.left, None);
            assert_eq!(
                (files(&desk), desk.loaded()),
                (before.clone(), loaded.clone())
            );
            assert_eq!(desk.mac.fake.world().pid, pid);
            tested.ending
        };
        let progress = |now| assert!(matches!(now, Progress::Testing(_)), "{now:?}");
        let ending = end(desk.whole_with(&Cancel::default(), &progress));
        assert!(matches!(ending, Ending::Done { .. }), "{ending:?}");

        let cancel = Cancel::default();
        let ending = end(desk.whole_with(&cancel, &|_| cancel.cancel()));
        assert_eq!((ending, desk.stored()), (Ending::Cancelled, 1));
    }
}

#[test]
fn a_cancelled_test_leaves_nothing_at_all() {
    for dialect in BOTH {
        let starting = |now| matches!(now, Progress::Starting(_));
        let desk = Desk::idle(dialect);
        let before = files(&desk);
        let cancel_at = |is_moment: &dyn Fn(Progress) -> bool| {
            let cancel = Cancel::default();
            let tested = desk.whole_with(&cancel, &|now| {
                if is_moment(now) {
                    cancel.cancel();
                }
            });
            assert_eq!(tested, Ending::Cancelled.into());
            desk.assert_as_before(&before);
            assert_eq!(desk.stored(), 0);
        };
        for moment in MOMENTS {
            cancel_at(&|now| now == Progress::Testing(moment));
        }
        cancel_at(&starting);
    }
}

#[test]
fn a_failed_test_leaves_nothing_at_all() {
    for moment in MOMENTS {
        // launchd starts it again after a crash, but nobody wants it any more.
        let desk = Desk::idle(Dialect::LlamaServer);
        let before = files(&desk);
        let tested = desk.whole_and(moment, |desk| {
            desk.mac.fake.world().run = Started::Crashes(0, "GGML_ASSERT\n");
        });
        assert_eq!(tested, failed(TrialError::Crashed));
        desk.assert_as_before(&before);
        assert_eq!(desk.stored(), 0);
    }

    for dialect in BOTH {
        let desk = Desk::idle(dialect);
        let before = files(&desk);
        let refuse = FakeChat::new(|_| Script::error(500, &json!({ "error": "no" })));
        desk.mac.fake.world().talk = Some(refuse.talk());
        desk.studio.world().talk = Some(refuse.talk());
        let tested = desk.whole();
        let Ending::Failed(TrialError::Refused { code: 500, .. }) = tested.ending else {
            panic!("{tested:?}");
        };
        assert_eq!(tested.left, None);
        desk.assert_as_before(&before);
        assert_eq!(desk.stored(), 0);
    }

    // The model does not even start.
    let desk = Desk::idle(Dialect::LlamaServer);
    let before = files(&desk);
    desk.mac.fake.world().run = Started::Exits(1, "error: unknown argument: --x\n");
    let ending = desk.whole().ending;
    assert!(matches!(ending, Ending::NotStarted(_)), "{ending:?}");
    desk.assert_as_before(&before);
}

#[test]
fn what_somebody_stops_in_the_meantime_stays_stopped() {
    for moment in MOMENTS {
        let desk = Desk::idle(Dialect::LlamaServer);
        let before = files(&desk);
        let tested = desk.whole_and(moment, |desk| {
            desk.mac.fake.outside(|world| world.llm_stop());
        });
        assert_eq!(tested, failed(TrialError::Stopped));
        // `llm-stop` selects nothing, so the test takes its own selection back.
        desk.assert_as_before(&before);

        let desk = Desk::idle(Dialect::LmStudio);
        let before = files(&desk);
        let tested = desk.whole_and(moment, |desk| {
            desk.studio.outside(|world| {
                let models = world.models.iter_mut();
                models.for_each(|model| model.instances.clear());
            });
        });
        assert_eq!(tested, failed(TrialError::Stopped));
        desk.assert_as_before(&before);
    }
}

#[test]
fn what_somebody_starts_in_the_meantime_goes_on_running() {
    for moment in MOMENTS {
        // Another model, or the same one again
        for key in ["twin", "small"] {
            let desk = Desk::idle(Dialect::LlamaServer);
            let tested = desk.whole_and(moment, |desk| {
                desk.mac.fake.outside(|world| world.llm_start(key));
            });
            assert_eq!(tested, failed(TrialError::Replaced));
            assert_eq!(desk.loaded(), [key]);
            assert_eq!(desk.selected(), Some(format!("{key}\n")));
            assert_eq!(desk.stored(), 0);
        }

        // Without `llm-start`: it runs what is selected, so the selection has to stay too.
        let desk = Desk::idle(Dialect::LlamaServer);
        let tested = desk.whole_and(moment, |desk| {
            desk.mac.fake.outside(|world| world.llm_stop());
            let target = format!("gui/501/{LABEL}");
            let launchctl = &desk.mac.fake.launchctl;
            let kickstart = Command::new(launchctl)
                .args(["kickstart", &target])
                .output();
            assert!(kickstart.unwrap().status.success());
        });
        assert_eq!(tested, failed(TrialError::Replaced));
        assert_eq!(desk.loaded(), ["small"]);
        assert_eq!(desk.selected().as_deref(), Some("small\n"));

        let desk = Desk::idle(Dialect::LmStudio);
        let tested = desk.whole_and(moment, |desk| {
            desk.studio.outside(|world| {
                let models = world.models.iter_mut();
                models.for_each(|model| model.instances.clear());
                world.load("maker/gpt", "llm-manager/gpt", Some(65_536));
            });
        });
        assert_eq!(tested, failed(TrialError::Replaced));
        assert_eq!(desk.loaded(), ["llm-manager/gpt"]);
    }
}

#[test]
fn a_selection_of_somebody_else_stays() {
    // Only the file has changed, for the next start of `llama-serve`. The server is still ours.
    let desk = Desk::idle(Dialect::LlamaServer);
    let tested = desk.whole_and(MOMENTS[1], |desk| {
        thread::sleep(Duration::from_millis(5));
        desk.select("twin");
    });
    assert!(matches!(tested.ending, Ending::Done { .. }), "{tested:?}");
    assert_eq!(desk.selected().as_deref(), Some("twin\n"));
}

#[test]
fn a_model_that_makes_room_is_not_started_again() {
    // One that the app or `llm-start` has started: no question, like for every start
    let desk = Desk::idle(Dialect::LlamaServer);
    desk.mac.fake.outside(|world| world.llm_start("big"));
    let before = files(&desk);
    let tested = desk.whole();
    assert!(matches!(tested.ending, Ending::Done { .. }), "{tested:?}");
    // It is still the one that was used last.
    desk.assert_as_before(&before);

    // One of the user: only after a yes
    let desk = Desk::idle(Dialect::LlamaServer);
    desk.studio
        .outside(|world| world.load("maker/gpt", "maker/gpt", Some(8192)));
    let before = files(&desk);
    let Ending::Asks(occupants) = desk.whole().ending else {
        panic!("no question");
    };
    assert!(matches!(&occupants[..], [Occupant::LmStudio(_)]));
    assert_eq!(
        (desk.loaded(), files(&desk)),
        (vec!["maker/gpt".to_owned()], before.clone())
    );
    assert_eq!(desk.mac.fake.world().calls, [""; 0]);
    let tested = desk.whole_after(&occupants, &Cancel::default(), &|_| {});
    assert!(matches!(tested.ending, Ending::Done { .. }), "{tested:?}");
    desk.assert_as_before(&before);
}

#[test]
fn only_one_test_at_a_time() {
    let desk = Desk::idle(Dialect::LlamaServer);
    let lock = control::lock_file(&desk.mac.paths.trial_lock()).unwrap();
    assert_eq!(desk.whole(), failed(TrialError::Busy));
    // Not even the start of the model
    assert_eq!(desk.mac.fake.world().calls, [""; 0]);
    drop(lock);

    // Somebody has just started it, and waits for it.
    desk.mac.fake.outside(|world| {
        world.run = Started::Never;
        world.llm_start("small");
    });
    assert_eq!(desk.whole(), failed(TrialError::NotReady));
    assert_eq!(desk.mac.fake.world().calls, [""; 0]);
}

#[test]
fn problems_after_the_test_do_not_hide_its_result() {
    let desk = Desk::idle(Dialect::LlamaServer);
    let before = files(&desk);
    fs::create_dir_all(desk.mac.paths.test_results()).unwrap();
    let tested = desk.whole();
    let Ending::Done { not_stored, .. } = tested.ending else {
        panic!("{:?}", tested.ending);
    };
    assert!(not_stored.is_some());
    desk.assert_as_before(&before);

    // LM Studio does not unload the model.
    let desk = Desk::idle(Dialect::LmStudio);
    let timing = lm_studio::Timing {
        poll: Duration::from_millis(5),
        unload: Duration::from_millis(50),
        ..lm_studio::Timing::default()
    };
    let studio = LmStudio::new(desk.studio.lms.clone(), desk.studio.port, timing);
    let control = Control::new(
        desk.mac.paths.clone(),
        desk.mac.server.clone(),
        studio,
        desk.control.splash().clone(),
        desk.studio.ollama_port,
        Memory::new(Sample::default),
    );
    let desk = Desk { control, ..desk };
    desk.studio.world().ignores_unload = true;
    let tested = desk.whole();
    assert!(matches!(tested.ending, Ending::Done { .. }), "{tested:?}");
    let reason = tested.left.map(|failure: Failure| failure.reason);
    assert_eq!(reason, Some(Reason::NotUnloaded));
    assert_eq!(desk.stored(), 1);
}

#[test]
fn a_second_copy_that_is_busy_is_waited_for() {
    let desk = Desk::idle(Dialect::LlamaServer);
    let before = files(&desk);
    let paths = desk.mac.paths.clone();
    let other = RefCell::new(None);
    let tested = desk.whole_with(&Cancel::default(), &|now| {
        if now == Progress::Stopping {
            let (sender, is_locked) = channel();
            let paths = paths.clone();
            *other.borrow_mut() = Some(thread::spawn(move || {
                let _lock = control::lock(&paths).unwrap();
                sender.send(()).unwrap();
                thread::sleep(Duration::from_millis(50));
            }));
            is_locked.recv().unwrap();
        }
    });
    assert!(matches!(tested.ending, Ending::Done { .. }), "{tested:?}");
    assert_eq!(tested.left, None);
    desk.assert_as_before(&before);
    other.into_inner().unwrap().join().unwrap();
}

#[test]
fn the_app_can_start_the_model_again_afterwards() {
    for dialect in BOTH {
        let desk = Desk::idle(dialect);
        assert!(matches!(desk.whole().ending, Ending::Done { .. }));
        let start = desk
            .control
            .start(&desk.entry, &[], &Cancel::default(), &|_| {});
        assert_eq!(start, Ok(Outcome::Ready));
    }
}
