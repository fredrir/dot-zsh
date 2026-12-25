//! The shell options startup code runs by, apart from the ones that only
//! shape the command line a person types. Code does not name the options it
//! goes by: a glob means something else under `extended_glob`, a failing
//! command ends a function under `err_return`. So an option of this kind that
//! later code sets counts as read by every unit queued before, and a unit
//! that sets one counts as read by all later code. Setting an option to the
//! state it has changes nothing: the state is the last one startup code set
//! by name, or zsh's default.

use super::ledger::{ANY, Ledger, Namespace, Touch};

// options of the line editor, history, completion listing, prompt and `cd`: code that runs at
// startup does not go by them. `aliases` is with them: the build expands aliases itself
const INTERACTIVE: &[&str] = &[
    "aliases",
    "alwayslastprompt",
    "alwaystoend",
    "appendhistory",
    "autocd",
    "autocontinue",
    "autolist",
    "automenu",
    "autoparamkeys",
    "autoparamslash",
    "autopushd",
    "autoremoveslash",
    "autoresume",
    "banghist",
    "bashautolist",
    "beep",
    "cdablevars",
    "cdsilent",
    "checkjobs",
    "checkrunningjobs",
    "completealiases",
    "completeinword",
    "correct",
    "correctall",
    "dvorak",
    "emacs",
    "extendedhistory",
    "flowcontrol",
    "globcomplete",
    "hashlistall",
    "histallowclobber",
    "histbeep",
    "histexpiredupsfirst",
    "histfcntllock",
    "histfindnodups",
    "histignorealldups",
    "histignoredups",
    "histignorespace",
    "histlexwords",
    "histnofunctions",
    "histnostore",
    "histreduceblanks",
    "histsavebycopy",
    "histsavenodups",
    "histsubstpattern",
    "histverify",
    "ignoreeof",
    "incappendhistory",
    "incappendhistorytime",
    "interactivecomments",
    "listambiguous",
    "listbeep",
    "listpacked",
    "listrowsfirst",
    "listtypes",
    "longlistjobs",
    "mailwarning",
    "menucomplete",
    "notify",
    "overstrike",
    "printexitvalue",
    "promptbang",
    "promptcr",
    "promptpercent",
    "promptsp",
    "promptsubst",
    "pushdignoredups",
    "pushdminus",
    "pushdsilent",
    "pushdtohome",
    "recexact",
    "rmstarsilent",
    "rmstarwait",
    "sharehistory",
    "singlelinezle",
    "sunkeyboardhack",
    "transientrprompt",
    "vi",
    "warncreateglobal",
    "warnnestedvar",
    "zle",
];

// the options that are on when zsh starts as zsh
const ON: &[&str] = &[
    "aliases",
    "alwayslastprompt",
    "appendhistory",
    "autolist",
    "automenu",
    "autoparamkeys",
    "autoparamslash",
    "autoremoveslash",
    "badpattern",
    "banghist",
    "bareglobqual",
    "beep",
    "bgnice",
    "caseglob",
    "casematch",
    "checkjobs",
    "checkrunningjobs",
    "clobber",
    "debugbeforecmd",
    "equals",
    "evallineno",
    "exec",
    "flowcontrol",
    "functionargzero",
    "glob",
    "globalexport",
    "globalrcs",
    "hashcmds",
    "hashdirs",
    "hashlistall",
    "histbeep",
    "histsavebycopy",
    "hup",
    "listambiguous",
    "listbeep",
    "listtypes",
    "multibyte",
    "multifuncdef",
    "multios",
    "nomatch",
    "notify",
    "promptcr",
    "promptpercent",
    "promptsp",
    "rcs",
    "shortloops",
    "unset",
];

/// Whether code goes by the option without naming it.
pub(super) fn runs_by(option: &str) -> bool {
    !INTERACTIVE.contains(&option)
}

impl Ledger {
    /// Whether the event sets an option code goes by to another state than it had.
    pub(super) fn changes_how_code_runs(&self, at: usize) -> bool {
        let Some((Touch::Define, (Namespace::Option, name))) = self.events.get(at) else {
            return false;
        };
        if name == ANY {
            return true;
        }
        if !runs_by(name) {
            return false;
        }
        let sets = |(touch, (kind, set)): &&(Touch, (Namespace, String))| {
            *touch == Touch::Define && *kind == Namespace::Option && (set == name || set == ANY)
        };
        let earlier = self.events[..at].iter().rposition(|event| sets(&event));
        let before = match earlier {
            Some(earlier) if self.events[earlier].1.1 == ANY => None,
            Some(earlier) => self.senses.get(&earlier).copied(),
            None => Some(ON.contains(&name.as_str())),
        };
        let after = self.senses.get(&at).copied();
        before.is_none() || before != after
    }
}
