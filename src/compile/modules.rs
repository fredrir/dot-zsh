//! What loading a zsh module adds to the shell, as ledger names: the module
//! itself, its parameters, and the builtins, conditions and math functions
//! that work only once it is loaded. Code that loads a module and code that
//! uses what the module brings have to stay in the order the sources run
//! them. A module this table does not list brings names the build does not
//! know. The features are those `zmodload -lF` prints in zsh 5.9; the keymaps
//! and widgets of `zsh/complist` are not features and are named beside them.

use super::ledger::{ANY, Key, Namespace, Touch};

struct Module {
    name: &'static str,
    parameters: &'static [&'static str],
    builtins: &'static [&'static str],
}

const fn module(
    name: &'static str,
    parameters: &'static [&'static str],
    builtins: &'static [&'static str],
) -> Module {
    Module {
        name,
        parameters,
        builtins,
    }
}

// zsh loads these itself when one of their features is first used
const AUTOLOADED: &[&str] = &[
    "zsh/complete",
    "zsh/compctl",
    "zsh/computil",
    "zsh/main",
    "zsh/param/private",
    "zsh/parameter",
    "zsh/rlimits",
    "zsh/sched",
    "zsh/termcap",
    "zsh/terminfo",
    "zsh/watch",
    "zsh/zle",
    "zsh/zleparameter",
    "zsh/zutil",
];

const MODULES: &[Module] = &[
    module(
        "zsh/attr",
        &[],
        &["zgetattr", "zsetattr", "zdelattr", "zlistattr"],
    ),
    module("zsh/cap", &[], &["cap", "getcap", "setcap"]),
    module("zsh/clone", &[], &["clone"]),
    module("zsh/complist", &[], &[]),
    module(
        "zsh/curses",
        &[
            "zcurses_colors",
            "zcurses_attrs",
            "zcurses_keycodes",
            "zcurses_windows",
            "ZCURSES_COLORS",
            "ZCURSES_COLOR_PAIRS",
        ],
        &["zcurses"],
    ),
    module(
        "zsh/datetime",
        &["EPOCHSECONDS", "EPOCHREALTIME", "epochtime"],
        &["strftime"],
    ),
    module("zsh/deltochar", &[], &[]),
    module(
        "zsh/files",
        &[],
        &[
            "zf_chgrp", "zf_chmod", "zf_chown", "zf_ln", "zf_mkdir", "zf_mv", "zf_rm", "zf_rmdir",
            "zf_sync",
        ],
    ),
    module("zsh/langinfo", &["langinfo"], &[]),
    module("zsh/mapfile", &["mapfile"], &[]),
    module("zsh/mathfunc", MATH, &[]),
    module("zsh/nearcolor", &[], &[]),
    module("zsh/net/socket", &[], &["zsocket"]),
    module("zsh/net/tcp", &[], &["ztcp"]),
    module(
        "zsh/pcre",
        &[],
        &["pcre_compile", "pcre_match", "pcre_study"],
    ),
    module("zsh/regex", &[], &[]),
    module("zsh/stat", &[], &["stat", "zstat"]),
    module(
        "zsh/system",
        &["errnos", "sysparams"],
        &[
            "syserror", "sysread", "syswrite", "sysopen", "sysseek", "zsystem",
        ],
    ),
    module("zsh/zprof", &[], &["zprof"]),
    module("zsh/zpty", &[], &["zpty"]),
    module("zsh/zselect", &[], &["zselect"]),
];

// the math functions of `zsh/mathfunc`: arithmetic reads a bare name, so they count with the
// parameters
const MATH: &[&str] = &[
    "abs",
    "acos",
    "acosh",
    "asin",
    "asinh",
    "atan",
    "atanh",
    "cbrt",
    "ceil",
    "copysign",
    "cos",
    "cosh",
    "erf",
    "erfc",
    "exp",
    "expm1",
    "fabs",
    "float",
    "floor",
    "fmod",
    "gamma",
    "hypot",
    "ilogb",
    "int",
    "j0",
    "j1",
    "jn",
    "ldexp",
    "lgamma",
    "log",
    "log10",
    "log1p",
    "log2",
    "logb",
    "nextafter",
    "rand48",
    "rint",
    "scalb",
    "signgam",
    "sin",
    "sinh",
    "sqrt",
    "tan",
    "tanh",
    "y0",
    "y1",
    "yn",
];

// the keymaps and the widget `zsh/complist` defines when it loads
const COMPLIST_KEYMAPS: &[&str] = &["menuselect", "listscroll"];
const COMPLIST_WIDGET: &str = "menu-select";

fn define(kind: Namespace, name: &str) -> (Touch, Key) {
    (Touch::Define, (kind, name.to_string()))
}

/// What `zmodload` with these words changes or asks about.
pub(super) fn zmodload(values: &[String], flags: &str) -> Vec<(Touch, Key)> {
    let named: Vec<&str> = values
        .iter()
        .map(String::as_str)
        .filter(|value| !value.starts_with(['-', '+']))
        .collect();
    let asks = flags.contains(['e', 'L', 'l']) || named.is_empty();
    match () {
        () if asks && named.is_empty() => vec![(Touch::Call, (Namespace::Module, ANY.to_string()))],
        () if asks => named
            .iter()
            .map(|name| (Touch::Call, (Namespace::Module, (*name).to_string())))
            .collect(),
        () if flags.contains(['a', 'A', 'R']) => vec![define(Namespace::Module, ANY)],
        () if flags.contains('F') => named.first().map(|name| loads(name)).unwrap_or_default(),
        () => named.iter().flat_map(|name| loads(name)).collect(),
    }
}

// loading or unloading a module adds or takes away what it brings
fn loads(name: &str) -> Vec<(Touch, Key)> {
    let mut out = vec![define(Namespace::Module, name)];
    if AUTOLOADED.contains(&name) {
        return out;
    }
    let Some(module) = MODULES.iter().find(|module| module.name == name) else {
        out.extend([define(Namespace::Var, ANY), define(Namespace::Module, ANY)]);
        return out;
    };
    out.extend(
        module
            .parameters
            .iter()
            .map(|name| define(Namespace::Var, name)),
    );
    if name == "zsh/complist" {
        let keys = COMPLIST_KEYMAPS
            .iter()
            .map(|keymap| define(Namespace::Bindkey, &format!("{keymap} {ANY}")));
        out.extend(keys);
        out.push(define(Namespace::Widget, COMPLIST_WIDGET));
    }
    out
}

/// The module a builtin comes from, when zsh does not load that module itself.
pub(super) fn of_builtin(name: &str) -> Option<&'static str> {
    let has = |module: &&Module| module.builtins.contains(&name);
    MODULES.iter().find(has).map(|module| module.name)
}

/// A call of a builtin a module brings asks for the module.
pub(super) fn builtin_reads(name: &str) -> Option<(Touch, Key)> {
    of_builtin(name).map(|module| (Touch::Call, (Namespace::Module, module.to_string())))
}
