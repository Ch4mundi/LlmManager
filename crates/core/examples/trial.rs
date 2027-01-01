//! Tests the model that is running, through the same code as the window. Starts and stops nothing:
//! `cargo run --release -p llm-core --example trial [-- --json] [-- --simulated [lm-studio] | --splash <name> <GGUF file>]`
//!
//! Without a running model, it only says so. `--splash` tests the one that the example `splash` has
//! started with this name and file. Pressing the Return key cancels the test. `--json` also
//! prints the result as the one line in which it can be stored.
//!
//! `--simulated` tests a made-up model in a made-up server on a free port, to see what this program
//! prints. No real server is asked then, and only a temporary folder is used.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{io, thread};

use llm_core::control::{Cancel, Control};
use llm_core::i18n::Language;
use llm_core::llama_server::{self, LlamaServer};
use llm_core::lm_studio::{self, LmStudio};
use llm_core::model::Model;
use llm_core::overview::{Overview, StartList};
use llm_core::paths::Paths;
use llm_core::registry::{Entry, Runner};
use llm_core::splash::{self, Splash};
use llm_core::system::Memory;
use llm_core::trial::{
    CaseOutcome, LongText, Moment, Options, Report, Speed, Surroundings, Timing,
};

#[allow(dead_code, reason = "made for the tests, which need more of it")]
#[path = "../tests/support/fake_chat.rs"]
mod fake_chat;
#[allow(dead_code, reason = "made for the tests, which need more of it")]
#[path = "../tests/support/fake_launchd.rs"]
mod fake_launchd;
#[allow(dead_code, reason = "made for the tests, which need more of it")]
#[path = "../tests/support/fake_lm_studio.rs"]
mod fake_lm_studio;

const LAUNCHCTL: &str = "/bin/launchctl";
const LLAMA_PORT: u16 = 8080;
const LM_STUDIO_PORT: u16 = 1234;
const OLLAMA_PORT: u16 = 11434;

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let is_json = arguments.contains(&"--json");
    arguments.retain(|argument| *argument != "--json");
    match arguments[..] {
        [] => {
            let control = real(Paths::real()?);
            let (entry, model) = running(&control)?;
            test(&control, &entry, &model, Timing::default(), is_json)
        }
        ["--splash", name, file] => {
            let control = real(Paths::real()?);
            let (entry, model) = in_splash(&control, name, Path::new(file))?;
            test(&control, &entry, &model, Timing::default(), is_json)
        }
        ["--simulated"] => simulated::test(false, is_json),
        ["--simulated", "lm-studio"] => simulated::test(true, is_json),
        _ => Err("usage: trial [--json] [--simulated [lm-studio] | --splash <name> <file>]".into()),
    }
}

fn real(paths: Paths) -> Control {
    let launchctl = PathBuf::from(LAUNCHCTL);
    let timing = llama_server::Timing::default();
    let llama = LlamaServer::new(paths.clone(), launchctl, LLAMA_PORT, timing);
    let lm_studio = LmStudio::new(paths.lms(), LM_STUDIO_PORT, lm_studio::Timing::default());
    let splash = Splash::new(
        paths.clone(),
        PathBuf::from(LAUNCHCTL),
        splash::PORT,
        splash::Timing::default(),
    );
    let memory = Memory::of_this_mac();
    Control::new(paths, llama, lm_studio, splash, OLLAMA_PORT, memory)
}

/// The entry and the files of the model that the app or `llm-start` has started
fn running(control: &Control) -> Result<(Entry, Model), Box<dyn Error>> {
    let list = StartList::open(control.paths())?;
    let entries: Vec<Entry> = list.entries.iter().map(|c| c.entry.clone()).collect();
    let status = control.status();
    let by_llama = status.llama.as_ref().ok();
    let mut entry = by_llama.and_then(|llama| llama.entry(&entries)).cloned();
    if entry.is_none()
        && let lm_studio::State::Running { loaded, .. } = &status.others.lm_studio
        && let Some(own) = loaded.iter().find(|instance| instance.is_own())
    {
        let is_it = |entry: &&Entry| own.identifier.as_ref() == Some(&entry.model_name());
        entry = entries.iter().find(is_it).cloned();
    }
    let entry = entry.ok_or("no model of the list is running; start one in the window first")?;
    let mut models = Overview::read(control.paths()).scan.models;
    control.name_models(&mut models);
    let model = models.into_iter().find(|model| entry.starts(model));
    let model = model.ok_or("the files of the running model were not found")?;
    Ok((entry, model))
}

