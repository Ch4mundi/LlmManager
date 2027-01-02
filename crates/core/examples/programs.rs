//! Shows which programs the window would offer to close, or closes one of them through the same code:
//! `cargo run -p llm-core --example programs [-- close <name>]`
//!
//! `*` stands for the ones that are chosen at first. Models that are loaded keep their program out of
//! the list.

use std::error::Error;
use std::path::PathBuf;

use llm_core::control::Control;
use llm_core::i18n::Language;
use llm_core::llama_server::{self, LlamaServer};
use llm_core::lm_studio::{self, LmStudio};
use llm_core::open_programs::{Keep, OpenPrograms};
use llm_core::paths::Paths;
use llm_core::splash::{self, Splash};
use llm_core::system::Memory;

const LAUNCHCTL: &str = "/bin/launchctl";
const LLAMA_PORT: u16 = 8080;
const LM_STUDIO_PORT: u16 = 1234;
const OLLAMA_PORT: u16 = 11434;

fn main() -> Result<(), Box<dyn Error>> {
    let paths = Paths::real()?;
    let launchctl = PathBuf::from(LAUNCHCTL);
    let timing = llama_server::Timing::default();
    let llama = LlamaServer::new(paths.clone(), launchctl.clone(), LLAMA_PORT, timing);
    let lm_studio = LmStudio::new(paths.lms(), LM_STUDIO_PORT, lm_studio::Timing::default());
    let splash = Splash::new(
        paths.clone(),
        launchctl,
        splash::PORT,
        splash::Timing::default(),
    );
    let memory = Memory::of_this_mac();
    let control = Control::new(paths.clone(), llama, lm_studio, splash, OLLAMA_PORT, memory);

    let programs = OpenPrograms::of_this_mac();
    let keep = Keep::new(&control.status(), false);
    let mut list = programs.list(&keep);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let [command, name] = &arguments[..]
        && command == "close"
    {
        list.retain(|program| program.name == *name);
        let waiting = |names: Vec<String>| println!("waiting for {names:?}");
        let closed = programs.close(&list, &keep, control.memory(), &waiting);
        println!("{closed:?}");
        return Ok(());
    }
    for program in list {
        let mark = if program.is_proposed { '*' } else { ' ' };
        let size = Language::English.size(program.footprint);
        let path = program.path.map(|path| paths.short(&path));
        println!(
            "{mark} {size:>8}  {}  {}",
            program.name,
            path.unwrap_or_default()
        );
    }
    Ok(())
}
