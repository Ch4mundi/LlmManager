//! Shows, starts and stops real models through the same code as the window, with llama-server and
//! with LM Studio:
//! `cargo run --release -p llm-core --example server [-- start <key or lms key> [context] | stop]`
//!
//! Without arguments it only looks. `start` loads a real model and replaces the one that the app or
//! `llm-start` has loaded. Before it unloads anything else, it asks like the window, and so does
//! `stop`. Without a terminal, the answer is no. Pressing the Return key while a model loads cancels
//! the start. `models.toml` is only read.

use std::error::Error;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{io, thread};

use llm_core::control::{Cancel, Control, Failure, Occupant, Outcome, Target};
use llm_core::llama_server::{self, LlamaServer};
use llm_core::lm_studio::{self, Instance, LmStudio};
use llm_core::overview::StartList;
use llm_core::paths::Paths;
use llm_core::registry::Entry;
use llm_core::splash::{self, Splash};
use llm_core::system::Memory;

const LAUNCHCTL: &str = "/bin/launchctl";
const LLAMA_PORT: u16 = 8080;
const LM_STUDIO_PORT: u16 = 1234;
const OLLAMA_PORT: u16 = 11434;
/// The context if none is given and `models.toml` has none
const DEFAULT_CONTEXT: u64 = 65_536;
/// Longer than the app itself expects a cancelled load to go on
const WATCH: Duration = Duration::from_secs(20);

fn main() -> Result<(), Box<dyn Error>> {
    let paths = Paths::real()?;
    let list = StartList::open(&paths)?;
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
    let control = Control::new(paths, llama, lm_studio, splash, OLLAMA_PORT, memory);

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let lines = lines();
    match arguments[..] {
        [] => {}
        ["start", name] => start(&control, &entry(&list, name, None), &lines),
        ["start", name, context] => {
            let entry = entry(&list, name, Some(context.parse()?));
            start(&control, &entry, &lines);
        }
        ["stop"] => stop(&control, &lines),
        _ => return Err("usage: server [start <key or lms key> [context] | stop]".into()),
    }
    show(&control, &list);
    Ok(())
}

/// An entry of `models.toml`, or a model of LM Studio without one
fn entry(list: &StartList, name: &str, context: Option<u64>) -> Entry {
    let mut entries = list.entries.iter().map(|configured| &configured.entry);
    match entries.find(|entry| entry.key == name) {
        Some(entry) => Entry {
            context: context.unwrap_or(entry.context),
            ..entry.clone()
        },
        None => list.lm_studio_entry(name, context.unwrap_or(DEFAULT_CONTEXT)),
    }
}

/// What is typed, line by line. The thread ends together with the program.
fn lines() -> Receiver<String> {
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in io::stdin().lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    lines
}

fn start(control: &Control, entry: &Entry, lines: &Receiver<String>) {
    println!("{entry:#?}\nModel name: {}\n", entry.model_name());
    let mut agreed = Vec::new();
    loop {
        let begin = Instant::now();
        let seconds = || begin.elapsed().as_secs_f32();
        let cancel = Cancel::default();
        let result = thread::scope(|scope| {
            let start = scope.spawn(|| {
                control.start(entry, &agreed, &cancel, &|phase| {
                    println!("{:>6.1} s  {phase:?}", seconds());
                })
            });
            while !start.is_finished() {
                // Not at the end of the input, so it also works without a terminal.
                if lines.try_recv().is_ok() && !cancel.is_cancelled() {
                    println!("{:>6.1} s  Cancel", seconds());
                    cancel.cancel();
                }
                thread::sleep(Duration::from_millis(20));
            }
            start.join()
        });
        let Ok(result) = result else {
            return println!("The start has panicked.");
        };
        print!("{:>6.1} s  ", seconds());
        match report(result) {
            Some(Outcome::Asks(occupants)) if is_yes(&occupants, lines) => agreed = occupants,
            Some(Outcome::Ready | Outcome::Asks(_)) => return,
            _ => return watch(control),
        }
    }
}

fn stop(control: &Control, lines: &Receiver<String>) {
    let status = control.status();
    let mut targets = Vec::new();
    if status.llama.is_ok_and(|status| status.pid.is_some()) {
        targets.push(Target::LlamaServer);
    }
    if let lm_studio::State::Running { loaded, .. } = status.others.lm_studio {
        targets.extend(loaded.into_iter().map(|instance| Target::LmStudio {
            instance,
            agreed: false,
        }));
    }
    for target in targets {
        println!("Stop {target:?}");
        let begin = Instant::now();
        let mut outcome = report(control.stop(&target));
        if let (Some(Outcome::Asks(occupants)), Target::LmStudio { instance, .. }) =
            (&outcome, target)
            && is_yes(occupants, lines)
        {
            let agreed = true;
            outcome = report(control.stop(&Target::LmStudio { instance, agreed }));
        }
        println!("{:>6.1} s  {outcome:?}", begin.elapsed().as_secs_f32());
    }
}

fn report(result: Result<Outcome, Failure>) -> Option<Outcome> {
    match result {
        Ok(outcome) => {
            println!("{outcome:?}");
            Some(outcome)
        }
        Err(failure) => {
            println!("Failed: {:?}\n{}", failure.reason, failure.log.join("\n"));
            None
        }
    }
}

fn is_yes(occupants: &[Occupant], lines: &Receiver<String>) -> bool {
    println!("\nThis is not from the app:");
    for occupant in occupants {
        println!("  {occupant:?}");
    }
    println!("End it (LM Studio, Splash) or go on in spite of it (all others)? Type y:");
    lines.recv().is_ok_and(|line| line.trim() == "y")
}

/// Does a load that was cancelled go on in LM Studio? `Control` would unload the model.
fn watch(control: &Control) {
    println!("Looking for a model that appears late ...");
    let begin = Instant::now();
    let mut before = None;
    while begin.elapsed() < WATCH {
        let now = Some(control.others().lm_studio);
        if now != before {
            let seconds = begin.elapsed().as_secs_f32();
            println!("{seconds:>6.1} s  {}", lm_studio_text(now.as_ref()));
            before = now;
        }
        thread::sleep(Duration::from_millis(300));
    }
}

fn show(control: &Control, list: &StartList) {
    let status = control.status();
    println!("\nllama-server (port {})", control.llama_port());
    match status.llama {
        Ok(status) => {
            let entries = list.entries.iter().map(|configured| &configured.entry);
            let entries: Vec<Entry> = entries.cloned().collect();
            println!("  State:    {:?}", status.state);
            println!("  PID:      {:?}", status.pid);
            println!("  Selected: {:?}", status.key);
            let entry = status.entry(&entries);
            println!("  Entry:    {:?}", entry.map(|entry| &entry.key));
        }
        Err(failure) => println!("  {:?}", failure.reason),
    }
    println!("LM Studio (port {})", control.lm_studio_port());
    println!("  {}", lm_studio_text(Some(&status.others.lm_studio)));
    println!("Ollama\n  {:?}", status.others.ollama);
}

fn lm_studio_text(state: Option<&lm_studio::State>) -> String {
    let Some(lm_studio::State::Running { loaded, keys }) = state else {
        return format!("{state:?}");
    };
    let mut text = format!("{} loaded, {} models known", loaded.len(), keys.len());
    let owner = |instance: &Instance| if instance.is_own() { "app" } else { "other" };
    for instance in loaded {
        text += &format!("\n  loaded by {}: {instance:?}", owner(instance));
    }
    text
}