fn in_splash(control: &Control, name: &str, file: &Path) -> Result<(Entry, Model), Box<dyn Error>> {
    let entry = Entry {
        runner: Runner::Splash {
            file: file.to_owned(),
        },
        ..Entry::for_llama_cpp(file, name, 65_536, &[])
    };
    let models = Overview::read(control.paths()).scan.models;
    let has_file = |model: &Model| model.files.iter().any(|part| part.path == file);
    let model = models.into_iter().find(has_file);
    Ok((entry, model.ok_or("there is no model with this file")?))
}

/// Says when Return was pressed. Not at the end of the input, so it also works without a terminal.
fn lines() -> Receiver<()> {
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        for _ in io::stdin().lines().map_while(Result::ok) {
            if sender.send(()).is_err() {
                return;
            }
        }
    });
    lines
}

fn test(
    control: &Control,
    entry: &Entry,
    model: &Model,
    timing: Timing,
    is_json: bool,
) -> Result<(), Box<dyn Error>> {
    let options = Options {
        // Only the app knows whether it downloads something.
        surroundings: Surroundings::of_this_mac(|| None),
        timing,
    };
    let lines = lines();
    let cancel = Cancel::default();
    let begin = Instant::now();
    let seconds = || begin.elapsed().as_secs_f32();
    println!("Tests {}. Return cancels the test.\n", entry.model_name());
    let result = thread::scope(|scope| {
        let test = scope.spawn(|| {
            control.try_model(entry, model, &options, &cancel, &|part| {
                println!("{:>7.1} s  {part:?}", seconds());
            })
        });
        while !test.is_finished() {
            if lines.try_recv().is_ok() && !cancel.is_cancelled() {
                println!("{:>7.1} s  Cancel", seconds());
                cancel.cancel();
            }
            thread::sleep(Duration::from_millis(20));
        }
        test.join()
    });
    println!("{:>7.1} s  End\n", seconds());
    let report = result.map_err(|_| "the test has panicked")??;
    let Some(report) = report else {
        println!("Cancelled, so there is no result.");
        return Ok(());
    };
    show(&report);
    if is_json {
        println!("\n{}", serde_json::to_string(&report)?);
    }
    Ok(())
}

fn maybe<T>(value: Option<T>, text: impl Fn(T) -> String) -> String {
    value.map_or_else(|| "unknown".to_owned(), text)
}

