//! Shows, starts and stops the real llama-server through the same code as the window:
//! `cargo run --release -p llm-core --example server [-- start <key> | stop]`
//!
//! Without arguments it only looks. `start` loads a real model and replaces the running one.
//! Pressing the Return key while it loads cancels the start.

use std::error::Error;
use std::path::PathBuf;
use std::time::Instant;
use std::{io, thread};

use llm_core::llama_server::{Cancel, LlamaServer, Timing};
use llm_core::paths::Paths;
use llm_core::registry::Registry;

const LAUNCHCTL: &str = "/bin/launchctl";
const PORT: u16 = 8080;

fn main() -> Result<(), Box<dyn Error>> {
    let paths = Paths::real()?;
    let registry = Registry::load(&paths)?.unwrap_or_default();
    let server = LlamaServer::new(paths, PathBuf::from(LAUNCHCTL), PORT, Timing::default());
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();

    let begin = Instant::now();
    match arguments[..] {
        [] => {}
        ["start", key] => {
            let entry = registry.get(key).ok_or("no such key in models.toml")?;
            let cancel = Cancel::default();
            let on_return = cancel.clone();
            // Ends together with the program.
            thread::spawn(move || {
                if io::stdin()
                    .read_line(&mut String::new())
                    .is_ok_and(|bytes| bytes > 0)
                {
                    on_return.cancel();
                }
            });
            let result = server.start(entry, &cancel, &|phase| {
                println!("{:>6.1} s  {phase:?}", begin.elapsed().as_secs_f32());
            });
            match result {
                Ok(outcome) => println!("{:>6.1} s  {outcome:?}", begin.elapsed().as_secs_f32()),
                Err(failure) => {
                    println!("Failed: {:?}", failure.reason);
                    println!("{}", failure.log.join("\n"));
                }
            }
        }
        ["stop"] => {
            server.stop()?;
            println!("{:>6.1} s  Stopped", begin.elapsed().as_secs_f32());
        }
        _ => return Err("usage: server [start <key> | stop]".into()),
    }

    let status = server.status()?;
    println!("State:    {:?}", status.state);
    println!("PID:      {:?}", status.pid);
    println!("Selected: {:?}", status.key);
    let entry = status.entry(&registry.entries);
    println!("Entry:    {:?}", entry.map(|entry| &entry.key));
    Ok(())
}
