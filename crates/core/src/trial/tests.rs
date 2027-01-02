//! Whole tests of simulated models, through the same code as the app.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;
use crate::fake_chat::{Closed, Dialect, FakeChat, Say, Script, Step, good_answer};
use crate::fake_launchd::{Run as Started, free_port};
use crate::fake_lm_studio::{FakeLmStudio, FakeModel};
use crate::fake_splash::{self, FakeSplash, Running};
use crate::llama_server::tests::Mac;
use crate::lm_studio::{self, LmStudio};
use crate::model::{ModelFile, Source, Status};
use crate::registry::Registry;
use crate::splash::{self, Splash};
use crate::system::{Memory, Sample, Swap};

mod queue;
mod whole;

const SECOND: Duration = Duration::from_secs(1);
const TIMING: Timing = Timing {
    first_token: Duration::from_secs(20),
    next_token: Duration::from_secs(20),
    poll: Duration::from_millis(5),
    sure: Duration::from_millis(30),
    settle: Duration::from_secs(5),
    others: Duration::from_secs(20),
    conditions: Duration::from_millis(5),
    cool: Duration::ZERO,
    cooling: Duration::ZERO,
    between: Duration::ZERO,
};
const BOTH: [Dialect; 2] = [Dialect::LlamaServer, Dialect::LmStudio];
const GB: u64 = 1_000_000_000;

fn quiet() -> Around {
    Around {
        power: Some(Power {
            is_battery: false,
            charge: Some(90),
        }),
        is_low_power_mode: Some(false),
        heat: Some(Heat::Normal),
        is_downloading: Some(false),
    }
}

/// A Mac on which one model is running, and what the test of it needs
struct Desk {
    mac: Mac,
    studio: Arc<FakeLmStudio>,
    control: Control,
    entry: Entry,
    model: Model,
    chat: FakeChat,
    around: Arc<Mutex<Around>>,
    timing: Timing,
}

fn model(entry: &Entry, file: &Path) -> Model {
    let (format, lms_key) = match &entry.runner {
        Runner::LlamaCpp { .. } | Runner::Splash { .. } => (Format::Gguf, None),
        Runner::LmStudio { lms_key } => (Format::Mlx, Some(lms_key.clone())),
    };
    Model {
        id: "lmstudio:maker/model".to_owned(),
        name: "Model".to_owned(),
        source: Source::LmStudio,
        format,
        files: vec![ModelFile {
            path: file.to_owned(),
            size_bytes: 5 * GB,
            also_used_by: Vec::new(),
        }],
        helpers: Vec::new(),
        shared: Vec::new(),
        size_bytes: 5 * GB,
        quantization: Some("Q4_K_M".to_owned()),
        architecture: None,
        max_context: None,
        status: Status::Ready,
        lms_key,
        gguf: None,
        mlx: None,
    }
}

impl Desk {
    /// The model gives the right answer to everything.
    fn new(dialect: Dialect) -> Self {
        Self::with(dialect, move |question| {
            good_answer(question, false).script(dialect, true)
        })
    }

    fn with(dialect: Dialect, respond: impl Fn(&Value) -> Script + Send + Sync + 'static) -> Self {
        Self::on(
            Arc::new(Mutex::new(quiet())),
            Arc::default(),
            dialect,
            respond,
        )
    }

