#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Known {
    AddZshHook,
    Alias,
    Autoload,
    Bindkey,
    Break,
    Builtin,
    Colon,
    Command,
    Compdef,
    Compinit,
    Continue,
    Declare,
    Disable,
    Emulate,
    Enable,
    Eval,
    Exit,
    Export,
    False,
    Float,
    Getopts,
    Integer,
    Let,
    Local,
    Print,
    Printf,
    Read,
    Readonly,
    Return,
    Set,
    Setopt,
    Source,
    Trap,
    True,
    Typeset,
    Unalias,
    Unfunction,
    Unset,
    Unsetopt,
    Zle,
    Zparseopts,
    Zstyle,
}

impl Known {
    pub(crate) fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "add-zsh-hook" => Self::AddZshHook,
            "alias" => Self::Alias,
            "autoload" => Self::Autoload,
            "bindkey" => Self::Bindkey,
            "break" => Self::Break,
            "builtin" => Self::Builtin,
            ":" => Self::Colon,
            "command" => Self::Command,
            "compdef" => Self::Compdef,
            "compinit" => Self::Compinit,
            "continue" => Self::Continue,
            "declare" => Self::Declare,
            "disable" => Self::Disable,
            "emulate" => Self::Emulate,
            "enable" => Self::Enable,
            "eval" => Self::Eval,
            "exit" => Self::Exit,
            "export" => Self::Export,
            "false" => Self::False,
            "float" => Self::Float,
            "getopts" => Self::Getopts,
            "integer" => Self::Integer,
            "let" => Self::Let,
            "local" => Self::Local,
            "print" => Self::Print,
            "printf" => Self::Printf,
            "read" => Self::Read,
            "readonly" => Self::Readonly,
            "return" => Self::Return,
            "set" => Self::Set,
            "setopt" => Self::Setopt,
            "source" | "." => Self::Source,
            "trap" => Self::Trap,
            "true" => Self::True,
            "typeset" => Self::Typeset,
            "unalias" => Self::Unalias,
            "unfunction" => Self::Unfunction,
            "unset" => Self::Unset,
            "unsetopt" => Self::Unsetopt,
            "zle" => Self::Zle,
            "zparseopts" => Self::Zparseopts,
            "zstyle" => Self::Zstyle,
            _ => return None,
        })
    }

    pub(crate) fn declares(self) -> bool {
        matches!(
            self,
            Self::Typeset
                | Self::Local
                | Self::Declare
                | Self::Export
                | Self::Readonly
                | Self::Integer
                | Self::Float
        )
    }
}