fn show(report: &Report) {
    let subject = &report.subject;
    let size = |bytes: u64| Language::English.size(bytes);
    println!("{} ({})", subject.name, subject.key);
    println!("  File          {}", subject.file.display());
    println!(
        "  Size          {}, {}",
        size(subject.size_bytes),
        subject.quantization.as_deref().unwrap_or("unknown type")
    );
    println!("  Program       {:?}", subject.program);
    println!(
        "  Engine        {}",
        maybe(subject.engine.clone(), |name| name)
    );
    println!("  Context       {}", subject.context);
    println!("  Flags         {}", subject.flags.join(" "));
    println!("  Questions     version {}", report.questions);
    println!("  Took          {:.0} s", report.seconds);

    println!("\nSpeed           first token     prompt  per s (server)     answer  per s (server)");
    show_speed("Short text", &report.short_text);
    match &report.long_text {
        LongText::Read { first, found, next } => {
            show_speed("Long text", first);
            show_speed("Next question", next);
            let found = maybe(*found, |found| if found { "yes" } else { "no" }.to_owned());
            println!("  Odd line found: {found}");
        }
        LongText::LeftOut { context, needed } => {
            println!("  Long text left out: it needs {needed} tokens of context, not {context}");
        }
    }
    if report.thinks_always() {
        println!("  The model thinks although it was asked not to.");
    }

    println!(
        "\nTools           {} of {}",
        report.passed(),
        report.cases.len()
    );
    for result in &report.cases {
        println!(
            "  {:<13} {:?}",
            format!("{:?}", result.case),
            result.outcome
        );
        if let Some(answer) = result.answer.as_ref().filter(|answer| !answer.is_empty()) {
            println!(
                "                {}",
                answer.replace('\n', "\n                ")
            );
        }
        if result.outcome == CaseOutcome::NoAnswer {
            println!("                (neither a call nor a text)");
        }
    }

    let done = report.jobs_done();
    println!("\nJobs            {done} of {}", report.jobs.len());
    for result in &report.jobs {
        let (name, outcome) = (format!("{:?}", result.job), format!("{:?}", result.outcome));
        let (steps, tokens) = (result.steps, result.tokens);
        println!(
            "  {name:<13} {outcome:<10} {:>6.1} s, {steps} steps, {tokens} tokens{}",
            result.seconds,
            result
                .problem
                .map_or_else(String::new, |problem| format!(", {problem:?}"))
        );
        if let Some(answer) = &result.answer {
            println!(
                "                {}",
                answer.replace('\n', "\n                ")
            );
        }
    }

    let conditions = &report.conditions;
    println!("\nConditions      before        after         during");
    let row = |name: &str, value: &dyn Fn(&Moment) -> String, during: String| {
        let (before, after) = (value(&conditions.before), value(&conditions.after));
        println!("  {name:<13} {before:<13} {after:<13} {during}");
    };
    let yes = |state: Option<bool>| maybe(state, |is| if is { "yes" } else { "no" }.to_owned());
    let heat = |heat: Option<_>| maybe(heat, |heat| format!("{heat:?}"));
    let bytes = |bytes: Option<u64>| maybe(bytes, size);
    let battery = |moment: &Moment| {
        maybe(moment.power, |power| {
            let source = if power.is_battery { "battery" } else { "mains" };
            let charge = power.charge.map(|percent| format!(" {percent} %"));
            source.to_owned() + &charge.unwrap_or_default()
        })
    };
    row(
        "Power",
        &battery,
        format!("on battery: {}", yes(conditions.was_on_battery)),
    );
    let low = yes(conditions.was_low_power_mode);
    row("Low power", &|moment| yes(moment.is_low_power_mode), low);
    row(
        "Heat",
        &|moment| heat(moment.heat),
        format!("at most {}", heat(conditions.hottest)),
    );
    let percent = |moment: &Moment| maybe(moment.free_percent, |free| format!("{free} %"));
    row("Free memory", &percent, String::new());
    row(
        "Available",
        &|moment| bytes(moment.available),
        String::new(),
    );
    row(
        "Swap",
        &|moment| bytes(moment.swap),
        format!("at most {}", bytes(conditions.most_swap)),
    );
    row(
        "Server needs",
        &|moment| bytes(moment.server_memory),
        String::new(),
    );
    println!(
        "  Warm before a question about the speed: {}",
        yes(conditions.started_warm)
    );
    println!(
        "  Another program used the model: {}",
        yes(conditions.had_other_request)
    );
    println!(
        "  A download was running: {}",
        yes(conditions.was_downloading)
    );
    let others = conditions.others.as_ref();
    println!(
        "  Other programs used of a core, at most: {}",
        maybe(others, |load| {
            let busiest = load.busiest.as_ref();
            let busiest = busiest.map(|one| format!(", {} {} %", one.name, one.percent));
            format!("{} %{}", load.percent, busiest.unwrap_or_default())
        })
    );
    match &report.doubts()[..] {
        [] => println!("  Nothing speaks against a comparison."),
        doubts => println!("  Hard to compare because of {doubts:?}"),
    }
}

fn show_speed(name: &str, speed: &Speed) {
    let number = |value: Option<f64>| value.map_or_else(|| "?".to_owned(), |v| format!("{v:.1}"));
    let prompt = speed
        .prompt_tokens
        .map_or_else(|| "?".to_owned(), |tokens| tokens.to_string());
    println!(
        "  {name:<13} {:>9.2} s {prompt:>10} {:>6} {:>8} {:>10} {:>6} {:>8}",
        speed.first_token_seconds.unwrap_or(f64::NAN),
        number(speed.prompt_per_second),
        format!("({})", number(speed.server_prompt_per_second)),
        speed.answer_tokens,
        number(speed.answer_per_second),
        format!("({})", number(speed.server_answer_per_second)),
    );
    let counted = if speed.is_counted_by_server {
        "by the server"
    } else {
        "from the pieces"
    };
    println!(
        "                {} tokens from the cache, answer in {} pieces, counted {counted}, thinking: {}",
        maybe(speed.cached_tokens, |tokens| tokens.to_string()),
        speed.pieces,
        if speed.has_thought { "yes" } else { "no" }
    );
}

/// A made-up model that gives the right answers, except for two
mod simulated {
    use llm_core::model::{Format, ModelFile, Source, Status};
    use serde_json::json;

    use super::fake_chat::{Dialect, FakeChat, Say, good_answer};
    use super::fake_launchd::{FakeLaunchd, Run};
    use super::fake_lm_studio::{FakeLmStudio, FakeModel};
    use super::*;

