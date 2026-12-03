use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueHint};
use clap_complete::Shell;

#[derive(Parser)]
#[command(
    version,
    about = "Compile the zsh startup config into one bundle",
    max_term_width = 100
)]
pub(crate) struct Cli {
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    #[arg(long, global = true, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub config: Option<PathBuf>,

    #[arg(long)]
    pub json: bool,

    #[arg(long, value_name = "SHELL", exclusive = true)]
    pub completions: Option<Shell>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    Where {
        #[arg(required = true)]
        names: Vec<String>,
    },
    Verify {
        #[arg(short, long)]
        verbose: bool,

        #[arg(short, long)]
        direct: bool,

        #[arg(long, conflicts_with = "verbose")]
        json: bool,
    },
}
