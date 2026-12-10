//! Project tasks: `cargo xtask <task>`.

mod budget;
mod dist;
mod layers;
mod metadata;
mod notices;

use std::process::ExitCode;

const HELP: &str = "usage: cargo xtask <task> [options]

tasks:
  budget [--build] [--exe PATH] [--runs N]
                 size, startup, idle memory and idle CPU of the release build
  dist [--no-build] [--key FILE]
                 the setup, the zip and SHA256SUMS in dist/; with the update key,
                 the setup's .sig for updates
  layers         check which crates may depend on which
  notices [--check]
                 write THIRD-PARTY-NOTICES.txt, or check that it is current
  update-key FILE
                 make the update signing key: the private key to FILE, outside the
                 repository; the public key is printed
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (task, rest) = match args.split_first() {
        Some((task, rest)) => (task.as_str(), rest),
        None => {
            eprint!("{HELP}");
            return ExitCode::from(2);
        }
    };
    let result = match task {
        "budget" => budget::run(rest),
        "dist" => dist::run(rest),
        "update-key" => dist::update_key(rest),
        "layers" => layers::run(rest),
        "notices" => notices::run(rest),
        "-h" | "--help" | "help" => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        other => Err(Failure::Usage(format!("unknown task `{other}`"))),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(message)) => {
            eprintln!("error: {message}\n\n{HELP}");
            ExitCode::from(2)
        }
        Err(Failure::Check(message)) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
        Err(Failure::Broken(message)) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}

/// Why a task did not pass.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The command line is wrong.
    Usage(String),
    /// The task ran and found a problem: a limit exceeded, a rule broken, a stale file.
    Check(String),
    /// The task could not run.
    Broken(String),
}

/// The app binary's package, also the name of its executable.
pub(crate) const APP: &str = "litebrisk-battery";

/// The workspace root: the parent of the `xtask` directory.
pub(crate) fn root() -> std::path::PathBuf {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir.parent().unwrap_or(manifest_dir).to_path_buf()
}
