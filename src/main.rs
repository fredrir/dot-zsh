#![forbid(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand, ValueHint};
use clap_complete::Shell;
use dot_zsh::verify::{self, Verified, compare};
use dot_zsh::{Options, build, default_root, origins};
use serde::Serialize;
use similar::TextDiff;

const PROGRAM: &str = "dot-zsh";

/// Characters of each value `verify` shows.
const EXCERPT: usize = 60;

#[derive(Parser)]
#[command(
    version,
    about = "Compile the zsh startup config into one bundle",
    max_term_width = 100
)]
struct Cli {
    /// Show whether the bundle would change without writing it
    #[arg(short = 'n', long)]
    dry_run: bool,

    /// Root holding config/zsh/build.toml [default: $DOTFILES, then ~/dotfiles]
    #[arg(long, global = true, value_hint = ValueHint::DirPath)]
    root: Option<PathBuf>,

    /// Print the results as JSON
    #[arg(long)]
    json: bool,

    /// Print shell completions
    #[arg(long, value_name = "SHELL", exclusive = true)]
    completions: Option<Shell>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Print where bundled shell functions were defined
    Where {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Compare a shell started from the bundle with one started from the sources
    Verify {
        /// Show differing values in full
        #[arg(short, long)]
        verbose: bool,

        /// Source the bundle in place of ~/.zshrc
        #[arg(short, long)]
        direct: bool,

        /// Print the results as JSON
        #[arg(long, conflicts_with = "verbose")]
        json: bool,
    },
}

#[derive(Serialize)]
struct Report<'a> {
    stale: &'a [PathBuf],
    differences: Vec<Entry<'a>>,
}

#[derive(Serialize)]
struct Entry<'a> {
    #[serde(flatten)]
    difference: &'a compare::Difference,
    excerpt: Excerpt,
}

#[derive(Serialize)]
struct Excerpt {
    bundle: String,
    sources: String,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(shell) = cli.completions {
        clap_complete::generate(shell, &mut Cli::command(), PROGRAM, &mut io::stdout());
        return ExitCode::SUCCESS;
    }
    run(cli).unwrap_or_else(|message| {
        eprintln!("{PROGRAM}: {message}");
        ExitCode::FAILURE
    })
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    let root = cli
        .root
        .or_else(default_root)
        .ok_or("dotfiles root not found")?;
    match cli.command {
        Some(Command::Where { names }) => return locate(&root, &names),
        Some(Command::Verify {
            verbose,
            direct,
            json,
        }) => return check(&root, verbose, direct, json),
        None => {}
    }
    let built = build(&Options {
        root,
        dry_run: cli.dry_run,
    })?;
    if cli.json {
        println!("{}", json(&built)?);
        return Ok(ExitCode::SUCCESS);
    }
    for target in built {
        let status = match (target.changed, cli.dry_run) {
            (false, _) => "current",
            (true, true) => "would update",
            (true, false) => "updated",
        };
        let system = match target.system {
            Some(true) => "  system compiled",
            Some(false) => "  system left to zsh",
            None => "",
        };
        println!(
            "{}  {}  {status}  {} inlined  {} folded  {} deferred{system}",
            target.name,
            target.path.display(),
            target.inlined,
            target.folded,
            target.deferred
        );
        for dump in &target.refreshed {
            println!("{}  completion dump refreshed", dump.display());
        }
        for note in target.warnings.iter().chain(&target.skipped) {
            eprintln!("{PROGRAM}: {note}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn json(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| format!("json: {error}"))
}

fn locate(root: &Path, names: &[String]) -> Result<ExitCode, String> {
    let origins = origins(root)?;
    let mut code = ExitCode::SUCCESS;
    for name in names {
        match origins.get(name) {
            Some(location) => println!("{name}  {location}"),
            None => {
                eprintln!("{PROGRAM}: {name}: not a bundled function");
                code = ExitCode::FAILURE;
            }
        }
    }
    Ok(code)
}

fn check(root: &Path, verbose: bool, direct: bool, as_json: bool) -> Result<ExitCode, String> {
    let verified = verify::verify(root, direct)?;
    if as_json {
        println!("{}", json(&report(&verified))?);
        return Ok(if verified.differences.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    for bundle in &verified.stale {
        eprintln!("{PROGRAM}: {}: stale", bundle.display());
    }
    if verified.differences.is_empty() {
        println!("bundle matches sources");
        return Ok(ExitCode::SUCCESS);
    }
    let mut table = None;
    for difference in &verified.differences {
        if table != Some(&difference.table) {
            println!("{}", difference.table);
            table = Some(&difference.table);
        }
        if verbose {
            println!("  {}", difference.name);
            print_full(difference);
        } else {
            let (bundle, sources) = difference.excerpt(EXCERPT);
            println!(
                "  {}  bundle: {bundle}  sources: {sources}",
                difference.name
            );
        }
    }
    Ok(ExitCode::FAILURE)
}

fn report(verified: &Verified) -> Report<'_> {
    Report {
        stale: &verified.stale,
        differences: verified
            .differences
            .iter()
            .map(|difference| {
                let (bundle, sources) = difference.excerpt(EXCERPT);
                Entry {
                    difference,
                    excerpt: Excerpt { bundle, sources },
                }
            })
            .collect(),
    }
}

fn print_full(difference: &compare::Difference) {
    match (&difference.bundle, &difference.sources) {
        (Some(bundle), Some(sources)) if bundle.contains('\n') || sources.contains('\n') => {
            let diff = TextDiff::from_lines(bundle, sources);
            for line in diff
                .unified_diff()
                .header("bundle", "sources")
                .to_string()
                .lines()
            {
                println!("    {}", compare::visible(line));
            }
        }
        (bundle, sources) => {
            let full = |value: &Option<String>| {
                value
                    .as_deref()
                    .map_or("(none)".to_string(), compare::visible)
            };
            println!("    bundle: {}", full(bundle));
            println!("    sources: {}", full(sources));
        }
    }
}
