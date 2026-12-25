#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Known {
    AddZshHook,
    Alias,
    Autoload,
    Bindkey,
    Break,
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

    // a builtin whose options change what it does to the shell
    pub(crate) fn takes_options(self) -> bool {
        !matches!(
            self,
            Self::Break
                | Self::Colon
                | Self::Command
                | Self::Continue
                | Self::Eval
                | Self::Exit
                | Self::False
                | Self::Let
                | Self::Return
                | Self::Source
                | Self::Trap
                | Self::True
        )
    }

    /// A builtin that ends code or reads more of it: with a function of its
    /// name defined, the function is what runs.
    pub(crate) fn ends_or_reads(self) -> bool {
        matches!(
            self,
            Self::Source
                | Self::Eval
                | Self::Exit
                | Self::Return
                | Self::Break
                | Self::Continue
                | Self::Emulate
        )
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
