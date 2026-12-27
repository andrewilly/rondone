//! Rondone — the smallest, fastest cross-platform web browser shell.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
#[cfg(target_os = "macos")]
mod apple_events;
mod chrome;
mod cli;
mod console;
mod icon;
mod navigation;
mod secrets;
mod shortcuts;
mod smoke;
mod user_agent;

use std::process::ExitCode;

fn main() -> ExitCode {
    // GUI-subsystem release builds on Windows have no console: attach to the
    // parent one (or NUL) before anything is printed.
    console::ensure_stdio();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match cli::parse(args) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("rondone: {err}\n");
            eprint!("{}", cli::usage());
            return ExitCode::from(2);
        }
    };

    if cli.help {
        print!("{}", cli::usage());
        return ExitCode::SUCCESS;
    }
    if cli.version {
        println!("rondone {}", cli::VERSION);
        return ExitCode::SUCCESS;
    }

    ExitCode::from(app::run(&cli))
}
