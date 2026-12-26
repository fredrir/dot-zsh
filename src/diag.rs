use std::ffi::OsString;
use std::fmt;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use serde::{Serialize, Serializer};
use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{}: {action}: {source}", .path.display())]
    Io {
        action: Action,
        path: PathBuf,
        source: io::Error,
    },
    #[error("{}: no parent", .0.display())]
    NoParent(PathBuf),
    #[error("scratch directory: {0}")]
    Scratch(#[source] io::Error),
    #[error("{}: {source}", .path.display())]
    Config { path: PathBuf, source: ConfigError },
    #[error("defer: {pattern}: {source}")]
    DeferPattern {
        pattern: String,
        source: glob::PatternError,
    },
    #[error("HOME is not set")]
    NoHome,
    #[error("{}: ZDOTDIR unknown", .0.display())]
    ZdotdirUnknown(PathBuf),
    #[error("hostname: {0}")]
    Hostname(#[source] nix::Error),
    #[error(transparent)]
    Zsh(#[from] ZshError),
    #[error("{}: {reason}", .path.display())]
    Script { path: PathBuf, reason: Declined },
    #[error("{}", lines(.0))]
    Redefined(Vec<Redefinition>),
    #[error("deferred code did not settle: a pass asked for another and recorded no place")]
    Unsettled,
    #[error("{}: unsupported characters in output path", .0.display())]
    OutputPath(PathBuf),
    #[error("{}: not UTF-8", .0.display())]
    NotUtf8(PathBuf),
    #[error("prelude does not parse: {0}")]
    Prelude(#[source] ParseError),
    #[error("guard does not parse: {0}")]
    Guard(#[source] ParseError),
    #[error("{}: {source}", .path.display())]
    Encode {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("json: {0}")]
    Json(#[source] serde_json::Error),
    #[error("{command}: {source}")]
    Run { command: String, source: io::Error },
    #[error("job: {0}")]
    Job(#[source] io::Error),
    #[error("zcompile {}: {source}", .path.display())]
    Zcompile { path: PathBuf, source: io::Error },
    #[error("zcompile {}: {stderr}", .path.display())]
    ZcompileFailed { path: PathBuf, stderr: String },
    #[error("zcompile {}: {status}", .path.display())]
    ZcompileExited { path: PathBuf, status: ExitStatus },
    #[error(
        "{}:{line}: zsh cannot parse the bundle {near}: {statement}{}",
        .path.display(),
        if *.written { "" } else { "; not written, the bundle there is as it was" }
    )]
    BundleUnparsed {
        path: PathBuf,
        line: usize,
        near: String,
        statement: String,
        written: bool,
    },
    #[error("{}: no mtime", .0.display())]
    NoMtime(PathBuf),
    #[error("{}: not built", .0.display())]
    NotBuilt(PathBuf),
    #[error("{}: stale", .0.display())]
    Stale(PathBuf),
    #[error("{label}: {source}")]
    Prepare {
        label: &'static str,
        source: Box<Error>,
    },
    #[error("{label}: pty: {source}")]
    Pty {
        label: &'static str,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("{label}: {}: {source}", .zsh.display())]
    Spawn {
        label: &'static str,
        zsh: PathBuf,
        source: pty_process::Error,
    },
    #[error("{label}: {source}")]
    Wait {
        label: &'static str,
        source: io::Error,
    },
    #[error("{label}: timed out after {timeout:?}")]
    TimedOut {
        label: &'static str,
        timeout: Duration,
    },
    #[error("{label}: no dump; zsh {}", exit(*.status))]
    NoDump {
        label: &'static str,
        status: ExitStatus,
    },
    #[error("{label}: {source}")]
    Dump {
        label: &'static str,
        source: DumpIncomplete,
    },
    #[error("bundle changed while verifying")]
    ChangedWhileVerifying,
    #[error("~/.zshrc did not load the bundle")]
    BundleNotLoaded,
    #[error("~/.zshrc loaded the bundle with DOT_ZSH_SKIP=1")]
    BundleLoadedWhenSkipped,
}

impl Error {
    pub(crate) fn pty<E>(label: &'static str) -> impl FnOnce(E) -> Self
    where
        E: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        move |source| Self::Pty {
            label,
            source: source.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Read,
    Create,
    Write,
    Remove,
    Touch,
    Link,
}

impl fmt::Display for Action {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Action::Read => "read",
            Action::Create => "create",
            Action::Write => "write",
            Action::Remove => "remove",
            Action::Touch => "touch",
            Action::Link => "link",
        })
    }
}

pub(crate) trait IoContext<T> {
    fn context(self, action: Action, path: &Path) -> Result<T>;
}

impl<T> IoContext<T> for io::Result<T> {
    fn context(self, action: Action, path: &Path) -> Result<T> {
        self.map_err(|source| Error::Io {
            action,
            path: path.to_path_buf(),
            source,
        })
    }
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error(transparent)]
    Toml(#[from] toml::de::Error),
    #[error("target {0}: profile needs system = true")]
    ProfileWithoutSystem(String),
    #[error("system = true: more than one target")]
    SystemTargets,
    #[error("fold.commands: empty command")]
    EmptyFoldCommand,
    #[error("target {0}: more than one")]
    DuplicateTarget(String),
    #[error("target {0:?}: not a file name")]
    TargetName(String),
    #[error("{table}.{key}: {pattern}: {source}")]
    Pattern {
        table: &'static str,
        key: &'static str,
        pattern: String,
        source: glob::PatternError,
    },
}

#[derive(Debug, Clone, Error)]
pub enum ZshError {
    #[error("zsh not found")]
    NotFound,
    #[error("{}: version unknown", .0.display())]
    VersionUnknown(PathBuf),
    #[error("{0}")]
    VersionFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseError {
    #[error("{0}")]
    Syntax(String),
    #[error("parse error")]
    Unspecified,
    #[error("incomplete input")]
    Incomplete,
}

#[derive(Debug, Error)]
#[error("dump incomplete")]
pub struct DumpIncomplete;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Undeferred {
    #[error("compiled code does not parse")]
    Unparsed,
    #[error("compiled section does not parse")]
    SectionUnparsed,
    #[error("local outside a function")]
    Local,
    #[error("declaration without -g")]
    Declaration,
    #[error("trap")]
    Trap,
    #[error("local options")]
    LocalOptions,
    #[error("emulate -c")]
    Emulates,
    #[error("return")]
    Return,
    #[error("exit or exec")]
    EndsShell,
    #[error("the shell may end later")]
    EndsLater,
    #[error("loop control outside a loop")]
    LoopControl,
    #[error("precmd hook")]
    PrecmdHook,
    #[error("aliases: {0}")]
    Aliases(Unexpanded),
    #[error("aliases unknown after code the build cannot read")]
    Unread,
    #[error("its status is read")]
    StatusRead,
    #[error("fpath set with compinit")]
    FpathWithCompinit,
    #[error("$0 reference")]
    ZeroReference,
    #[error("compinit section not found")]
    NoCompinitSection,
    #[error("return in the compinit section")]
    CompinitReturn,
    #[error("compinit section shares lines")]
    CompinitSharesLines,
    #[error("changes {0}")]
    Changes(String),
    #[error("runs {0}, which the build keeps no account of")]
    Unaccounted(String),
    #[error("reads {0}")]
    Reads(String),
    #[error("uses the terminal")]
    Terminal,
    #[error("sets the positional parameters")]
    Positional,
    #[error("TRAPEXIT")]
    ExitTrap,
    #[error("warn_create_global may be set")]
    WarnsOfGlobals,
    #[error("{kind} {name} changed later")]
    ChangedLater { kind: &'static str, name: String },
    #[error("{kind} names set at runtime, {kind} {name} changed later")]
    SetAtRuntime { kind: &'static str, name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Error)]
pub enum Unexpanded {
    #[error("names a function")]
    NamesFunction,
    #[error("value is not one command of plain words")]
    NotPlainWords,
    #[error("aliases option not known on every path")]
    OptionVaries,
    #[error("set by code the build does not follow")]
    Unfollowed,
    #[error("not known on every path")]
    Varies,
    #[error("zsh not found")]
    NoZsh,
    #[error("zsh reads the expansion otherwise")]
    ReadOtherwise,
    #[error("statement not read by the build")]
    NotRead,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Unknowable {
    #[error("{0} unknown")]
    Parameter(String),
    #[error("function not read")]
    FunctionNotRead,
    #[error("may be a function since {0}")]
    MayBeFunction(String),
    #[error("text does not parse")]
    Unparsed,
    #[error("file unreadable")]
    Unreadable,
    #[error("sourced too deep")]
    TooDeep,
    #[error("does not settle")]
    Unsettled,
    #[error("output unknown")]
    Output,
    #[error("read otherwise with rc_quotes")]
    RcQuotes,
    #[error("text zsh reads otherwise")]
    ReadOtherwise,
    #[error("runs code at points it does not know")]
    Fires,
    #[error("runs code in an expansion")]
    RunsCode,
    #[error("{0}")]
    Alias(Unexpanded),
    #[error("may change any name")]
    AnyName,
    #[error("text zsh reads otherwise under the emulation in effect")]
    Emulated,
    #[error("sets options under another emulation")]
    OptionsEmulated,
    #[error("function defined under another emulation than its call")]
    FunctionEmulated,
    #[error("alias named as a reserved word, under another emulation")]
    AliasEmulated,
}

impl Unexpanded {
    // reasons that hold on some paths only: zsh can parse the statement when it runs
    pub(crate) fn varies(self) -> bool {
        matches!(
            self,
            Self::Varies | Self::OptionVaries | Self::NamesFunction
        )
    }
}

#[derive(Debug, Error)]
pub enum Declined {
    #[error("return inside a subshell")]
    SubshellReturn,
    #[error("top-level return not rewritable")]
    TopLevelReturn,
    #[error("a command or eval the build cannot read may return")]
    MayReturn,
    #[error("asks how it is being run")]
    AsksHowRun,
    #[error("a word with an open ( that zsh reads on past its line")]
    ReadsOn,
    #[error("a reserved word before () that the build reads as a function's name")]
    ReservedName,
    #[error("prompt file reference not rewritable")]
    PromptReference,
    #[error("$0 reference with no source file")]
    ZeroWithoutSource,
    #[error("rewritten code does not parse: {0}")]
    Rewritten(ParseError),
    #[error("read: {0}")]
    Read(io::Error),
    #[error("{0}")]
    Parse(ParseError),
    #[error("emulate sets another emulation for what zsh reads next")]
    Emulate,
    #[error("zsh reads it otherwise under the emulation in effect")]
    Emulated,
    #[error("rc_quotes on or not known")]
    RcQuotes,
    #[error("_{0}: zstyle set for it")]
    CompletionStyled(String),
    #[error("_{name}: {failure}")]
    CompletionJob { name: String, failure: String },
    #[error("{} is not linked to {}", .link.display(), linked(.profile.as_deref()))]
    NotLinked {
        link: PathBuf,
        profile: Option<PathBuf>,
    },
    #[error("does not parse: {0}")]
    Section(ParseError),
    #[error("{}: a directory", .0.display())]
    Directory(PathBuf),
    #[error("{}: read: {source}", .path.display())]
    Unreadable { path: PathBuf, source: io::Error },
    #[error("{}: unsupported name {name:?}", .dir.display())]
    UnsupportedName { dir: PathBuf, name: OsString },
    #[error("{}: unsupported name", .0.display())]
    UnsortableName(PathBuf),
    #[error("{}: unsupported entry", .0.display())]
    UnsupportedEntry(PathBuf),
    #[error("{0}")]
    Recording(String),
    #[error("record incomplete")]
    RecordIncomplete,
    #[error("binding sets {0}")]
    BindingSets(String),
    #[error("binding removes {name} {value}")]
    BindingRemoves { name: String, value: String },
    #[error("binding did not run")]
    BindingDidNotRun,
    #[error("unknown record {0}")]
    UnknownRecord(String),
    #[error("function {0}: name not plain")]
    FunctionName(String),
    #[error("widget {name}: {value}")]
    Widget { name: String, value: String },
    #[error("binding code does not parse: {0}")]
    BindingCode(ParseError),
    #[error("code names an alias set before the bundle")]
    AliasSetBefore,
}

#[derive(Debug)]
pub struct Redefinition {
    pub place: String,
    pub name: String,
}

impl fmt::Display for Redefinition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}: {}: alias redefined as function",
            self.place, self.name
        )
    }
}

#[derive(Debug)]
pub enum Diagnostic {
    LeftToRuntime {
        origin: Option<PathBuf>,
        reason: Declined,
    },
    UnrecognizedHelper {
        name: String,
        fingerprint: u64,
    },
    FoldFailed(String),
    CachedEvalUnparsed(Vec<String>),
    LocaleOrders(String),
    CachedEvalUnheld {
        command: Vec<String>,
        reason: &'static str,
    },
    DeferUnrecognized(u64),
    DumpChecksKept {
        place: Option<PathBuf>,
        fingerprint: u64,
    },
    NotDeferred {
        place: PathBuf,
        reason: Undeferred,
    },
    RunsDeferred {
        place: String,
    },
    DeferredFrom {
        place: PathBuf,
        reason: Undeferred,
        line: usize,
    },
    AliasNotExpanded {
        place: String,
        alias: Option<String>,
        reason: Unexpanded,
    },
    UnknownAfter {
        place: String,
        command: String,
        reason: Unknowable,
    },
    GlobalRcsKept {
        path: Option<PathBuf>,
        reason: Declined,
    },
    PathHelperLeft(Declined),
    UnexpectedOutput(Vec<String>),
    AutosuggestUnbound(Declined),
    WordcodeLeft(Error),
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LeftToRuntime { origin, reason } => {
                let place = origin.as_deref().map_or_else(
                    || "generated code".to_string(),
                    |path| path.display().to_string(),
                );
                write!(formatter, "{place}: {reason}; left to runtime")
            }
            Self::UnrecognizedHelper { name, fingerprint } => write!(
                formatter,
                "{name}: unrecognized definition {fingerprint:#018x}; left to runtime"
            ),
            Self::FoldFailed(failure) => write!(formatter, "fold {failure}"),
            Self::CachedEvalUnparsed(command) => write!(
                formatter,
                "cached_eval {}: output does not parse",
                command.join(" ")
            ),
            Self::LocaleOrders(pattern) => write!(
                formatter,
                "{pattern}: the order of these files is the locale's; left to zsh unless \
                 LANG, LC_ALL, LC_COLLATE and LC_CTYPE are in ambient"
            ),
            Self::CachedEvalUnheld { command, reason } => {
                write!(
                    formatter,
                    "cached_eval {}: {reason}; left to run",
                    command.join(" ")
                )
            }
            Self::DeferUnrecognized(fingerprint) => write!(
                formatter,
                "defer: unrecognized definition {fingerprint:#018x}; [defer] code runs in place"
            ),
            Self::DumpChecksKept { place, fingerprint } => {
                let place = place.as_deref().map_or_else(
                    || "generated code".to_string(),
                    |path| path.display().to_string(),
                );
                write!(
                    formatter,
                    "{place}: oh-my-zsh completion section: unrecognized definition {fingerprint:#018x}; the dump is read for its metadata at every start"
                )
            }
            Self::NotDeferred { place, reason } => {
                write!(formatter, "{}: {reason}; not deferred", place.display())
            }
            Self::RunsDeferred { place } => {
                write!(
                    formatter,
                    "{place}: runs what is deferred before it when reached"
                )
            }
            Self::DeferredFrom {
                place,
                reason,
                line,
            } => {
                let place = place.display();
                write!(formatter, "{place}: {reason}; deferred from line {line}")
            }
            Self::AliasNotExpanded {
                place,
                alias,
                reason,
            } => match alias {
                Some(name) => write!(formatter, "{place}: alias {name}: {reason}; not expanded"),
                None => write!(formatter, "{place}: aliases: {reason}; not expanded"),
            },
            Self::UnknownAfter {
                place,
                command,
                reason,
            } => write!(
                formatter,
                "{place}: {command}: {reason}; nothing known after it"
            ),
            Self::GlobalRcsKept { path, reason } => match path {
                Some(path) => write!(
                    formatter,
                    "{}: {reason}; global startup files left to zsh",
                    path.display()
                ),
                None => write!(formatter, "{reason}; global startup files left to zsh"),
            },
            Self::PathHelperLeft(reason) => {
                write!(formatter, "path_helper: {reason}; left to runtime")
            }
            Self::UnexpectedOutput(command) => write!(
                formatter,
                "{}: unexpected output; left to runtime",
                command.join(" ")
            ),
            Self::AutosuggestUnbound(reason) => write!(
                formatter,
                "zsh-autosuggestions: {reason}; widgets bound at runtime"
            ),
            Self::WordcodeLeft(error) => write!(formatter, "{error}; wordcode left to the shell"),
        }
    }
}

impl Serialize for Diagnostic {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Debug, Default)]
pub(crate) struct Diagnostics {
    warnings: Vec<Diagnostic>,
    skipped: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Mark {
    warnings: usize,
    skipped: usize,
}

impl Diagnostics {
    pub(crate) fn warn(&mut self, diagnostic: Diagnostic) {
        insert(&mut self.warnings, diagnostic);
    }

    pub(crate) fn skip(&mut self, diagnostic: Diagnostic) {
        insert(&mut self.skipped, diagnostic);
    }

    pub(crate) fn push(&mut self, diagnostic: Diagnostic, own: bool) {
        match own {
            true => self.warn(diagnostic),
            false => self.skip(diagnostic),
        }
    }

    pub(crate) fn unknown_after_since(&self, from: usize) -> Vec<Diagnostic> {
        let unknown = self.warnings.iter().filter_map(|warning| match warning {
            Diagnostic::UnknownAfter {
                place,
                command,
                reason,
            } => Some(Diagnostic::UnknownAfter {
                place: place.clone(),
                command: command.clone(),
                reason: reason.clone(),
            }),
            _ => None,
        });
        unknown.skip(from).collect()
    }

    /// Drops the notes of lost knowledge after the first `kept`: those of a
    /// walk whose end state the build then replaced with one it knows.
    pub(crate) fn forget_unknown_after(&mut self, kept: usize) {
        let mut seen = 0;
        self.warnings.retain(|warning| {
            let unknown = matches!(warning, Diagnostic::UnknownAfter { .. });
            seen += usize::from(unknown);
            !unknown || seen <= kept
        });
    }

    pub(crate) fn unknown_after(&self) -> usize {
        self.warnings
            .iter()
            .filter(|warning| matches!(warning, Diagnostic::UnknownAfter { .. }))
            .count()
    }

    pub(crate) fn mark(&self) -> Mark {
        Mark {
            warnings: self.warnings.len(),
            skipped: self.skipped.len(),
        }
    }

    pub(crate) fn truncate(&mut self, mark: Mark) {
        self.warnings.truncate(mark.warnings);
        self.skipped.truncate(mark.skipped);
    }

    pub(crate) fn into_parts(self) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
        (self.warnings, self.skipped)
    }
}

fn insert(list: &mut Vec<Diagnostic>, diagnostic: Diagnostic) {
    let text = diagnostic.to_string();
    if !list.iter().any(|existing| existing.to_string() == text) {
        list.push(diagnostic);
    }
}

fn lines(redefinitions: &[Redefinition]) -> String {
    redefinitions
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn linked(profile: Option<&Path>) -> String {
    profile.map_or_else(
        || "a profile".to_string(),
        |path| path.display().to_string(),
    )
}

fn exit(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited {code}"),
        (_, Some(signal)) => format!("killed by signal {signal}"),
        _ => status.to_string(),
    }
}
