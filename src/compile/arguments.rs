//! The options and operands a builtin is run with, as zsh's option parser splits its words.
//! A word is read by the constant it expands to, whatever its quoting. A word the build cannot
//! expand is unknown: among the leading words it may be an option, so the options are unknown.

use crate::eval::expand::{self, Env, Var};
use crate::syntax::{Operation, Param, Part, Word};

pub(super) struct Arguments<'a> {
    options: Vec<String>,
    pub operands: Vec<Operand<'a>>,
    pub unknown: bool,
    pub hidden: bool,
}

pub(super) struct Operand<'a> {
    pub word: &'a Word,
    pub value: Option<String>,
}

enum Leading {
    Option,
    Last,
    Operand,
}

impl<'a> Arguments<'a> {
    // options are the leading words that begin with `-`, or `+` where the builtin takes it, up to `-` or `--`
    pub(super) fn read(args: &'a [Word], env: &dyn Env, plus: bool) -> Self {
        let mut arguments = Self {
            options: Vec::new(),
            operands: Vec::new(),
            unknown: false,
            hidden: false,
        };
        let mut leading = true;
        for word in args {
            let value = expand::arg(word, env);
            if leading {
                match arguments.leading(word, value.as_deref(), env, plus) {
                    Leading::Option => continue,
                    Leading::Last => {
                        leading = false;
                        continue;
                    }
                    Leading::Operand => leading = false,
                }
            }
            arguments.operands.push(Operand { word, value });
        }
        arguments
    }

    fn leading(&mut self, word: &Word, value: Option<&str>, env: &dyn Env, plus: bool) -> Leading {
        let Some(value) = value else {
            let first = opening(word, &|param| scalar(param, env));
            let signed = matches!(first, Some('-')) || (plus && first == Some('+'));
            if first.is_some() && !signed {
                return Leading::Operand;
            }
            self.unknown = true;
            self.hidden |= signed;
            return Leading::Option;
        };
        let signed = value.starts_with('-') || (plus && value.starts_with('+'));
        if !signed || value[1..].starts_with(|c: char| c.is_ascii_digit()) {
            return Leading::Operand;
        }
        match value {
            "-" | "--" => Leading::Last,
            "+" => {
                self.unknown = true;
                Leading::Last
            }
            _ => {
                self.options.push(value.to_string());
                Leading::Option
            }
        }
    }

    pub(super) fn letters(&self, sign: char) -> String {
        self.options
            .iter()
            .filter(|option| option.starts_with(sign))
            .flat_map(|option| option.chars().skip(1))
            .collect()
    }

    pub(super) fn flags(&self) -> String {
        self.letters('-') + &self.letters('+')
    }

    // the last `-x` or `+x` among the options
    pub(super) fn switched(&self, letter: char) -> Option<bool> {
        self.options
            .iter()
            .rev()
            .find(|option| option.chars().skip(1).any(|flag| flag == letter))
            .map(|option| option.starts_with('-'))
    }

    pub(super) fn words(&self) -> impl Iterator<Item = &'a Word> + '_ {
        self.operands.iter().map(|operand| operand.word)
    }
}

// the character the word zsh passes begins with, where the build can read it: one that is not
// `-` or `+` makes the word an operand however the rest of it expands
pub(super) fn opening(word: &Word, value: &dyn Fn(&Param) -> Option<String>) -> Option<char> {
    let Some(parts) = word.parts() else {
        return written(word.text());
    };
    for part in &parts.list {
        let leaves = match part {
            Part::Double(inner) => inner.as_slice(),
            part => std::slice::from_ref(part),
        };
        for leaf in leaves {
            let first = match (leaf, part) {
                (Part::Text { text, .. }, Part::Text { .. }) => return written(text),
                (Part::Quoted(text), _) => text.chars().next(),
                (Part::Param(param), _) => value(param)?.chars().next(),
                _ => return None,
            };
            if first.is_some() {
                return first.filter(|first| names(*first));
            }
        }
    }
    None
}

// the first character of source text: itself when zsh takes it literally, the one a quote or backslash protects
fn written(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first = match chars.next()? {
        '"' | '\'' | '\\' => chars.next()?,
        first => first,
    };
    names(first).then_some(first)
}

fn names(first: char) -> bool {
    first.is_ascii_alphanumeric() || "_/.:,@%-+".contains(first)
}

fn scalar(param: &Param, env: &dyn Env) -> Option<String> {
    match (&param.operation, param.subscript, env.var(&param.name)) {
        (Operation::None, None, Var::Scalar(value)) => Some(value),
        _ => None,
    }
}

// each word as the constant zsh passes; a word the build cannot expand is `None`
pub(super) fn constants(args: &[Word], env: &dyn Env) -> Vec<Option<String>> {
    args.iter().map(|arg| expand::arg(arg, env)).collect()
}

// a word of `emulate` that may be its `-c`, which runs the word after it
pub(super) fn runs_command(value: Option<&str>) -> bool {
    value.is_none_or(|value| value.starts_with(['-', '+']) && value.contains('c'))
}
