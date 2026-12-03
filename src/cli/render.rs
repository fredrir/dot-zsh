use std::collections::BTreeMap;
use std::fmt::Display;
use std::path::PathBuf;
use std::process::ExitCode;

use dot_zsh::Built;
use dot_zsh::diag::{Error, Result};
use dot_zsh::verify::{Verified, compare};
use serde::Serialize;
use similar::TextDiff;

use super::PROGRAM;

const EXCERPT: usize = 60;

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

pub(crate) fn built(built: &[Built], dry_run: bool, as_json: bool) -> Result<ExitCode> {
    if as_json {
        println!("{}", json(&built)?);
        return Ok(ExitCode::SUCCESS);
    }
    for target in built {
        let status = match (target.changed, dry_run) {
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
            message(note);
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn locations(origins: &BTreeMap<String, String>, names: &[String]) -> ExitCode {
    let mut code = ExitCode::SUCCESS;
    for name in names {
        match origins.get(name) {
            Some(location) => println!("{name}  {location}"),
            None => {
                message(&format!("{name}: not a bundled function"));
                code = ExitCode::FAILURE;
            }
        }
    }
    code
}

pub(crate) fn verified(verified: &Verified, verbose: bool, as_json: bool) -> Result<ExitCode> {
    if as_json {
        println!("{}", json(&report(verified))?);
        return Ok(if verified.differences.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    for bundle in &verified.stale {
        message(&format!("{}: stale", bundle.display()));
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

pub(crate) fn message(text: &impl Display) {
    for line in text.to_string().lines() {
        eprintln!("{PROGRAM}: {line}");
    }
}

fn json(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(Error::Json)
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