    /// The model can change what the Mac says about itself.
    fn on(
        around: Arc<Mutex<Around>>,
        sample: Arc<Mutex<Sample>>,
        dialect: Dialect,
        respond: impl Fn(&Value) -> Script + Send + Sync + 'static,
    ) -> Self {
        let mac = Mac::new();
        let models = ["maker/gemma", "maker/gpt"].map(|key| FakeModel::new(key, "mlx", ""));
        let studio = FakeLmStudio::install(&mac.paths.home, models.into());
        let timing = lm_studio::Timing {
            poll: Duration::from_millis(5),
            memory: Duration::from_millis(20),
            ..lm_studio::Timing::default()
        };
        let lm_studio = LmStudio::new(studio.lms.clone(), studio.port, timing);
        let source = Memory::new(move || *sample.lock().unwrap());
        let server = mac.server.clone();
        let paths = mac.paths.clone();
        let splash = Splash::new(
            paths.clone(),
            mac.fake.launchctl.clone(),
            free_port(),
            splash::Timing::default(),
        );
        let control = Control::new(paths, server, lm_studio, splash, studio.ollama_port, source);

        let chat = FakeChat::new(respond);
        let entry = match dialect {
            Dialect::LlamaServer => {
                mac.fake.outside(|world| {
                    world.run = Started::Loads(0);
                    world.talk = Some(chat.talk());
                    world.llm_start("small");
                });
                mac.entry("small").clone()
            }
            Dialect::LmStudio => {
                let entry = Entry::for_lm_studio("maker/gemma", 65_536, &[]);
                studio.outside(|world| {
                    world.talk = Some(chat.talk());
                    world.thinking = Some(r#"["off","on"]"#);
                    world.load("maker/gemma", &entry.model_name(), Some(65_536));
                });
                entry
            }
        };
        let file = match &entry.runner {
            Runner::LlamaCpp { file } | Runner::Splash { file } => file.clone(),
            Runner::LmStudio { .. } => mac
                .paths
                .lmstudio_models
                .join("maker/gemma/model.safetensors"),
        };
        let model = model(&entry, &file);
        Self {
            mac,
            studio: Arc::new(studio),
            control,
            entry,
            model,
            chat,
            around,
            timing: TIMING,
        }
    }

    fn options(&self) -> Options {
        let around = self.around.clone();
        Options {
            surroundings: Surroundings::new(move || *around.lock().unwrap()),
            timing: self.timing,
        }
    }

    fn test(&self) -> Result<Option<Report>, TrialError> {
        self.test_with(&Cancel::default(), &|_| {})
    }

    fn test_with(
        &self,
        cancel: &Cancel,
        progress: &dyn Fn(Part),
    ) -> Result<Option<Report>, TrialError> {
        let options = self.options();
        self.control
            .try_model(&self.entry, &self.model, &options, cancel, progress)
    }

    fn report(&self) -> Report {
        self.test().unwrap().unwrap()
    }
}

/// Whether the question belongs to this part. The names are the ones of [`Part`].
fn is_part(question: &Value, part: &str) -> bool {
    let messages = question["messages"].as_array().unwrap();
    let last = messages[messages.len() - 1]["content"].as_str().unwrap();
    match part {
        "warm-up" => last == "Say hi",
        "short text" => last.contains("Record 0:"),
        "long text" => last.contains("expired certificate"),
        "next question" => last.contains("one-liner"),
        "tool" => last.contains("release notes"),
        "result of a tool" => messages.len() == 3 && question["tools"].is_array(),
        // The second step of the first one
        "job" => messages[0]["role"] == "system" && messages.len() == 4,
        _ => unreachable!(),
    }
}

const PARTS: [&str; 7] = [
    "warm-up",
    "short text",
    "long text",
    "next question",
    "tool",
    "result of a tool",
    "job",
];

#[test]
fn a_good_model_passes_everything_in_both_servers() {
    for dialect in BOTH {
        let slowly = move |question: &Value| {
            let say = Say {
                reads_for: Duration::from_millis(20),
                pause: Duration::from_millis(1),
                ..good_answer(question, false)
            };
            say.script(dialect, true)
        };
        let desk = Desk::with(dialect, slowly);
        let parts = RefCell::new(Vec::new());
        let progress = |part| parts.borrow_mut().push(part);
        let report = desk
            .test_with(&Cancel::default(), &progress)
            .unwrap()
            .unwrap();

        assert_eq!(report.questions, QUESTIONS);
        assert!(report.started_at > 1_700_000_000 && report.seconds > 0.0);
        assert_eq!(report.passed(), 10, "{:?}", report.cases);
        assert!(report.cases.iter().all(|case| case.answer.is_none()));
        assert_eq!(report.jobs_done(), 3, "{:?}", report.jobs);
        let steps: Vec<_> = report.jobs.iter().map(|job| (job.job, job.steps)).collect();
        let expected = [
            (Job::LogReport, 3),
            (Job::ChangePort, 2),
            (Job::CloseTickets, 3),
        ];
        assert_eq!(steps, expected);
        for job in &report.jobs {
            assert_eq!((job.problem, job.answer.as_ref()), (None, None));
            // Each step takes at least the time to read it.
            assert!(job.seconds >= 0.02 * job.steps as f64 && job.tokens > job.steps);
        }
        assert_eq!(report.doubts(), []);
        assert!(!report.thinks_always());
        let LongText::Read { first, found, next } = report.long_text else {
            panic!("{:?}", report.long_text);
        };
        assert_eq!(found, Some(true));
        for (speed, tokens) in [(report.short_text, 3000), (first, 19_000), (next, 19_200)] {
            assert!(speed.first_token_seconds.unwrap() >= 0.02);
            assert!(speed.answer_per_second.unwrap() > 0.0);
            assert_eq!(speed.prompt_tokens, Some(tokens));
            assert!(speed.is_counted_by_server);
        }
        assert!(report.short_text.prompt_per_second.is_some());
        // Only llama-server says how much of the second question came from the cache.
        let is_llama = dialect == Dialect::LlamaServer;
        assert_eq!(next.prompt_per_second.is_some(), is_llama);
        assert_eq!(
            report.conditions.had_other_request,
            is_llama.then_some(false)
        );

        let subject = &report.subject;
        assert_eq!(
            (subject.key.as_str(), subject.context),
            (&*desk.entry.key, 65_536)
        );
        assert_eq!(
            (subject.size_bytes, subject.quantization.as_deref()),
            (5 * GB, Some("Q4_K_M"))
        );
        assert_eq!(subject.flags, desk.entry.extra_flags);
        let engine = subject.engine.as_deref();
        if is_llama {
            assert_eq!(subject.program, Program::LlamaServer);
            assert_eq!(engine, Some("llama.cpp b9000-test"));
            assert_eq!(subject.file, desk.model.files[0].path);
        } else {
            assert_eq!(subject.program, Program::LmStudio);
            assert_eq!(engine, Some("mlx-llm-test 1.2.3"));
            assert_eq!(subject.file, desk.model.files[0].path.parent().unwrap());
        }

        let parts = parts.into_inner();
        let first = [
            Part::WarmUp,
            Part::ShortText,
            Part::LongText,
            Part::NextQuestion,
        ];
        assert_eq!(parts[..4], first);
        assert_eq!(parts.len(), 14 + 8);
        for (index, case) in Case::ALL.into_iter().enumerate() {
            let number = index + 1;
            assert_eq!(
                parts[4 + index],
                Part::Tool {
                    case,
                    number,
                    of: 10
                }
            );
        }
        let job = |job, number, step| Part::Job {
            job,
            number,
            of: 3,
            step,
        };
        assert_eq!(parts[14], job(Job::LogReport, 1, 1));
        assert_eq!(parts[21], job(Job::CloseTickets, 3, 3));
    }
}

#[test]
fn a_job_that_goes_wrong_is_no_error() {
    for dialect in BOTH {
        let desk = Desk::with(dialect, move |question| {
            let messages = question["messages"].as_array().unwrap();
            let task = messages.get(1).map(|task| task["content"].to_string());
            let is_job = messages[0]["role"] == "system";
            let task = task.filter(|_| is_job).unwrap_or_default();
            let say = if task.contains("/srv/logs") {
                // Says that it has done something, but has not
                Say::text("The service with the most errors is proxy.")
            } else if task.contains("/srv/app") {
                let message = "the request exceeds the available context size";
                return Script::error(400, &json!({ "error": { "message": message } }));
            } else if task.contains("/srv/tickets") && messages.len() == 2 {
                let delete = json!({ "path": "/srv/tickets/1042.txt" });
                Say::calls(&[("delete_file", delete)])
            } else {
                good_answer(question, false)
            };
            say.script(dialect, true)
        });
        let report = desk.report();
        assert_eq!((report.passed(), report.jobs_done()), (10, 0));
        let results: Vec<_> = report
            .jobs
            .iter()
            .map(|job| (job.outcome, job.problem, job.steps))
            .collect();
        let expected = [
            (CaseOutcome::Wrong, Some(JobProblem::Unfinished), 1),
            (CaseOutcome::CutOff, Some(JobProblem::Unfinished), 0),
            (CaseOutcome::Wrong, Some(JobProblem::Harm), 3),
        ];
        assert_eq!(results, expected);
        let answers: Vec<_> = report
            .jobs
            .iter()
            .map(|job| job.answer.as_deref())
            .collect();
        let proxy = Some("The service with the most errors is proxy.");
        assert_eq!(answers, [proxy, None, Some("Everything is done.")]);
        // Every answer gets as many tokens as the ones before have left.
        let asked = desk.chat.asked();
        let limits: Vec<_> = asked[asked.len() - 3..]
            .iter()
            .map(|question| question["max_tokens"].as_u64().unwrap())
            .collect();
        assert!(limits[0] == 4000 && limits[0] > limits[1] && limits[1] > limits[2]);
    }
}

#[test]
fn what_the_model_is_asked() {
    for dialect in BOTH {
        let desk = Desk::new(dialect);
        desk.report();
        let first = desk.chat.asked();
        desk.report();
        let both = desk.chat.asked();
        let second = &both[first.len()..];
        // 4 for the speed, 10 cases with a second answer in three of them, and 8 steps in the jobs
        assert_eq!((first.len(), second.len()), (17 + 8, 17 + 8));

        for question in &both {
            assert_eq!(question["model"], *desk.entry.model_name());
            assert_eq!(
                (&question["temperature"], question["seed"].is_u64()),
                (&json!(0), true)
            );
            let has_tools = question["tools"].is_array();
            let is_quiet = match dialect {
                Dialect::LlamaServer => {
                    question["chat_template_kwargs"] == json!({ "enable_thinking": false })
                }
                Dialect::LmStudio => question["reasoning_effort"] == "none",
            };
            // With tools, the model works as in a real agent.
            assert_eq!(is_quiet, !has_tools);
        }
        let limits: Vec<_> = first
            .iter()
            .map(|q| q["max_tokens"].as_u64().unwrap())
            .collect();
        assert_eq!(limits[..5], [8, 256, 200, 200, 2048]);
        // The second answer has what the first one has left.
        assert!(limits[5..17].iter().filter(|&&limit| limit < 2048).count() == 3);

        // Every text is new, except for the second question to the log.
        let text = |question: &Value, at: usize| question["messages"][at]["content"].clone();
        for at in [1, 2] {
            assert_ne!(text(&first[at], 0), text(&second[at], 0));
        }
        assert_eq!(text(&first[2], 0), text(&first[3], 0));
        assert_eq!(first[3]["messages"].as_array().unwrap().len(), 3);
        assert_eq!(first[3]["messages"][1]["role"], "assistant");
        // The questions with tools have to give the same answers again.
        assert_eq!(first[4..], second[4..]);

        // Each result names its call.
        let result = |question: &&Value| question["messages"].as_array().unwrap().len() == 3;
        for question in first[4..17].iter().filter(result) {
            let messages = &question["messages"];
            let id = &messages[1]["tool_calls"][0]["id"];
            assert!(id.is_string());
            assert_eq!(
                (&messages[2]["role"], &messages[2]["tool_call_id"]),
                (&json!("tool"), id)
            );
        }
    }
}

#[test]
fn a_model_that_cannot_stop_thinking() {
    for dialect in BOTH {
        let always = move |question: &Value| {
            let is_warm_up = is_part(question, "warm-up");
            // Not a single one of its 200 tokens is left for the answer.
            let say = if is_part(question, "long text") {
                Say::text("")
                    .thinking("The user wants to know which line is odd")
                    .cut_off()
            } else {
                good_answer(question, false).thinking("The user wants something.")
            };
            if is_warm_up && question["reasoning_effort"] == "none" {
                let message = "Invalid 'reasoning_effort' value: 'none'";
                return Script::error(400, &json!({ "error": { "message": message } }));
            }
            say.script(dialect, true)
        };
        let desk = Desk::with(dialect, always);
        let report = desk.report();
        assert!(report.thinks_always() && report.short_text.has_thought);
        // Nobody knows whether it would have found the line.
        assert!(matches!(
            report.long_text,
            LongText::Read { found: None, .. }
        ));
        assert_eq!(report.passed(), 10);
        let asked = desk.chat.asked();
        if dialect == Dialect::LmStudio {
            // Refused once, and not tried again
            assert_eq!(asked[0]["reasoning_effort"], "none");
            assert!(
                asked[1..]
                    .iter()
                    .all(|q| q.get("reasoning_effort").is_none())
            );
        }
    }
}

#[test]
fn a_bad_model_gets_a_report_too() {
    for dialect in BOTH {
        let desk = Desk::with(dialect, move |question| {
            let say = match question["tools"].is_array() {
                _ if is_part(question, "tool") => Say::text("").thinking("Hm. ").cut_off(),
                true => Say::text("I do not know."),
                false => Say::text(""),
            };
            say.script(dialect, true)
        });
        let report = desk.report();
        assert_eq!((report.passed(), report.jobs_done()), (0, 0));
        assert_eq!(report.short_text.first_token_seconds, None);
        assert!(matches!(
            report.long_text,
            LongText::Read {
                found: Some(false),
                ..
            }
        ));
        for result in &report.cases {
            let (outcome, answer) = match result.case {
                Case::Search => (CaseOutcome::CutOff, "Hm."),
                _ => (CaseOutcome::Wrong, "I do not know."),
            };
            assert_eq!(
                (result.outcome, result.answer.as_deref()),
                (outcome, Some(answer))
            );
        }
    }
}

/// Together with all answers, a case has 2,048 tokens.
#[test]
fn a_case_ends_when_its_tokens_are_used() {
    let desk = Desk::with(Dialect::LlamaServer, |question| {
        let mut say = good_answer(question, false);
        if is_part(question, "result of a tool") {
            assert!(question["max_tokens"].as_u64().unwrap() < 60);
            say = say.cut_off();
        } else if question["tools"].is_array() {
            say.thinking = vec!["Hm. ".to_owned(); 2000];
        }
        say.script(Dialect::LlamaServer, true)
    });
    let report = desk.report();
    let cut_off = |result: &&CaseResult| result.outcome == CaseOutcome::CutOff;
    let cases: Vec<Case> = report
        .cases
        .iter()
        .filter(cut_off)
        .map(|result| result.case)
        .collect();
    assert_eq!(cases, [Case::UseResult, Case::TwoCalls, Case::Retry]);
}

#[test]
fn a_cancellation_ends_every_part_within_a_second() {
    for dialect in BOTH {
        for part in PARTS {
            let has_hung = Arc::new(AtomicUsize::new(0));
            let hung = has_hung.clone();
            let desk = Desk::with(dialect, move |question| {
                if is_part(question, part) {
                    hung.fetch_add(1, Ordering::Relaxed);
                    // Still reads the question. LM Studio may send the head of its answer before.
                    let steps = vec![Step::Hang];
                    return Script { code: 200, steps };
                }
                good_answer(question, false).script(dialect, true)
            });
            let cancel = Cancel::default();
            let (result, cancelled) = thread::scope(|scope| {
                let (cancel, has_hung) = (&cancel, &has_hung);
                let cancelled = scope.spawn(move || {
                    while has_hung.load(Ordering::Relaxed) == 0 {
                        thread::sleep(Duration::from_millis(1));
                    }
                    thread::sleep(Duration::from_millis(30));
                    cancel.cancel();
                    Instant::now()
                });
                let result = desk.test_with(cancel, &|_| {});
                (result, cancelled.join().unwrap())
            });
            assert!(
                cancelled.elapsed() < SECOND,
                "{part}: {:?}",
                cancelled.elapsed()
            );
            assert_eq!(result, Ok(None), "{part}");
            // Every question has an end, and only the last one was closed by the app.
            let is_closed = || {
                let (closed, asked) = (desk.chat.closed(), desk.chat.asked().len());
                let early = closed
                    .iter()
                    .filter(|c| matches!(c, Closed::ByClient(_)))
                    .count();
                closed.len() == asked
                    && early == 1
                    && matches!(closed.last(), Some(Closed::ByClient(_)))
            };
            while !is_closed() {
                assert!(
                    cancelled.elapsed() < SECOND,
                    "{part}: {:?}",
                    desk.chat.closed()
                );
                thread::sleep(Duration::from_millis(1));
            }
            // Nothing was stopped, and nothing keeps the next test from running.
            assert_eq!(desk.control.others().ollama, Some(Vec::new()));
            assert!(
                control::lock_file(&desk.mac.paths.trial_lock())
                    .unwrap()
                    .is_some()
            );
        }
    }
}

/// Does `change` in the middle of an answer of this part. The connection is lost then.
fn change_in(
    dialect: Dialect,
    part: &'static str,
    change: impl Fn(&Mac, &FakeLmStudio) + Send + Sync + 'static,
) -> Result<Option<Report>, TrialError> {
    type Change = Box<dyn Fn() + Send + Sync>;
    let later: Arc<Mutex<Option<Change>>> = Arc::default();
    let now = later.clone();
    let desk = Desk::with(dialect, move |question| {
        let mut script = good_answer(question, false).script(dialect, true);
        if is_part(question, part) {
            let now = now.clone();
            let change = move || {
                if let Some(change) = now.lock().unwrap().as_ref() {
                    change();
                }
            };
            script.steps.truncate(3);
            script
                .steps
                .extend([Step::Do(Arc::new(change)), Step::Break]);
        }
        script
    });
    let desk = Arc::new(desk);
    let for_change = Arc::downgrade(&desk);
    *later.lock().unwrap() = Some(Box::new(move || {
        if let Some(desk) = for_change.upgrade() {
            change(&desk.mac, &desk.studio);
        }
    }));
    let result = desk.test();
    // Else the server would be dropped by its own thread.
    *later.lock().unwrap() = None;
    result
}

#[test]
fn llama_server_is_stopped_replaced_or_crashes_in_the_middle() {
    for part in ["short text", "long text", "result of a tool"] {
        let result = change_in(Dialect::LlamaServer, part, |mac, _| {
            mac.fake.outside(|world| world.llm_stop());
        });
        assert_eq!(result, Err(TrialError::Stopped), "{part}");
        for key in ["big", "small"] {
            let result = change_in(Dialect::LlamaServer, part, move |mac, _| {
                mac.fake.outside(|world| world.llm_start(key));
            });
            assert_eq!(result, Err(TrialError::Replaced), "{part}, {key}");
        }
        // launchd starts it again after two questions.
        let result = change_in(Dialect::LlamaServer, part, |mac, _| {
            mac.fake.world().run = Started::Crashes(0, "GGML_ASSERT\n");
        });
        assert_eq!(result, Err(TrialError::Crashed), "{part}");
        let result = change_in(Dialect::LlamaServer, part, |mac, studio| {
            mac.fake.outside(|world| world.llm_stop());
            studio.outside(|world| world.load("maker/gpt", "llm-manager/gpt", Some(65_536)));
        });
        assert_eq!(result, Err(TrialError::Replaced), "{part}");
        // The server is still there, so it was something else.
        let result = change_in(Dialect::LlamaServer, part, |_, _| {});
        assert_eq!(result, Err(TrialError::Broken), "{part}");
    }
}

#[test]
fn a_model_in_lm_studio_is_unloaded_or_replaced_in_the_middle() {
    let unload = |studio: &FakeLmStudio| {
        studio.outside(|world| {
            world
                .models
                .iter_mut()
                .for_each(|model| model.instances.clear())
        });
    };
    for part in ["short text", "long text", "result of a tool"] {
        let result = change_in(Dialect::LmStudio, part, move |_, studio| unload(studio));
        assert_eq!(result, Err(TrialError::Stopped), "{part}");
        let result = change_in(Dialect::LmStudio, part, |_, studio| {
            studio.outside(|world| world.runs = false);
        });
        assert_eq!(result, Err(TrialError::Stopped), "{part}");
        let result = change_in(Dialect::LmStudio, part, move |_, studio| {
            unload(studio);
            studio.outside(|world| world.load("maker/gpt", "llm-manager/gpt", Some(65_536)));
        });
        assert_eq!(result, Err(TrialError::Replaced), "{part}");
        // A model that the user has loaded has replaced nothing.
        let result = change_in(Dialect::LmStudio, part, move |_, studio| {
            unload(studio);
            studio.outside(|world| world.load("maker/gpt", "maker/gpt", Some(8192)));
        });
        assert_eq!(result, Err(TrialError::Stopped), "{part}");
        let result = change_in(Dialect::LmStudio, part, move |mac, studio| {
            unload(studio);
            mac.fake.outside(|world| world.llm_start("big"));
        });
        assert_eq!(result, Err(TrialError::Replaced), "{part}");
        let result = change_in(Dialect::LmStudio, part, |_, _| {});
        assert_eq!(result, Err(TrialError::Broken), "{part}");
    }
}

/// Between two questions no connection is lost, so only a look tells it.
#[test]
fn a_change_between_two_questions_is_noticed() {
    let desk = Desk::new(Dialect::LlamaServer);
    let progress = |part| {
        if part == Part::LongText {
            desk.mac.fake.outside(|world| {
                world.llm_start("big");
            });
        }
    };
    let result = desk.test_with(&Cancel::default(), &progress);
    assert_eq!(result, Err(TrialError::Replaced));
    // The other model was not asked anything.
    assert_eq!(desk.chat.asked().len(), 2);
}

#[test]
fn an_error_of_the_server_ends_the_test() {
    for dialect in BOTH {
        let desk = Desk::with(dialect, move |question| {
            if is_part(question, "tool") {
                return Script::error(500, &json!({ "error": { "message": "no template" } }));
            }
            good_answer(question, false).script(dialect, true)
        });
        let refused = TrialError::Refused {
            code: 500,
            message: "no template".to_owned(),
        };
        assert_eq!(desk.test(), Err(refused));
    }
}

/// A model that answers in Splash, which somebody has started, and what happens when the test comes to
/// the long text
fn while_in_splash(
    desk: &Desk,
    running: &Running,
    change: impl Fn(&fake_splash::Work),
) -> Result<Option<Report>, TrialError> {
    running.set_talk(desk.chat.talk());
    let work = running.work();
    desk.test_with(&Cancel::default(), &|part| {
        if matches!(part, Part::LongText) {
            change(&work);
        }
    })
}

#[test]
fn a_crash_in_splash_is_no_slow_answer() {
    let (desk, fake) = in_splash();
    let running = fake.foreign_with(fake.port, &format!("local/{}", desk.entry.key));
    // From before the test
    running.work().restarts.store(2, Ordering::Relaxed);
    let report = while_in_splash(&desk, &running, |_| {}).unwrap().unwrap();
    assert_eq!(report.doubts(), []);
    assert_eq!(report.conditions.had_other_request, Some(false));
    // Splash answers all the same, because it asks its new engine once more.
    let result = while_in_splash(&desk, &running, |work| {
        work.restarts.fetch_add(1, Ordering::Relaxed);
    });
    assert_eq!(result, Err(TrialError::Crashed));

    // It gives up after several of them, and its file stays.
    let running = RefCell::new(Some(running));
    let result = desk.test_with(&Cancel::default(), &|part| {
        if part == Part::LongText {
            let running = running.take().unwrap();
            running.write(r#""failed","failure":{"kind":"internal","message":"no"}"#);
        }
    });
    assert_eq!(result, Err(TrialError::Crashed));
}

#[test]
fn splash_works_on_several_questions_at_once() {
    let (desk, fake) = in_splash();
    let running = fake.foreign_with(fake.port, &format!("local/{}", desk.entry.key));
    // Already there before the question
    let report = while_in_splash(&desk, &running, |work| {
        work.busy.store(3, Ordering::Relaxed)
    });
    assert_eq!(report.unwrap().unwrap().doubts(), [Doubt::OtherRequest]);
    // Too busy to say anything new
    let report = while_in_splash(&desk, &running, |work| {
        work.busy.store(u64::MAX, Ordering::Relaxed);
        work.is_old.store(true, Ordering::Relaxed);
    });
    assert_eq!(report.unwrap().unwrap().doubts(), []);
    let work = running.work();
    work.busy.store(0, Ordering::Relaxed);
    work.is_old.store(false, Ordering::Relaxed);

    // It comes while the model answers, so nobody has to wait, and both are slower.
    let chat = FakeChat::new(move |question| {
        if is_part(question, "long text") {
            work.questions.fetch_add(1, Ordering::Relaxed);
        }
        good_answer(question, false).script(Dialect::LlamaServer, true)
    });
    let desk = Desk { chat, ..desk };
    let report = while_in_splash(&desk, &running, |_| {});
    assert_eq!(report.unwrap().unwrap().doubts(), [Doubt::OtherRequest]);
}

#[test]
fn memory_that_splash_has_given_back_is_not_measured() {
    let (desk, fake) = in_splash();
    let running = fake.foreign_with(fake.port, &format!("local/{}", desk.entry.key));
    let asks = |is_released| {
        let before = desk.chat.asked().len();
        let report = while_in_splash(&desk, &running, |work| {
            work.released.store(is_released, Ordering::Relaxed);
        });
        assert_eq!(report.unwrap().unwrap().doubts(), []);
        let asked = desk.chat.asked().split_off(before);
        let at = asked
            .iter()
            .position(|question| is_part(question, "long text"));
        let is_greeting = is_part(&asked[at.unwrap() - 1], "warm-up");
        (asked.len(), is_greeting)
    };
    let (usual, is_greeting) = asks(false);
    assert!(!is_greeting);
    assert_eq!(asks(true), (usual + 1, true));
}

#[test]
fn a_question_without_enough_memory_has_a_reason_of_its_own() {
    for (code, name, message) in [
        (503, "resource_timeout", "no memory within 30 s"),
        (
            400,
            "context_length_exceeded",
            "prompt does not fit in this server's memory: 19107 tokens > 8000 tokens it holds",
        ),
    ] {
        let error = json!({ "error": { "message": message, "type": "x", "code": name } });
        // As the answer, and in the middle of one
        for is_late in [false, true] {
            let (desk, fake) = in_splash();
            let running = fake.foreign_with(fake.port, &format!("local/{}", desk.entry.key));
            let error = error.clone();
            let chat = FakeChat::new(move |question| {
                let good = good_answer(question, false).script(Dialect::LlamaServer, true);
                match (is_part(question, "long text"), is_late) {
                    (false, _) => good,
                    (true, false) => Script::error(code, &error),
                    (true, true) => {
                        let first = good.steps.into_iter().take(3);
                        let steps = first.chain([Step::Event(error.clone())]).collect();
                        Script { code: 200, steps }
                    }
                }
            });
            let desk = Desk { chat, ..desk };
            let out_of_memory = Err(TrialError::OutOfMemory(message.to_owned()));
            assert_eq!(while_in_splash(&desk, &running, |_| {}), out_of_memory);
        }
    }
}

/// An entry for Splash with the file of `big`, and the Splash that could run it
fn in_splash() -> (Desk, FakeSplash) {
    let desk = Desk::new(Dialect::LlamaServer);
    let big = desk.mac.entry("big").clone();
    let file = big.runner.file().unwrap().to_owned();
    let runner = Runner::Splash { file };
    let entry = Entry { runner, ..big };
    desk.mac.fake.outside(|world| world.llm_stop());
    let paths = &desk.mac.paths;
    let fake = FakeSplash::install(&paths.home, &paths.splash_runtime(), &paths.splash_log());
    (Desk { entry, ..desk }, fake)
}

#[test]
fn a_model_in_splash_is_tested() {
    let (desk, fake) = in_splash();
    let model = format!("local/{}", desk.entry.key);
    let other = fake.foreign_with(fake.port, "local/another");
    assert_eq!(desk.test(), Err(TrialError::NotRunning));
    drop(other);

    let running = fake.foreign_with(fake.port, &model);
    running.write(r#""warming","warmup":{"steps_done":1,"steps":2}"#);
    assert_eq!(desk.test(), Err(TrialError::NotReady));
    running.write(r#""ready""#);
    running.set_talk(desk.chat.talk());
    let report = desk.report();
    assert_eq!(report.subject.program, Program::Splash);
    assert_eq!(report.subject.context, 65_536);
    // Somebody else has started it, so it only knows the name from its start.
    let asked = desk.chat.asked();
    assert!(!asked.is_empty() && asked.iter().all(|question| question["model"] == *model));
    assert_eq!(report.passed(), report.cases.len());
    assert_eq!(report.jobs_done(), report.jobs.len());

    // It ends in the middle.
    let running = Cell::new(Some(running));
    let result = desk.test_with(&Cancel::default(), &|part| {
        if matches!(part, Part::ShortText) {
            drop(running.take());
        }
    });
    assert_eq!(result, Err(TrialError::Stopped));
}

#[test]
fn only_a_model_that_is_running_is_tested() {
    for dialect in BOTH {
        let desk = Desk::new(dialect);
        desk.mac.fake.outside(|world| world.llm_stop());
        desk.studio.outside(|world| {
            // A model of the user, which LM Studio could load by itself
            world.models[0].instances = vec![("maker/gemma".to_owned(), Some(8192))];
        });
        assert_eq!(desk.test(), Err(TrialError::NotRunning));
        assert!(desk.chat.asked().is_empty());
    }
    let desk = Desk::new(Dialect::LlamaServer);
    desk.mac.fake.world().run = Started::Never;
    assert_eq!(desk.test(), Err(TrialError::NotReady));
    let other = Desk {
        entry: desk.mac.entry("big").clone(),
        ..Desk::new(Dialect::LlamaServer)
    };
    assert_eq!(other.test(), Err(TrialError::NotRunning));

    // The same file in llama-server is not the one in Splash.
    let (desk, _) = in_splash();
    let (file, key) = (desk.entry.runner.file().unwrap(), &desk.entry.key);
    let runner = Runner::LlamaCpp { file: file.into() };
    assert!(desk.mac.entry(key).runner == runner);
    desk.mac.fake.outside(|world| world.llm_start(key));
    assert_eq!(desk.test(), Err(TrialError::NotRunning));

    // `twin` has the file and the alias of `big`, but it is another entry with flags of its own.
    let desk = Desk::new(Dialect::LlamaServer);
    let entries = ["big", "twin"].map(|key| desk.mac.entry(key).clone());
    let list = Registry {
        default_key: None,
        entries: entries.to_vec(),
    };
    list.save(&desk.mac.paths).unwrap();
    desk.mac.fake.outside(|world| world.llm_start("twin"));
    let [big, twin] = entries;
    let big = Desk { entry: big, ..desk };
    assert_eq!(big.test(), Err(TrialError::NotRunning));
    let twin = Desk { entry: twin, ..big };
    assert_eq!(twin.report().subject.key, "twin");
}

#[test]
fn one_test_at_a_time() {
    let desk = Desk::new(Dialect::LlamaServer);
    let lock = control::lock_file(&desk.mac.paths.trial_lock()).unwrap();
    assert_eq!(desk.test(), Err(TrialError::Busy));
    drop(lock);
    // A start or stop is still possible during a test.
    let lock = control::lock(&desk.mac.paths).unwrap();
    assert!(desk.test().unwrap().is_some());
    drop(lock);
}

#[test]
fn a_small_context_leaves_out_the_long_text() {
    let left_out = |context| LongText::LeftOut {
        context,
        needed: speed::LOG_CONTEXT,
    };
    // The entry has more, but the server says what counts.
    let desk = Desk::new(Dialect::LlamaServer);
    desk.mac.fake.world().context = 8192;
    let report = desk.report();
    assert_eq!(
        (&report.long_text, report.subject.context),
        (&left_out(8192), 8192)
    );
    assert_eq!((report.passed(), report.jobs.len()), (10, 0));
    assert!(
        !desk
            .chat
            .asked()
            .iter()
            .any(|question| is_part(question, "long text"))
    );

    let desk = Desk::new(Dialect::LmStudio);
    desk.studio.outside(|world| {
        world.models[0].instances[0].1 = Some(16_384);
    });
    assert_eq!(desk.report().long_text, left_out(16_384));

    // Enough for the usual model, but not for this one
    for dialect in BOTH {
        let desk = Desk::with(dialect, move |question| {
            if is_part(question, "long text") {
                let message = "the request exceeds the available context size";
                return Script::error(400, &json!({ "error": { "message": message } }));
            }
            good_answer(question, false).script(dialect, true)
        });
        assert_eq!(desk.report().long_text, left_out(65_536));
    }
}

#[test]
fn others_that_use_the_model_are_waited_for_and_noted() {
    let desk = Desk::new(Dialect::LlamaServer);
    desk.mac.fake.world().busy = Some(5);
    let parts = RefCell::new(Vec::new());
    let progress = |part| parts.borrow_mut().push(part);
    let report = desk
        .test_with(&Cancel::default(), &progress)
        .unwrap()
        .unwrap();
    assert_eq!(report.doubts(), [Doubt::OtherRequest]);
    let first = [
        Part::WarmUp,
        Part::WaitingForOthers,
        Part::WarmUp,
        Part::ShortText,
    ];
    assert_eq!(parts.borrow()[..4], first);

    // Only the end of the question before
    desk.mac.fake.world().busy = Some(1);
    assert_eq!(desk.report().doubts(), []);
    // `--no-slots`
    desk.mac.fake.world().busy = None;
    let report = desk.report();
    assert_eq!(
        (report.conditions.had_other_request, report.doubts()),
        (None, vec![])
    );

    // Never free
    desk.mac.fake.world().busy = Some(usize::MAX);
    let impatient = Desk {
        timing: Timing {
            others: Duration::from_millis(50),
            ..TIMING
        },
        ..desk
    };
    assert_eq!(impatient.test(), Err(TrialError::InUse));
    let desk = Desk {
        timing: TIMING,
        ..impatient
    };
    let (cancel, cancelled) = (Cancel::default(), RefCell::new(None));
    let progress = |part| {
        if part == Part::WaitingForOthers {
            cancel.cancel();
            *cancelled.borrow_mut() = Some(Instant::now());
        }
    };
    assert_eq!(desk.test_with(&cancel, &progress), Ok(None));
    assert!(cancelled.into_inner().unwrap().elapsed() < SECOND);
}

/// Somebody else was faster by a moment, so the question had to wait in the server.
#[test]
fn a_question_that_had_to_wait_is_noted() {
    let desk = Desk::with(Dialect::LlamaServer, |question| {
        let mut script = good_answer(question, false).script(Dialect::LlamaServer, true);
        if is_part(question, "short text") {
            script
                .steps
                .insert(0, Step::Wait(QUEUED + Duration::from_millis(100)));
        }
        script
    });
    assert_eq!(desk.report().doubts(), [Doubt::OtherRequest]);
}

#[test]
fn conditions_during_the_test_are_in_the_report() {
    let around: Arc<Mutex<Around>> = Arc::new(Mutex::new(quiet()));
    let sample: Arc<Mutex<Sample>> = Arc::default();
    let (one, other) = (around.clone(), sample.clone());
    let with_swap = |used| Sample {
        swap: Some(Swap {
            used,
            total: 8 * GB,
        }),
        ..Sample::default()
    };
    *sample.lock().unwrap() = with_swap(GB);
    let desk = Desk::on(around, sample, Dialect::LmStudio, move |question| {
        let mut say = good_answer(question, false);
        let is_bad = is_part(question, "long text");
        *one.lock().unwrap() = Around {
            heat: Some(if is_bad { Heat::Serious } else { Heat::Fair }),
            ..quiet()
        };
        *other.lock().unwrap() = with_swap(if is_bad { 4 * GB } else { 2 * GB });
        if is_bad {
            say.reads_for = Duration::from_millis(300);
        }
        say.script(Dialect::LmStudio, true)
    });
    let report = desk.report();
    let more_swap = Doubt::MoreSwap {
        before: GB,
        most: 4 * GB,
    };
    assert_eq!(report.doubts(), [more_swap, Doubt::Heat(Heat::Serious)]);
    let conditions = report.conditions;
    assert_eq!(
        (conditions.before.swap, conditions.after.swap),
        (Some(GB), Some(2 * GB))
    );
    assert_eq!(conditions.after.heat, Some(Heat::Fair));
}

#[test]
fn other_programs_count_during_the_questions_about_the_speed() {
    let desk = Desk::new(Dialect::LlamaServer);
    let server = desk.control.llama_status().unwrap().pid.unwrap();
    let part = Arc::new(Mutex::new(None));
    // A second passes between two looks. In it, the server and the app work for one second
    // together, and others for as many as the part says.
    let time: Arc<Mutex<Work>> = Arc::default();
    let (current, looked_in) = (part.clone(), Arc::new(Mutex::new(Vec::new())));
    let looks = looked_in.clone();
    let work = move || {
        let part = *current.lock().unwrap();
        looks.lock().unwrap().push(part);
        let mut work = time.lock().unwrap();
        let others = if part == Some(Part::LongText) { 5 } else { 1 };
        work.at += SECOND;
        work.all = Some(work.all.unwrap_or_default() + SECOND * (others + 1));
        let used = work.all.unwrap();
        let process = |pid, name: &str, used| Process {
            pid,
            started: 7,
            name: name.into(),
            used,
        };
        work.processes = vec![
            process(server, "llama-server", work.at / 2),
            process(std::process::id(), "this app", work.at / 2),
            process(1, "compiler", (used - work.at) / 2),
        ];
        work.clone()
    };
    let options = desk.options();
    let options = Options {
        surroundings: options.surroundings.with_work(work),
        ..options
    };
    let progress = |now| *part.lock().unwrap() = Some(now);
    let report = desk
        .control
        .try_model(
            &desk.entry,
            &desk.model,
            &options,
            &Cancel::default(),
            &progress,
        )
        .unwrap()
        .unwrap();
    // The busiest question counts, not the last one.
    let load = report.conditions.others.clone().unwrap();
    let busiest = load.busiest.clone().unwrap();
    assert_eq!((load.percent, busiest.percent), (500, 250));
    assert_eq!(busiest.name, "compiler");
    assert_eq!(report.doubts(), [Doubt::Load(load)]);
    let mut looked_in = looked_in.lock().unwrap().clone();
    looked_in.dedup();
    let speed = [Part::ShortText, Part::LongText, Part::NextQuestion];
    assert_eq!(looked_in, speed.map(Some));

    // Only the name is stored, and older results have nothing of this.
    let mut line = serde_json::to_value(&report).unwrap();
    let expected = json!({"percent": 500, "busiest": {"name": "compiler", "percent": 250}});
    assert_eq!(line["conditions"]["others"], expected);
    line["conditions"].as_object_mut().unwrap().remove("others");
    let older: Report = serde_json::from_value(line).unwrap();
    assert_eq!(
        (older.conditions.others.as_ref(), older.doubts()),
        (None, vec![])
    );
}

#[test]
fn questions_about_the_speed_wait_for_a_cool_mac() {
    // The Mac gets warm with every long answer, and cools down after some looks at it.
    let around: Arc<Mutex<Around>> = Arc::new(Mutex::new(quiet()));
    let warm = || Around {
        heat: Some(Heat::Fair),
        ..quiet()
    };
    let (heats, seen) = (around.clone(), Arc::new(Mutex::new(Vec::new())));
    let heat_at_question = seen.clone();
    let desk = Desk::on(around.clone(), Arc::default(), Dialect::LlamaServer, {
        move |question| {
            let mut around = heats.lock().unwrap();
            if is_part(question, "short text") || is_part(question, "long text") {
                heat_at_question.lock().unwrap().push(around.heat);
            }
            *around = warm();
            good_answer(question, false).script(Dialect::LlamaServer, true)
        }
    });
    let desk = Desk {
        timing: Timing {
            cool: Duration::from_millis(40),
            cooling: Duration::from_secs(20),
            ..TIMING
        },
        ..desk
    };
    let parts = RefCell::new(Vec::new());
    let progress = |part| {
        parts.borrow_mut().push((part, Instant::now()));
        if part == Part::CoolingDown {
            *around.lock().unwrap() = quiet();
        }
    };
    let report = desk.test_with(&Cancel::default(), &progress);
    let report = report.unwrap().unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some(Heat::Normal); 2]);
    let parts = parts.into_inner();
    let names: Vec<Part> = parts[..6].iter().map(|(part, _)| *part).collect();
    let expected = [
        Part::WarmUp,
        Part::CoolingDown,
        Part::ShortText,
        Part::CoolingDown,
        Part::LongText,
        Part::NextQuestion,
    ];
    assert_eq!(names, expected);
    for at in [1, 3] {
        // Cool for one moment is not enough.
        assert!(parts[at + 1].1 - parts[at].1 >= Duration::from_millis(40));
    }
    // It was warm in between, but never at the start of a measurement.
    assert_eq!(report.conditions.hottest, Some(Heat::Fair));
    assert_eq!(report.conditions.started_warm, Some(false));
    assert_eq!(report.doubts(), []);

    // It stays warm: the test goes on after a while, and says so.
    let timing = Timing {
        cooling: Duration::from_millis(50),
        ..desk.timing
    };
    let desk = Desk { timing, ..desk };
    *around.lock().unwrap() = warm();
    let report = desk.report();
    assert_eq!(report.conditions.started_warm, Some(true));
    assert_eq!(report.doubts(), [Doubt::Heat(Heat::Fair)]);

    // Nobody has to wait for the Mac to cancel.
    let timing = Timing {
        cooling: Duration::from_secs(20),
        ..desk.timing
    };
    let desk = Desk { timing, ..desk };
    let (cancel, cancelled) = (Cancel::default(), RefCell::new(None));
    let progress = |part| {
        if part == Part::CoolingDown {
            cancel.cancel();
            *cancelled.borrow_mut() = Some(Instant::now());
        }
    };
    assert_eq!(desk.test_with(&cancel, &progress), Ok(None));
    assert!(cancelled.into_inner().unwrap().elapsed() < SECOND);

    // A Mac that says nothing about its heat is not waited for.
    around.lock().unwrap().heat = None;
    let desk = Desk::new(Dialect::LlamaServer);
    desk.around.lock().unwrap().heat = None;
    assert_eq!(desk.report().conditions.started_warm, None);
}

#[test]
fn a_report_is_one_line_and_stays_readable() {
    for dialect in BOTH {
        let desk = Desk::new(dialect);
        let report = desk.report();
        let line = serde_json::to_string(&report).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Report>(&line).unwrap(), report);

        // A later version of the app has written more.
        let mut newer: Value = serde_json::from_str(&line).unwrap();
        newer["future"] = json!([1, 2]);
        for name in ["subject", "short_text", "long_text", "conditions"] {
            newer[name]["future"] = json!("x");
        }
        newer["long_text"]["first"]["future"] = json!(1);
        newer["cases"][0]["future"] = json!({});
        newer["jobs"][0]["future"] = json!(7);
        newer["conditions"]["before"]["future"] = json!(null);
        assert_eq!(serde_json::from_value::<Report>(newer).unwrap(), report);
    }

    // An older one has written less.
    let older = json!({
        "questions": 1, "started_at": 1_766_000_000, "seconds": 300.5,
        "subject": {
            "key": "small", "name": "Small", "program": "llama_server", "format": "gguf",
            "file": "/models/small.gguf", "size_bytes": 5, "context": 65536,
        },
        "short_text": { "first_token_seconds": 4.5, "answer_tokens": 256 },
        "long_text": { "state": "left_out", "context": 8192, "needed": 24000 },
        "cases": [
            { "case": "two_calls", "outcome": "cut_off", "answer": "Hm" },
            { "case": "retry", "outcome": "passed" },
        ],
    });
    let report: Report = serde_json::from_value(older).unwrap();
    assert_eq!((report.passed(), report.doubts()), (1, vec![]));
    assert_eq!(report.short_text.answer_per_second, None);
    assert_eq!(
        (report.subject.engine, report.subject.flags),
        (None, Vec::new())
    );
    assert_eq!(report.conditions, Conditions::default());
}
