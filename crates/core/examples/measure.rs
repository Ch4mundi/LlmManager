//! Compares the memory estimates with what a running model really needs. Loads nothing:
//! `cargo run --release -p llm-core --example measure [-- watch <seconds> | prompt <tokens>]`
//!
//! Without arguments it prints one look at the memory. `watch` prints a line every second, for a
//! start or stop in the window next to it. `prompt` sends one prompt of this length to the
//! llama-server that is running, and shows the memory before, during and after it.

use std::error::Error;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use llm_core::control::Control;
use llm_core::i18n::Language;
use llm_core::llama_server::{self, LlamaServer, State};
use llm_core::lm_studio::{self, LmStudio};
use llm_core::measure;
use llm_core::memory::Estimate;
use llm_core::overview::{Overview, StartList, judge};
use llm_core::paths::Paths;
use llm_core::registry::Entry;
use llm_core::splash::{self, Splash};
use llm_core::system::{Memory, Sample, lm_studio_processes, process_memory};

const LAUNCHCTL: &str = "/bin/launchctl";
const LLAMA_PORT: u16 = 8080;
const LM_STUDIO_PORT: u16 = 1234;
const OLLAMA_PORT: u16 = 11434;
/// The answer to `prompt`, long enough for a steady speed
const ANSWER: usize = 64;
/// Smaller processes of LM Studio only draw its window.
const LARGE_PROCESS: u64 = 500_000_000;

fn main() -> Result<(), Box<dyn Error>> {
    let paths = Paths::real()?;
    let llama = LlamaServer::new(
        paths.clone(),
        PathBuf::from(LAUNCHCTL),
        LLAMA_PORT,
        llama_server::Timing::default(),
    );
    let lm_studio = LmStudio::new(paths.lms(), LM_STUDIO_PORT, lm_studio::Timing::default());
    let memory = Memory::of_this_mac();
    let splash = Splash::new(
        paths.clone(),
        PathBuf::from(LAUNCHCTL),
        splash::PORT,
        splash::Timing::default(),
    );
    let control = Control::new(paths, llama, lm_studio, splash, OLLAMA_PORT, memory);

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        [] => look(&control)?,
        ["watch", seconds] => watch(&control, Duration::from_secs(seconds.parse()?)),
        ["prompt", tokens] => prompt(&control, tokens.parse()?)?,
        _ => return Err("usage: measure [watch <seconds> | prompt <tokens>]".into()),
    }
    Ok(())
}

fn gb(bytes: u64) -> String {
    Language::English.size(bytes)
}

fn maybe<T>(value: Option<T>, text: impl Fn(T) -> String) -> String {
    value.map_or_else(|| "unknown".to_owned(), text)
}

fn pid(control: &Control) -> Option<u32> {
    control.llama_status().ok()?.pid
}

fn look(control: &Control) -> Result<(), Box<dyn Error>> {
    let sample = control.memory().sample();
    println!("Memory of this Mac    {}", maybe(sample.ram, gb));
    println!(
        "Free                  {}",
        maybe(sample.free_percent, |free| format!("{free} %"))
    );
    println!(
        "Pressure              {}",
        maybe(sample.pressure, |p| format!("{p:?}"))
    );
    let swap = |swap: llm_core::system::Swap| format!("{} of {}", gb(swap.used), gb(swap.total));
    println!("Swap                  {}", maybe(sample.swap, swap));
    if let Some(usage) = sample.usage {
        println!("Used                  {}", gb(usage.used()));
        println!("  apps                {}", gb(usage.apps));
        println!("  wired               {}", gb(usage.wired));
        println!("  compressed          {}", gb(usage.compressed));
        println!("Not used              {}", gb(usage.free + usage.cached));
        println!("Available for a model {}", gb(usage.available()));
    }

    let status = control.status();
    let list = StartList::open(control.paths())?;
    let entries: Vec<Entry> = list.entries.iter().map(|c| c.entry.clone()).collect();
    println!("\nllama-server");
    match &status.llama {
        Ok(llama) => {
            println!("  {:?}", llama.state);
            if let Some(memory) = llama.pid.and_then(process_memory) {
                println!("  Without the weights {}", gb(memory.footprint));
                println!("  In memory now       {}", gb(memory.resident));
            }
            if llama.pid.is_some() {
                show_estimate(control, &list, llama.entry(&entries));
            }
        }
        Err(failure) => println!("  {failure}"),
    }

    println!("LM Studio");
    if let lm_studio::State::Running { loaded, .. } = &status.others.lm_studio {
        for instance in loaded {
            let size = maybe(instance.size_bytes, gb);
            println!(
                "  {:?} with {:?} tokens, file {size}",
                instance.name(),
                instance.context
            );
            let is_it = |entry: &&Entry| instance.identifier.as_ref() == Some(&entry.model_name());
            show_estimate(control, &list, entries.iter().find(is_it));
        }
    }
    let processes = lm_studio_processes();
    let large: Vec<_> = processes
        .iter()
        .filter(|(_, m)| m.footprint >= LARGE_PROCESS)
        .collect();
    for (pid, memory) in &large {
        println!(
            "  Process {pid}: {}, in memory {}",
            gb(memory.footprint),
            gb(memory.resident)
        );
    }
    if large.is_empty() {
        println!(
            "  {} processes, none of them holds a model",
            processes.len()
        );
    }
    Ok(())
}

