//! `cargo xtask ci` - the single definition of green.
//!
//! Run from the repository root. Each step is the same command a developer would run
//! by hand; this exists so "it passes" means exactly one thing, locally and in CI, and
//! so nobody has to remember the flag list.

use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("ci") => ci(),
        Some(other) => {
            eprintln!("unknown task: {other}");
            usage();
            ExitCode::FAILURE
        }
        None => {
            usage();
            ExitCode::FAILURE
        }
    }
}

fn usage() {
    eprintln!(
        "usage: cargo xtask <task>

tasks:
  ci    format check, clippy with warnings denied, and the test suite"
    );
}

fn ci() -> ExitCode {
    // Order matters for the message: formatting is instant, so a broken format fails
    // before the slower steps spend a minute compiling.
    let steps: [(&str, &[&str]); 3] = [
        ("format", &["fmt", "--all", "--check"]),
        (
            "clippy",
            &[
                "clippy",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        ),
        ("test", &["test", "--workspace"]),
    ];

    for (name, args) in steps {
        println!("==> cargo {}", args.join(" "));
        match Command::new(env!("CARGO")).args(args).status() {
            Ok(status) if status.success() => {}
            Ok(status) => {
                eprintln!("\nFAILED: {name} (exit {})", status.code().unwrap_or(-1));
                return ExitCode::FAILURE;
            }
            Err(e) => {
                eprintln!("\ncould not run cargo for {name}: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    println!("\nall checks passed");
    ExitCode::SUCCESS
}
