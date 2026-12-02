mod args;
mod render;

use std::io;
use std::process::ExitCode;

use clap::{CommandFactory, Parser};
use dot_zsh::diag::{Error, Result};
use dot_zsh::verify;
use dot_zsh::{Options, build, default_root, origins};

use args::{Cli, Command};

const PROGRAM: &str = "dot-zsh";

pub(crate) fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(shell) = cli.completions {
        clap_complete::generate(shell, &mut Cli::command(), PROGRAM, &mut io::stdout());
        return ExitCode::SUCCESS;
    }
    run(cli).unwrap_or_else(|error| {
        eprintln!("{PROGRAM}: {error}");
        ExitCode::FAILURE
    })
}

fn run(cli: Cli) -> Result<ExitCode> {
    let root = cli.root.or_else(default_root).ok_or(Error::NoRoot)?;
    match cli.command {
        Some(Command::Where { names }) => Ok(render::locations(&origins(&root)?, &names)),
        Some(Command::Verify {
            verbose,
            direct,
            json,
        }) => render::verified(&verify::verify(&root, direct)?, verbose, json),
        None => {
            let built = build(&Options {
                root,
                dry_run: cli.dry_run,
            })?;
            render::built(&built, cli.dry_run, cli.json)
        }
    }
}
