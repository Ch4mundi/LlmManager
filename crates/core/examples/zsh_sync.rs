//! Compares the model list of the app with `llm-models.zsh`, the list of the terminal commands:
//! `cargo run --release -p llm-core --example zsh_sync`
//!
//! Without an argument, it only reads. `-- write` replaces `llm-models.zsh` by the list of the app.
//! It asks first, unless there is `--yes`, and leaves a backup next to the file.

use std::error::Error;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use llm_core::paths::Paths;
use llm_core::zsh_sync::{self, Difference, Look, State};

fn main() -> Result<ExitCode, Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let (is_write, is_agreed) = match arguments[..] {
        [] => (false, false),
        ["write"] => (true, false),
        ["write", "--yes"] => (true, true),
        _ => {
            eprintln!("usage: zsh_sync [write [--yes]]");
            return Ok(ExitCode::from(2));
        }
    };

    let paths = Paths::real()?;
    let look = zsh_sync::look(&paths)?;
    print(&look);
    if !is_write {
        return Ok(ExitCode::SUCCESS);
    }
    if look.state == State::Same {
        println!("\nNothing to do.");
        return Ok(ExitCode::SUCCESS);
    }
    let list = paths.zsh_list();
    if !is_agreed && !agrees(&paths.short(&list))? {
        println!("Nothing was changed.");
        return Ok(ExitCode::FAILURE);
    }
    let backup = zsh_sync::write(&paths, &look)?;
    println!("\nWritten: {}", list.display());
    match backup {
        Some(backup) => println!("Backup:  {}", backup.display()),
        None => println!("Backup:  not needed, the former content was from the app or missing"),
    }
    println!("Now:     {}", zsh_sync::look(&paths)?);
    Ok(ExitCode::SUCCESS)
}

fn print(look: &Look) {
    println!("llm-models.zsh: {look}");
    if let State::Unreadable(reason) = &look.state {
        println!("  {reason}");
    }
    for difference in &look.differences {
        match difference {
            Difference::OnlyInApp(key) => println!("  {key}: only in the app"),
            Difference::OnlyInTerminal(key) => println!("  {key}: only in llm-models.zsh"),
            Difference::Value {
                key,
                field,
                app,
                terminal,
            } => println!("  {key}, {field:?}\n    app:      {app}\n    terminal: {terminal}"),
            Difference::Order { app, terminal } => {
                println!("  Order\n    app:      {app:?}\n    terminal: {terminal:?}");
            }
            Difference::Default { app, terminal } => {
                println!("  Default\n    app:      {app:?}\n    terminal: {terminal:?}");
            }
            Difference::Notice(notice) => println!("  {notice:?}"),
        }
    }
    if !look.lost.is_empty() {
        println!("Lines that a new file would not have (the backup keeps them):");
        for line in &look.lost {
            println!("  {line}");
        }
    }
}

/// Only a person at a terminal can say yes, not a pipe.
fn agrees(list: &str) -> io::Result<bool> {
    if !io::stdin().is_terminal() {
        eprintln!("There is no terminal to ask in. Use --yes if the user has agreed.");
        return Ok(false);
    }
    print!("\nReplace {list} by the list of the app? Type \"ja\" or \"yes\": ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "ja" | "yes"))
}
