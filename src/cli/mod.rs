mod args;
mod render;

use std::io;
use std::process::ExitCode;

use clap::{CommandFactory, Parser};
use dot_zsh::diag::Result;
use dot_zsh::verify;
use dot_zsh::{Options, build, origins};

use args::{Cli, Command};

const PROGRAM: &str = "dot-zsh";

pub(crate) fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(shell) = cli.completions {
        clap_complete::generate(shell, &mut Cli::command(), PROGRAM, &mut io::stdout());
        return ExitCode::SUCCESS;
    }
    run(cli).unwrap_or_else(|error| {
        render::message(&error);
        ExitCode::FAILURE
    })
}

fn run(cli: Cli) -> Result<ExitCode> {
    let config = cli.config;
    match cli.command {
        Some(Command::Where { names }) => {
            Ok(render::locations(&origins(config.as_deref())?, &names))
        }
        Some(Command::Verify {
            verbose,
            direct,
            json,
        }) => render::verified(&verify::verify(config.as_deref(), direct)?, verbose, json),
        None => {
            let built = build(&Options {
                config,
                dry_run: cli.dry_run,
            })?;
            render::built(&built, cli.dry_run, cli.json)
        }
    }
}