/// Reads the headers of all models, so only once.
fn show_estimate(control: &Control, list: &StartList, entry: Option<&Entry>) {
    let Some(entry) = entry else {
        return println!("  Not in models.toml, so without an estimate");
    };
    let overview = Overview::read(control.paths());
    let model = overview
        .scan
        .models
        .iter()
        .find(|model| entry.starts(model));
    let Some(model) = model else {
        return println!("  {}: model not found", entry.key);
    };
    let configured = list.entry_or_main(model, Some(&entry.key));
    let judgement = judge(model, configured, entry.context, overview.limit());
    let text = |estimate: Estimate| Language::English.estimate(estimate);
    println!("  Estimate for {} with {} tokens", entry.key, entry.context);
    println!("    weights           {}", text(judgement.weights));
    println!("    cache             {}", text(judgement.cache));
    println!("    working space     {}", text(judgement.working_space));
    println!("    need              {}", text(judgement.need));
}

const HEAD: &str = "  time   free  pressure   swap     apps    wired  compr.   unused   server";

fn line(begin: Instant, sample: Sample, pid: Option<u32>) -> String {
    let number = |bytes: u64| format!("{:>7.2}", bytes as f64 / 1e9);
    let or_dash = |value: Option<u64>| value.map_or_else(|| format!("{:>7}", "-"), number);
    let usage = sample.usage;
    format!(
        "{:>5.1}s {:>4} % {:>9} {}  {}  {} {}  {}  {}",
        begin.elapsed().as_secs_f32(),
        maybe(sample.free_percent, |free| free.to_string()),
        maybe(sample.pressure, |pressure| format!("{pressure:?}")),
        or_dash(sample.swap.map(|swap| swap.used)),
        or_dash(usage.map(|usage| usage.apps)),
        or_dash(usage.map(|usage| usage.wired)),
        or_dash(usage.map(|usage| usage.compressed)),
        or_dash(usage.map(|usage| usage.free + usage.cached)),
        or_dash(pid.and_then(process_memory).map(|memory| memory.footprint)),
    )
}

fn watch(control: &Control, duration: Duration) {
    println!("All sizes in GB\n{HEAD}");
    let begin = Instant::now();
    loop {
        // Only llama-server is asked: LM Studio writes a line into its log for every question.
        println!("{}", line(begin, control.memory().sample(), pid(control)));
        let next = Duration::from_secs(begin.elapsed().as_secs() + 1);
        if next > duration {
            return;
        }
        thread::sleep(next.saturating_sub(begin.elapsed()));
    }
}

fn prompt(control: &Control, tokens: usize) -> Result<(), Box<dyn Error>> {
    let status = control.llama_status()?;
    let State::Ready { alias } = &status.state else {
        return Err("no model is ready in llama-server; start one in the window first".into());
    };
    println!("{tokens} tokens for {alias}, answer with {ANSWER} tokens. All sizes in GB\n{HEAD}");
    let begin = Instant::now();
    let show = |what: &str| {
        println!(
            "{}  {what}",
            line(begin, control.memory().sample(), status.pid)
        );
    };
    show("before");
    let speed = thread::scope(|scope| {
        let port = control.llama_port();
        let work = scope.spawn(move || measure::prompt(port, tokens, ANSWER));
        let mut next = Duration::from_secs(1);
        while !work.is_finished() {
            if begin.elapsed() >= next {
                show("");
                next += Duration::from_secs(1);
            }
            thread::sleep(Duration::from_millis(20));
        }
        work.join()
    });
    let speed = speed.map_err(|_| "the measurement has panicked")??;
    show("after");
    thread::sleep(Duration::from_secs(2));
    show("2 s later");
    println!(
        "Prompt: {} tokens, {:.1} per second\nAnswer: {} tokens, {:.1} per second",
        speed.prompt_tokens, speed.prompt_per_second, speed.answer_tokens, speed.answer_per_second
    );
    Ok(())
}
