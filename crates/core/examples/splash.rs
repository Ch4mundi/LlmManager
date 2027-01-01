//! Shows, starts and stops Splash through the same code as the app will:
//! `cargo run --release -p llm-core --example splash [-- start <key or GGUF file> [context] [flags …] | stop]`
//!
//! Without arguments it only looks. `start` loads a real model. It refuses if another program has one
//! loaded, and it never stops anything but its own Splash. Pressing the Return key while the model
//! loads cancels the start. `models.toml` is only read: a file without an entry gets one that is not
//! saved.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{io, thread};

use llm_core::control::{Cancel, Control, Failure, Occupant, Outcome};
use llm_core::llama_server::{self, LlamaServer};
use llm_core::lm_studio::{self, LmStudio};
use llm_core::overview::StartList;
use llm_core::paths::Paths;
use llm_core::registry::{Entry, Runner};
use llm_core::splash::{self, Splash};
use llm_core::system::{Memory, Sample};

const LAUNCHCTL: &str = "/bin/launchctl";
const LLAMA_PORT: u16 = 8080;
const LM_STUDIO_PORT: u16 = 1234;
const OLLAMA_PORT: u16 = 11434;
const DEFAULT_CONTEXT: u64 = 65_536;

fn main() -> Result<(), Box<dyn Error>> {
    let paths = Paths::real()?;
    let launchctl = PathBuf::from(LAUNCHCTL);
    let timing = splash::Timing::default();
    let splash = Splash::new(paths.clone(), launchctl, splash::PORT, timing);

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        [] => {}
        ["start", name, ref rest @ ..] => {
            let (context, flags) = match rest {
                [context, flags @ ..] if !context.starts_with('-') => (context.parse()?, flags),
                flags => (DEFAULT_CONTEXT, flags),
            };
            let entry = Entry {
                context,
                extra_flags: flags.iter().map(|&flag| flag.to_owned()).collect(),
                ..entry(&paths, name)?
            };
            if let Some(other) = other_model(&paths) {
                return Err(format!("another model is loaded: {other}").into());
            }
            start(&splash, &entry);
        }
        ["stop"] => {
            let begin = Instant::now();
            match splash.stop() {
                Ok(()) => println!("{:>6.1} s  Stopped", begin.elapsed().as_secs_f32()),
                Err(failure) => report(&failure),
            }
        }
        _ => return Err("usage: splash [start <key or file> [context] [flags …] | stop]".into()),
    }
    show(&splash);
    Ok(())
}

/// The model file of an entry in `models.toml`, whatever program it is for, or a file without one
fn entry(paths: &Paths, name: &str) -> Result<Entry, Box<dyn Error>> {
    let list = StartList::open(paths)?;
    let mut entries = list.entries.iter().map(|configured| &configured.entry);
    let known = entries.find(|entry| entry.key == name);
    let file = match known {
        Some(entry) => entry.runner.file().ok_or("the entry has no model file")?,
        None => Path::new(name),
    };
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let name = known.map_or(&*stem, |entry| &entry.key);
    Ok(Entry {
        runner: Runner::Splash {
            file: file.to_owned(),
        },
        ..Entry::for_llama_cpp(file, name, DEFAULT_CONTEXT, &[])
    })
}

/// Two large models at once do not fit.
fn other_model(paths: &Paths) -> Option<String> {
    let timing = llama_server::Timing::default();
    let llama = LlamaServer::new(paths.clone(), LAUNCHCTL.into(), LLAMA_PORT, timing);
    let lm_studio = LmStudio::new(paths.lms(), LM_STUDIO_PORT, lm_studio::Timing::default());
    let memory = Memory::of_this_mac();
    let status = Control::new(paths.clone(), llama, lm_studio, OLLAMA_PORT, memory).status();
    if let Ok(llama) = &status.llama
        && llama.state != llama_server::State::Stopped
    {
        return Some(format!("llama-server: {:?}", llama.state));
    }
    if let lm_studio::State::Running { loaded, .. } = &status.others.lm_studio
        && let Some(instance) = loaded.first()
    {
        return Some(format!("LM Studio: {instance:?}"));
    }
    let occupants: Vec<Occupant> = status.occupants(false);
    occupants.first().map(|occupant| format!("{occupant:?}"))
}

fn start(splash: &Splash, entry: &Entry) {
    println!("{entry:#?}\n");
    let begin = Instant::now();
    let seconds = || begin.elapsed().as_secs_f32();
    let cancel = Cancel::default();
    let for_input = cancel.clone();
    // Ends together with the program.
    thread::spawn(move || {
        // Not at the end of the input, so it also works without a terminal.
        if io::stdin()
            .read_line(&mut String::new())
            .is_ok_and(|n| n > 0)
        {
            for_input.cancel();
        }
    });
    let result = splash.start(entry, &cancel, &|phase| {
        println!("{:>6.1} s  {phase:?}", seconds());
    });
    match result {
        Ok(Outcome::Ready) => println!("{:>6.1} s  Ready", seconds()),
        Ok(outcome) => println!("{:>6.1} s  {outcome:?}", seconds()),
        Err(failure) => report(&failure),
    }
}

fn report(failure: &Failure) {
    println!("Failed: {failure}\n{}", failure.log.join("\n"));
}

fn show(splash: &Splash) {
    println!("\nSplash (port {})", splash.port());
    match splash.status() {
        Ok(status) => {
            println!("  State:  {:?}", status.state);
            println!("  PID:    {:?}", status.pid);
            println!("  Model:  {:?}", status.model);
            for other in status.others {
                println!("  Somebody else has started {other}");
            }
        }
        Err(failure) => println!("  {failure}"),
    }
    // macOS needs a moment until the memory of a process that has just ended counts as free.
    thread::sleep(Duration::from_millis(500));
    let sample = Sample::read();
    let gb = |bytes: u64| bytes as f64 / 1e9;
    if let (Some(usage), Some(swap)) = (sample.usage, sample.swap) {
        println!(
            "Memory\n  {:.1} GB wired, {:.1} GB free, {:.1} GB for files, {swap:?}",
            gb(usage.wired),
            gb(usage.free),
            gb(usage.cached)
        );
    }
}