    pub fn test(is_lm_studio: bool, is_json: bool) -> Result<(), Box<dyn Error>> {
        println!("SIMULATED: no real model and no real server\n");
        let root = tempfile::tempdir()?;
        let paths = Paths::under(root.path());
        let (serve, agents) = (paths.llama_serve(), &paths.launch_agents);
        let launchd = FakeLaunchd::install(root.path(), &serve, agents, &paths.selected_file());
        let models = vec![FakeModel::new("maker/simulated", "mlx", "")];
        let studio = FakeLmStudio::install(root.path(), models);
        let llama = LlamaServer::new(
            paths.clone(),
            launchd.launchctl.clone(),
            launchd.port,
            llama_server::Timing::default(),
        );
        let lms = studio.lms.clone();
        let lm_studio = LmStudio::new(lms, studio.port, lm_studio::Timing::default());
        let memory = Memory::of_this_mac();
        let splash = Splash::new(
            paths.clone(),
            launchd.launchctl.clone(),
            super::fake_launchd::free_port(),
            splash::Timing::default(),
        );
        let ollama_port = studio.ollama_port;
        let control = Control::new(paths.clone(), llama, lm_studio, splash, ollama_port, memory);

        let dialect = if is_lm_studio {
            Dialect::LmStudio
        } else {
            Dialect::LlamaServer
        };
        let chat = FakeChat::new(move |question| {
            let messages = question["messages"].as_array().into_iter().flatten();
            let text = messages.last().map(|last| last["content"].to_string());
            let text = text.unwrap_or_default();
            let say = if text.contains("release notes") {
                Say::calls(&[(
                    "web_search",
                    json!({ "query": "llama.cpp", "max_results": "3" }),
                )])
            } else if text.contains("Nordwind") {
                Say::text("")
                    .thinking("Two notebooks and five pens. Or was it ")
                    .cut_off()
            } else {
                good_answer(question, true)
            };
            let say = Say {
                // As fast as 10,000 tokens per second, and 100 for the answer
                reads_for: Duration::from_millis((say.prompt_tokens - say.cached_tokens) / 10),
                pause: Duration::from_millis(10),
                ..say
            };
            say.script(dialect, true)
        });
        let entry = if is_lm_studio {
            let entry = Entry::for_lm_studio("maker/simulated", 65_536, &[]);
            studio.outside(|world| {
                world.talk = Some(chat.talk());
                world.thinking = Some(r#"["off","on"]"#);
                world.load("maker/simulated", &entry.model_name(), Some(65_536));
            });
            entry
        } else {
            let file = paths
                .lmstudio_models
                .join("maker/simulated/simulated-Q4_K_M.gguf");
            let entry = Entry::for_llama_cpp(&file, "simulated", 65_536, &[]);
            launchd.outside(|world| {
                world.aliases.insert(entry.key.clone(), entry.alias.clone());
                world.files.insert(entry.key.clone(), file);
                world.run = Run::Loads(0);
                world.talk = Some(chat.talk());
                world.llm_start(&entry.key);
            });
            entry
        };
        // Nothing here can make the Mac warm.
        let timing = Timing {
            cool: Duration::ZERO,
            cooling: Duration::ZERO,
            ..Timing::default()
        };
        super::test(&control, &entry, &model(&paths, &entry), timing, is_json)
    }

    fn model(paths: &Paths, entry: &Entry) -> Model {
        let (format, path, lms_key) = match &entry.runner {
            Runner::LlamaCpp { file } | Runner::Splash { file } => {
                (Format::Gguf, file.clone(), None)
            }
            Runner::LmStudio { lms_key } => {
                let file = paths
                    .lmstudio_models
                    .join(lms_key)
                    .join("model.safetensors");
                (Format::Mlx, file, Some(lms_key.clone()))
            }
        };
        let size_bytes = 5_000_000_000;
        Model {
            id: "lmstudio:maker/simulated".to_owned(),
            name: "Simulated model".to_owned(),
            source: Source::LmStudio,
            format,
            files: vec![ModelFile {
                path,
                size_bytes,
                also_used_by: Vec::new(),
            }],
            helpers: Vec::new(),
            shared: Vec::new(),
            size_bytes,
            quantization: Some("Q4_K_M".to_owned()),
            architecture: None,
            max_context: None,
            status: Status::Ready,
            lms_key,
            gguf: None,
            mlx: None,
        }
    }
}
