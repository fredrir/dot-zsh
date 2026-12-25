//! Build-time evaluation of shell words whose value cannot change at runtime.
//! Anything it does not model yields `None` and stays a runtime expansion.

use std::path::{Component, Path, PathBuf};

use super::options::Opt;
use crate::exec::filenames::{self, Locale, Piece};
use crate::syntax::{Brace, BraceKind, Index, Operation, Param, Part, Plain, Subscript, Word};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Var {
    Unknown,
    Unset,
    Scalar(String),
    Array(Vec<String>),
}

pub(crate) trait Env {
    fn var(&self, name: &str) -> Var;

    fn option(&self, _: Opt) -> Option<bool> {
        None
    }
}

pub(crate) struct Opaque;

impl Env for Opaque {
    fn var(&self, _: &str) -> Var {
        Var::Unknown
    }
}

pub(crate) fn words(word: &Word, env: &dyn Env) -> Option<Vec<String>> {
    let eval = Eval {
        env,
        context: Context::Args,
    };
    let mut out = Vec::new();
    if let Some(plain) = word.plain() {
        eval.generate(field(plain)?, &mut out)?;
        return Some(out);
    }
    let parts = word.parts()?;
    if !eval.expanding(&parts.braces)? {
        for field in eval.fields(&parts.list)? {
            if !field.chars.is_empty() || field.kept {
                eval.generate(field, &mut out)?;
            }
        }
        return Some(out);
    }
    for alternative in expand_braces(&parts.list, &parts.braces)? {
        let [field] = <[Field; 1]>::try_from(eval.fields(&alternative)?).ok()?;
        eval.generate(field, &mut out)?;
    }
    Some(out)
}

/// Whether zsh may refuse to expand the word as one of a command's words:
/// it has a pattern that may name no file or be badly formed, or a `~name`
/// or `=name` that may name nothing, and the build could not expand it.
pub(crate) fn may_refuse(word: &Word, env: &dyn Env) -> bool {
    let bare = unquoted(word.text(), env);
    let on = |option| env.option(option);
    let named = match bare.as_slice() {
        ['~', next, ..] => *next != '/',
        ['=', next, ..] => *next != '(' && on(Opt::Equals) != Some(false),
        _ => false,
    };
    let extended = on(Opt::ExtendedGlob) != Some(false);
    let wild = |(at, c): (usize, &char)| match c {
        '*' | '?' | '[' | '(' | '|' | '<' => true,
        '^' | '#' => extended,
        '~' => extended && at > 0,
        _ => false,
    };
    let lone = matches!(bare.as_slice(), ['[' | ']']);
    let pattern = on(Opt::Glob) != Some(false) && !lone && bare.iter().enumerate().any(wild);
    let named = named || bare.contains(&FALLBACK);
    if !(named || pattern) || words(word, env).is_some() {
        return false;
    }
    let malformed = pattern && !balanced(&bare) && on(Opt::BadPattern) != Some(false);
    let silent = on(Opt::CshNullGlob) == Some(false)
        && (on(Opt::NullGlob) == Some(true) || on(Opt::Nomatch) == Some(false));
    let unmatched = pattern && !silent && !null_qualified(&bare, env);
    malformed || unmatched || (named && on(Opt::Nomatch) != Some(false))
}

/// Whether zsh reads the word on past where the build's reading of it ends:
/// after a `(` it does not close zsh takes blanks and line ends as part of
/// the word, up to the `)` that closes it or the end of the text.
pub(crate) fn reads_on(word: &str) -> bool {
    let bare = unquoted(word, &Opaque);
    let mut depth = 0_usize;
    for c in bare {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth > 0
}

/// Whether zsh may refuse the word where it matches no pattern but still
/// looks names up: a `~name` or `=name` at its start, a `~name` after a `:`
/// of a value that is `assigned`, or one a `${name:-~word}` falls back to.
pub(crate) fn may_refuse_name(word: &Word, env: &dyn Env, assigned: bool) -> bool {
    let bare = unquoted(word.text(), env);
    let equals = env.option(Opt::Equals) != Some(false);
    let names = |field: &[char]| match field {
        ['~', next, ..] => *next != '/',
        ['=', next, ..] => *next != '(' && equals,
        _ => false,
    };
    let later = |field: &[char]| matches!(field, ['~', next, ..] if *next != '/');
    let named = names(&bare)
        || (assigned && bare.split(|c| *c == ':').skip(1).any(later))
        || bare.contains(&FALLBACK);
    let expanded = match assigned {
        true => self::assigned(word, env).is_some(),
        false => words(word, env).is_some(),
    };
    named && !expanded && env.option(Opt::Nomatch) != Some(false)
}

// stands for an expansion that may fall back to a `~name`
const FALLBACK: char = '\u{3}';

// The characters of a word zsh reads as written, with a placeholder for
// quoted text and for each expansion. An expansion zsh globs the value of
// stands as `*`.
fn unquoted(text: &str, env: &dyn Env) -> Vec<char> {
    const OTHER: char = '\u{1}';
    let chars: Vec<char> = text.chars().collect();
    let closing = |from: usize, open: char, close: char| {
        let mut depth = 0usize;
        for (offset, c) in chars[from..].iter().enumerate() {
            if *c == open {
                depth += 1;
            } else if *c == close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return from + offset + 1;
                }
            }
        }
        chars.len()
    };
    let quoted = |from: usize, quote: char, escapes: bool| {
        let mut at = from;
        while let Some(c) = chars.get(at) {
            match *c {
                '\\' if escapes => at += 1,
                c if c == quote => return at + 1,
                _ => {}
            }
            at += 1;
        }
        chars.len()
    };
    let globbed = env.option(Opt::GlobSubst) != Some(false);
    let value = |range: std::ops::Range<usize>| {
        let inner = &chars[range];
        let braced = usize::from(inner.first() == Some(&'{'));
        let flagged = match inner.get(braced) {
            Some('(') => inner
                .iter()
                .position(|c| *c == ')')
                .map_or(inner.len(), |end| end + 1),
            _ => braced,
        };
        let marked = inner[flagged..]
            .iter()
            .take_while(|c| "^=~#+".contains(**c))
            .any(|c| *c == '~');
        let fallback = inner
            .windows(3)
            .any(|three| matches!(three, ['-' | '=' | '+', '~', next] if !"/}\"'".contains(*next)));
        match () {
            () if globbed || marked => '*',
            () if fallback => FALLBACK,
            () => OTHER,
        }
    };
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(c) = chars.get(at).copied() {
        let next = chars.get(at + 1).copied();
        let (end, stands) = match (c, next) {
            ('\\', _) => (at + 2, OTHER),
            ('\'', _) => (quoted(at + 1, '\'', false), OTHER),
            ('"', _) => (quoted(at + 1, '"', true), OTHER),
            ('`', _) => (quoted(at + 1, '`', true), value(at..at)),
            ('$', Some('\'')) => (quoted(at + 2, '\'', true), OTHER),
            ('$', Some('(')) if chars.get(at + 2) == Some(&'(') => {
                (closing(at + 1, '(', ')'), OTHER)
            }
            ('$', Some('(')) => (closing(at + 1, '(', ')'), value(at..at)),
            ('$', Some('[')) => (closing(at + 1, '[', ']'), OTHER),
            ('$', Some('{')) => {
                let end = closing(at + 1, '{', '}');
                (end, value(at + 1..end))
            }
            ('$', _) => {
                let named = |c: &char| c.is_alphanumeric() || *c == '_';
                let flags = chars[at + 1..].iter().take_while(|c| "+#~=^".contains(**c));
                let mut end = at + 1 + flags.count();
                match chars[end..].iter().position(|c| !named(c)) {
                    Some(0) => end += 1,
                    Some(name) => end += name,
                    None => end = chars.len(),
                }
                while chars.get(end) == Some(&'[') {
                    end = closing(end, '[', ']');
                }
                (end, value(at + 1..end))
            }
            ('<' | '>', Some('(')) => (closing(at + 1, '(', ')'), OTHER),
            ('=', Some('(')) if at == 0 => (closing(at + 1, '(', ')'), OTHER),
            _ => (at + 1, c),
        };
        out.push(stands);
        at = end;
    }
    out
}

fn balanced(bare: &[char]) -> bool {
    [('[', ']'), ('(', ')')].iter().all(|(open, close)| {
        let mut depth = 0usize;
        bare.iter().all(|c| {
            if c == open {
                depth += 1;
            } else if c == close {
                match depth.checked_sub(1) {
                    Some(less) => depth = less,
                    None => return false,
                }
            }
            true
        }) && depth == 0
    })
}

// A pattern that ends in a group of glob qualifiers with `N` among them
// names no file without complaint. `N` is that flag when it comes first, or
// among qualifiers that take no argument.
fn null_qualified(bare: &[char], env: &dyn Env) -> bool {
    const PLAIN: &str = "/.@=p*rwxAIERWXsStUGMTDnN-";
    let on = |option| env.option(option);
    let bare_qualifiers = on(Opt::BareGlobQual) == Some(true)
        && on(Opt::KshGlob) == Some(false)
        && on(Opt::ShGlob) == Some(false);
    let Some((&')', rest)) = bare.split_last() else {
        return false;
    };
    let Some(open) = rest.iter().rposition(|c| *c == '(') else {
        return false;
    };
    let group: String = rest[open + 1..].iter().collect();
    let qualifiers = match group.strip_prefix("#q") {
        Some(explicit) if on(Opt::ExtendedGlob) == Some(true) => explicit,
        None if bare_qualifiers && open > 0 => &group,
        _ => return false,
    };
    let flags = qualifiers.split(':').next().unwrap_or_default();
    let first = flags.starts_with('N') && !flags[1..].contains('N');
    first || (flags.contains('N') && flags.chars().all(|c| PLAIN.contains(c)))
}

pub(crate) fn arg(word: &Word, env: &dyn Env) -> Option<String> {
    let mut values = words(word, env)?;
    match values.len() {
        1 => values.pop(),
        _ => None,
    }
}

pub(crate) fn scalar(word: &Word, env: &dyn Env) -> Option<String> {
    Eval::single(env, Context::Scalar, word).map(|field| field.text())
}

pub(crate) fn assigned(word: &Word, env: &dyn Env) -> Option<String> {
    Eval::single(env, Context::Assign, word).map(|field| field.text())
}

pub(crate) fn pattern(word: &Word, env: &dyn Env) -> Option<glob::Pattern> {
    let field = Eval::single(env, Context::Pattern, word)?;
    compile_pattern(&field.chars, env)
}

pub(crate) fn text_pattern(text: &str, env: &dyn Env) -> Option<glob::Pattern> {
    let chars: Vec<Char> = text
        .chars()
        .map(|value| Char {
            value,
            active: true,
        })
        .collect();
    compile_pattern(&chars, env)
}

pub(crate) fn positional(word: &Word) -> Option<usize> {
    let parts = word.parts()?;
    let param = match parts.list.as_slice() {
        [Part::Param(param)] => param,
        [Part::Double(inner)] => match inner.as_slice() {
            [Part::Param(param)] => param,
            _ => return None,
        },
        _ => return None,
    };
    let plain = param.subscript.is_none() && matches!(param.operation, Operation::None);
    let digits = !param.name.is_empty() && param.name.bytes().all(|b| b.is_ascii_digit());
    (plain && digits).then(|| param.name.parse().ok()).flatten()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    Args,
    Scalar,
    Assign,
    Pattern,
}

#[derive(Clone, Copy)]
struct Char {
    value: char,
    active: bool,
}

#[derive(Clone, Default)]
struct Field {
    chars: Vec<Char>,
    kept: bool,
}

impl Field {
    fn literal(text: &str) -> Self {
        let mut field = Self::default();
        field.push_str(text);
        field
    }

    fn push_str(&mut self, text: &str) {
        self.chars.extend(text.chars().map(|value| Char {
            value,
            active: false,
        }));
    }

    fn text(&self) -> String {
        self.chars.iter().map(|c| c.value).collect()
    }
}

enum Generated {
    Literal,
    Matches(Vec<String>),
}

enum Value {
    One(Field),
    Many(Vec<String>, Option<Subscript>),
}

struct Eval<'a> {
    env: &'a dyn Env,
    context: Context,
}

impl Eval<'_> {
    fn single(env: &dyn Env, context: Context, word: &Word) -> Option<Field> {
        let eval = Eval { env, context };
        if let Some(plain) = word.plain() {
            return eval.filename(field(plain)?);
        }
        let mut fields = eval.fields(&word.parts()?.list)?;
        let [field] = fields.as_mut_slice() else {
            return None;
        };
        eval.filename(std::mem::take(field))
    }

    fn generate(&self, field: Field, out: &mut Vec<String>) -> Option<()> {
        let field = self.filename(field)?;
        match self.glob(&field.chars)? {
            Generated::Matches(matches) => out.extend(matches),
            Generated::Literal => out.push(field.text()),
        }
        Some(())
    }

    fn on(&self, option: Opt) -> Option<bool> {
        self.env.option(option)
    }

    fn expanding(&self, braces: &[Brace]) -> Option<bool> {
        let expanding = braces.iter().any(|brace| brace.kind != BraceKind::Literal);
        let classes = braces
            .iter()
            .any(|brace| brace.kind == BraceKind::Literal && brace.end - brace.start > 2);
        let refused = (expanding && self.on(Opt::IgnoreBraces) != Some(false))
            || (classes && self.on(Opt::BraceCcl) != Some(false));
        (!refused).then_some(expanding)
    }

    fn fields(&self, parts: &[Part]) -> Option<Vec<Field>> {
        if let [Part::Double(inner)] = parts
            && let [Part::Param(param)] = inner.as_slice()
            && param.subscript == Some(Subscript::All)
            && self.context == Context::Args
        {
            return self.elements(param);
        }
        let mut fields = vec![Field::default()];
        for (index, part) in parts.iter().enumerate() {
            match part {
                Part::Text { text, .. } => text_into(text, last(&mut fields))?,
                Part::Quoted(text) => {
                    let field = last(&mut fields);
                    field.push_str(text);
                    field.kept = true;
                }
                Part::Double(inner) => {
                    for (index, part) in inner.iter().enumerate() {
                        match part {
                            Part::Quoted(text) => last(&mut fields).push_str(text),
                            Part::Param(param) if !modified(param, inner.get(index + 1)) => {
                                self.param(param, true, &mut fields)?;
                            }
                            _ => return None,
                        }
                    }
                    last(&mut fields).kept = true;
                }
                Part::Param(param) if !modified(param, parts.get(index + 1)) => {
                    self.param(param, false, &mut fields)?;
                }
                Part::Param(_) | Part::Unknown => return None,
            }
        }
        Some(fields)
    }

    fn elements(&self, param: &Param) -> Option<Vec<Field>> {
        if self.on(Opt::KshArrays) != Some(false) {
            return None;
        }
        let elements = match &param.operation {
            Operation::None => match self.lookup(&param.name)? {
                Var::Array(elements) => elements,
                _ => return None,
            },
            Operation::Filter(_) => match self.value(param, true)? {
                Value::Many(elements, _) => elements,
                Value::One(_) => return None,
            },
            _ => return None,
        };
        let fields = elements.iter().map(|element| Field {
            kept: true,
            ..Field::literal(element)
        });
        Some(fields.collect())
    }

    fn lookup(&self, name: &str) -> Option<Var> {
        let mut chars = name.chars();
        let valid = chars
            .next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
            && chars.all(|c| c == '_' || c.is_ascii_alphanumeric());
        let positional = !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit());
        (valid || positional).then(|| self.env.var(name))
    }

    fn param(&self, param: &Param, quoted: bool, fields: &mut Vec<Field>) -> Option<()> {
        let value = self.value(param, quoted)?;
        self.place(value, quoted, fields)
    }

    fn place(&self, value: Value, quoted: bool, fields: &mut Vec<Field>) -> Option<()> {
        match value {
            Value::One(field) => {
                if !quoted {
                    self.unquoted(&field.text())?;
                }
                let target = last(fields);
                target.chars.extend(field.chars);
                target.kept |= field.kept;
            }
            Value::Many(elements, subscript) => {
                let joined = quoted || self.context != Context::Args;
                match (joined, subscript) {
                    (true, Some(Subscript::All)) if quoted => return None,
                    (true, _) => {
                        let value = elements.join(&self.separator()?);
                        if !quoted {
                            self.unquoted(&value)?;
                        }
                        last(fields).push_str(&value);
                    }
                    (false, _) => {
                        if self.on(Opt::RcExpandParam) != Some(false) {
                            return None;
                        }
                        for element in &elements {
                            self.unquoted(element)?;
                        }
                        let mut elements = elements.iter();
                        if let Some(first) = elements.next() {
                            last(fields).push_str(first);
                        }
                        fields.extend(elements.map(|element| Field::literal(element)));
                    }
                }
            }
        }
        Some(())
    }

    fn unquoted(&self, value: &str) -> Option<()> {
        let split = self.context == Context::Args
            && self.on(Opt::ShWordSplit) != Some(false)
            && !value.is_empty()
            && self
                .separators()
                .is_none_or(|ifs| value.contains(|c| ifs.contains(c)));
        let substituted = self.on(Opt::GlobSubst) != Some(false)
            && value.contains([
                '*', '?', '[', ']', '^', '#', '~', '(', ')', '|', '<', '>', '=', '\\',
            ]);
        (!split && !substituted).then_some(())
    }

    fn separators(&self) -> Option<String> {
        match self.env.var("IFS") {
            Var::Scalar(ifs) => Some(ifs),
            Var::Unset => Some(" \t\n\0".to_string()),
            Var::Unknown | Var::Array(_) => None,
        }
    }

    fn separator(&self) -> Option<String> {
        match self.env.var("IFS") {
            Var::Scalar(ifs) => Some(ifs.chars().take(1).collect()),
            Var::Unset => Some(" ".to_string()),
            Var::Unknown | Var::Array(_) => None,
        }
    }

    fn value(&self, param: &Param, quoted: bool) -> Option<Value> {
        let var = self.lookup(&param.name)?;
        let arrays = matches!(var, Var::Array(_)) || param.subscript.is_some();
        if arrays && self.on(Opt::KshArrays) != Some(false) {
            return None;
        }
        match &param.operation {
            Operation::None => self.plain(var, param.subscript),
            Operation::Default { colon, word } => match set(&var, *colon)? {
                true => self.plain(var, param.subscript),
                false => self.operand(word, quoted),
            },
            Operation::Alternate { colon, word } => match set(&var, *colon)? {
                true => self.operand(word, quoted),
                false => Some(Value::One(Field::default())),
            },
            Operation::Modifiers(modifiers) => {
                let value = match (var, param.subscript) {
                    (Var::Scalar(value), None) => value,
                    (Var::Unset, None) if self.on(Opt::Unset) == Some(true) => String::new(),
                    _ => return None,
                };
                Some(Value::One(Field::literal(&modify_all(&value, modifiers)?)))
            }
            Operation::Filter(word) => {
                let eval = Eval {
                    env: self.env,
                    context: Context::Pattern,
                };
                let [field] = <[Field; 1]>::try_from(eval.fields(word)?).ok()?;
                let pattern = compile_pattern(&field.chars, self.env)?;
                let options = glob::MatchOptions {
                    case_sensitive: true,
                    require_literal_separator: false,
                    require_literal_leading_dot: false,
                };
                let kept = |value: &String| !pattern.matches_with(value, options);
                match (var, param.subscript) {
                    (Var::Array(elements), subscript) => Some(Value::Many(
                        elements.into_iter().filter(kept).collect(),
                        subscript,
                    )),
                    (Var::Scalar(value), None) => Some(Value::One(match kept(&value) {
                        true => Field::literal(&value),
                        false => Field::default(),
                    })),
                    (var, subscript) => self.plain(var, subscript),
                }
            }
            Operation::Index(index) => match var {
                Var::Array(elements) => {
                    let found = self.index(&elements, index)?;
                    Some(Value::One(Field::literal(&found.to_string())))
                }
                _ => None,
            },
        }
    }

    // a word that is a pattern to zsh is one the build reads only when it has no pattern characters
    fn index(&self, elements: &[String], index: &Index) -> Option<usize> {
        let mut wanted = String::new();
        for (at, part) in index.word.iter().enumerate() {
            match part {
                Part::Text { text, .. } if !text.contains(SUBSCRIPT_SYNTAX) => {
                    wanted.push_str(text);
                }
                Part::Param(param)
                    if matches!(param.operation, Operation::None)
                        && !modified(param, index.word.get(at + 1)) =>
                {
                    match (self.lookup(&param.name)?, param.subscript) {
                        (Var::Scalar(value), None) => wanted.push_str(&value),
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        let substituted = self.on(Opt::GlobSubst) != Some(false);
        if (!index.exact || substituted) && wanted.contains(PATTERN_SYNTAX) {
            return None;
        }
        let is = |element: &String| *element == wanted;
        Some(match index.last {
            true => elements.iter().rposition(is).map_or(0, |at| at + 1),
            false => elements.iter().position(is).unwrap_or(elements.len()) + 1,
        })
    }

    fn plain(&self, var: Var, subscript: Option<Subscript>) -> Option<Value> {
        match (var, subscript) {
            (Var::Unset, _) if self.on(Opt::Unset) == Some(true) => {
                Some(Value::One(Field::default()))
            }
            (Var::Scalar(value), None) => Some(Value::One(Field::literal(&value))),
            (Var::Array(elements), subscript) => Some(Value::Many(elements, subscript)),
            (Var::Unknown | Var::Unset | Var::Scalar(_), _) => None,
        }
    }

    fn operand(&self, word: &[Part], quoted: bool) -> Option<Value> {
        let mut fields = vec![Field::default()];
        for (index, part) in word.iter().enumerate() {
            match (part, quoted) {
                (Part::Text { text, .. }, false) => text_into(text, last(&mut fields))?,
                (Part::Text { text, .. }, true) if !text.contains(['\\', '\'', '"', '`', '$']) => {
                    let field = last(&mut fields);
                    field.push_str(text);
                    field.kept |= !text.is_empty();
                }
                (Part::Quoted(text), false) => {
                    let field = last(&mut fields);
                    field.push_str(text);
                    field.kept = true;
                }
                (Part::Double(inner), _) => {
                    for part in inner {
                        match part {
                            Part::Quoted(text) => last(&mut fields).push_str(text),
                            Part::Param(param) if matches!(param.operation, Operation::None) => {
                                self.param(param, true, &mut fields)?;
                            }
                            _ => return None,
                        }
                    }
                    last(&mut fields).kept = true;
                }
                (Part::Param(param), _) if !modified(param, word.get(index + 1)) => {
                    match self.value(param, quoted)? {
                        Value::Many(..) if !quoted => return None,
                        value => self.place(value, quoted, &mut fields)?,
                    }
                }
                _ => return None,
            }
        }
        let [field] = fields.as_mut_slice() else {
            return None;
        };
        let field = std::mem::take(field);
        let field = match field.chars.first() {
            Some(Char {
                value: '~',
                active: true,
            }) => self.tilde(field, 0)?,
            _ => field,
        };
        Some(Value::One(field))
    }

    fn filename(&self, field: Field) -> Option<Field> {
        let mut field = match field.chars.first() {
            Some(Char {
                value: '~',
                active: true,
            }) => self.tilde(field, 0)?,
            Some(Char {
                value: '=',
                active: true,
            }) if self.on(Opt::Equals) != Some(false) => return None,
            _ => field,
        };
        match self.context {
            Context::Args => {
                let magic = self.on(Opt::MagicEqualSubst) != Some(false)
                    && field
                        .chars
                        .iter()
                        .skip(1)
                        .position(is_active('='))
                        .is_some_and(|equals| {
                            field.chars[equals + 2..]
                                .iter()
                                .any(|c| is_active('~')(c) || is_active('=')(c))
                        });
                (!magic).then_some(field)
            }
            Context::Assign => {
                let mut index = 0;
                while index + 1 < field.chars.len() {
                    if is_active(':')(&field.chars[index]) {
                        match field.chars[index + 1] {
                            Char {
                                value: '~',
                                active: true,
                            } => field = self.tilde(field, index + 1)?,
                            Char {
                                value: '=',
                                active: true,
                            } if self.on(Opt::Equals) != Some(false) => return None,
                            _ => {}
                        }
                    }
                    index += 1;
                }
                let globbed = field
                    .chars
                    .iter()
                    .any(|c| c.active && matches!(c.value, '*' | '?' | '['));
                (!globbed || self.on(Opt::GlobAssign) == Some(false)).then_some(field)
            }
            Context::Scalar | Context::Pattern => Some(field),
        }
    }

    fn tilde(&self, mut field: Field, at: usize) -> Option<Field> {
        let ends = match field.chars.get(at + 1) {
            None => true,
            Some(c) => is_active('/')(c) || (self.context == Context::Assign && is_active(':')(c)),
        };
        if !ends || self.on(Opt::ShFileExpansion) != Some(false) {
            return None;
        }
        let Var::Scalar(home) = self.env.var("HOME") else {
            return None;
        };
        let home = Field::literal(&home);
        field.chars.splice(at..=at, home.chars);
        Some(field)
    }

    fn glob(&self, chars: &[Char]) -> Option<Generated> {
        let bracket = matches!(chars, [c] if c.value == '[' || c.value == ']');
        if bracket || self.on(Opt::Glob) == Some(false) {
            return Some(Generated::Literal);
        }
        let (chars, null) = match chars.last() {
            Some(last) if is_active(')')(last) => {
                let open = chars.iter().rposition(is_active('('))?;
                let qualifiers: String = chars[open + 1..chars.len() - 1]
                    .iter()
                    .map(|c| c.value)
                    .collect();
                let bare = self.on(Opt::BareGlobQual) == Some(true)
                    && self.on(Opt::KshGlob) == Some(false)
                    && self.on(Opt::ShGlob) == Some(false);
                if qualifiers != "N" || open == 0 || !bare {
                    return None;
                }
                (&chars[..open], true)
            }
            _ => (chars, false),
        };
        specials(chars, self.env)?;
        let wild = chars
            .iter()
            .any(|c| c.active && matches!(c.value, '*' | '?' | '['));
        if !wild && !null {
            return Some(Generated::Literal);
        }
        let defaults = [
            (Opt::Glob, true),
            (Opt::CaseGlob, true),
            (Opt::GlobDots, false),
            (Opt::GlobStarShort, false),
            (Opt::MarkDirs, false),
            (Opt::NumericGlobSort, false),
        ];
        let absolute = chars.first().is_some_and(|c| c.value == '/');
        if !absolute
            || defaults
                .iter()
                .any(|(option, on)| self.on(*option) != Some(*on))
        {
            return None;
        }
        let words = filenames::generated(&parts(chars)?, self.locale().as_ref())?;
        (null || !words.is_empty()).then_some(Generated::Matches(words))
    }

    // the locale the shell matches and sorts under, when what sets it is known
    fn locale(&self) -> Option<Locale> {
        let set = |name: &str| match self.env.var(name) {
            Var::Scalar(value) => Some(Some(value).filter(|value| !value.is_empty())),
            Var::Unset => Some(None),
            Var::Unknown | Var::Array(_) => None,
        };
        let all = set("LC_ALL")?;
        let category = |name: &str| match (&all, set(name)?) {
            (Some(all), _) => Some(all.clone()),
            (None, Some(category)) => Some(category),
            (None, None) => Some(set("LANG")?.unwrap_or_else(|| "C".to_string())),
        };
        Some(Locale {
            collate: category("LC_COLLATE")?,
            ctype: category("LC_CTYPE")?,
        })
    }
}

const PATTERN_SYNTAX: [char; 13] = [
    '*', '?', '[', ']', '^', '#', '~', '(', ')', '|', '<', '>', '\\',
];

const SUBSCRIPT_SYNTAX: [char; 22] = [
    '*', '?', '[', ']', '^', '#', '~', '(', ')', '|', '<', '>', '\\', '\'', '"', '`', '$', ',',
    '{', '}', ' ', '\t',
];

fn specials(chars: &[Char], env: &dyn Env) -> Option<()> {
    let extended = env.option(Opt::ExtendedGlob) != Some(false);
    let special = chars.iter().filter(|c| c.active).any(|c| match c.value {
        '(' | ')' | '|' | '<' | '>' => true,
        '^' | '#' | '~' => extended,
        _ => false,
    });
    (!special).then_some(())
}

fn compile_pattern(chars: &[Char], env: &dyn Env) -> Option<glob::Pattern> {
    specials(chars, env)?;
    glob::Pattern::new(&compile(chars, true)?).ok()
}

fn compile(chars: &[Char], matching: bool) -> Option<String> {
    let mut out = String::new();
    let mut index = 0;
    while let Some(c) = chars.get(index) {
        let doubled = is_active('*')(c) && chars.get(index + 1).is_some_and(is_active('*'));
        match (c.active, c.value) {
            _ if doubled && !matching => return None,
            _ if doubled => {}
            (true, '*' | '?') => out.push(c.value),
            (true, '[') => {
                index = class(chars, index + 1, &mut out)?;
                continue;
            }
            _ => out.push_str(&glob::Pattern::escape(&c.value.to_string())),
        }
        index += 1;
    }
    Some(out)
}

fn class(chars: &[Char], mut index: usize, out: &mut String) -> Option<usize> {
    out.push('[');
    if chars
        .get(index)
        .is_some_and(|c| is_active('!')(c) || is_active('^')(c))
    {
        out.push('!');
        index += 1;
    }
    let first = index;
    loop {
        let c = chars.get(index)?;
        match (c.active, c.value) {
            (true, ']') if index > first => {
                out.push(']');
                return Some(index + 1);
            }
            (true, '[') if chars.get(index + 1).is_some_and(|c| c.value == ':') => return None,
            (true, ']' | '!' | '^' | '\\') | (false, _) => return None,
            (true, value) => out.push(value),
        }
        index += 1;
    }
}

// the pattern as its parts between slashes, each wildcard as zsh is to read it
fn parts(chars: &[Char]) -> Option<Vec<Vec<Piece>>> {
    let mut parts = vec![Vec::new()];
    let mut index = 0;
    while let Some(c) = chars.get(index) {
        let doubled = is_active('*')(c) && chars.get(index + 1).is_some_and(is_active('*'));
        let part = parts.last_mut()?;
        match (c.active, c.value) {
            _ if doubled => return None,
            (_, '/') => parts.push(Vec::new()),
            (true, '*' | '?') => part.push(Piece::Wild(c.value.to_string())),
            (true, '[') => {
                let mut ignored = String::new();
                let end = class(chars, index + 1, &mut ignored)?;
                part.push(Piece::Wild(class_source(&chars[index + 1..end - 1])?));
                index = end;
                continue;
            }
            _ => match part.last_mut() {
                Some(Piece::Text(text)) => text.push(c.value),
                _ => part.push(Piece::Text(c.value.to_string())),
            },
        }
        index += 1;
    }
    Some(parts)
}

// a class `class` accepted, respelled for zsh with all but letters, digits and `-` quoted
fn class_source(members: &[Char]) -> Option<String> {
    let negated = members
        .first()
        .is_some_and(|c| matches!(c.value, '!' | '^'));
    let mut out = String::from(if negated { "[^" } else { "[" });
    for member in &members[usize::from(negated)..] {
        match member.value {
            '/' => return None,
            value if value.is_alphanumeric() || value == '-' => out.push(value),
            value => out.extend(['\\', value]),
        }
    }
    out.push(']');
    Some(out)
}

fn is_active(wanted: char) -> impl Fn(&Char) -> bool {
    move |c| c.active && c.value == wanted
}

fn last(fields: &mut Vec<Field>) -> &mut Field {
    if fields.is_empty() {
        fields.push(Field::default());
    }
    let index = fields.len() - 1;
    &mut fields[index]
}

fn field(plain: Plain) -> Option<Field> {
    match plain {
        Plain::Literal(text) => {
            let mut field = Field::default();
            text_into(text, &mut field)?;
            Some(field)
        }
        Plain::Quoted(text) => Some(Field {
            kept: true,
            ..Field::literal(text)
        }),
    }
}

fn text_into(text: &str, field: &mut Field) -> Option<()> {
    let mut chars = text.chars();
    while let Some(value) = chars.next() {
        match value {
            '\\' => match chars.next()? {
                '\n' => {}
                escaped => field.chars.push(Char {
                    value: escaped,
                    active: false,
                }),
            },
            '\'' | '"' | '`' | '$' => return None,
            _ => field.chars.push(Char {
                value,
                active: true,
            }),
        }
    }
    field.kept |= !text.is_empty();
    Some(())
}

fn modified(param: &Param, next: Option<&Part>) -> bool {
    let Some(Part::Text { text, .. } | Part::Quoted(text)) = next else {
        return false;
    };
    let mut chars = text.chars();
    !param.braced
        && matches!(param.operation, Operation::None | Operation::Index(_))
        && chars.next() == Some(':')
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '&')
}

fn set(var: &Var, colon: bool) -> Option<bool> {
    match var {
        Var::Unknown => None,
        Var::Unset => Some(false),
        Var::Scalar(value) => Some(!(colon && value.is_empty())),
        Var::Array(elements) if colon && elements.iter().all(String::is_empty) => {
            elements.is_empty().then_some(false)
        }
        Var::Array(_) => Some(true),
    }
}

fn expand_braces(list: &[Part], braces: &[Brace]) -> Option<Vec<Vec<Part>>> {
    let expanding = braces
        .iter()
        .filter(|brace| brace.kind != BraceKind::Literal);
    let Some(brace) = expanding.min_by_key(|brace| (brace.start, usize::MAX - brace.end)) else {
        return Some(vec![list.to_vec()]);
    };
    let (before, rest) = cut(list, brace.start, '{')?;
    let (inner, after) = cut(&rest, brace.end - 1, '}')?;
    let inner = strip(inner);
    let after = strip(after);
    let later: Vec<Brace> = braces
        .iter()
        .filter(|other| other.start >= brace.end)
        .copied()
        .collect();
    let choices = match brace.kind {
        BraceKind::List => brace_choices(&inner, brace, braces)?,
        _ => sequence(&inner)?,
    };
    let mut out = Vec::new();
    for (choice, inside) in choices {
        let parts: Vec<Part> = before
            .iter()
            .chain(&choice)
            .chain(&after)
            .cloned()
            .collect();
        let remaining: Vec<Brace> = inside.into_iter().chain(later.iter().copied()).collect();
        out.extend(expand_braces(&parts, &remaining)?);
        if out.len() > ALTERNATIVES {
            return None;
        }
    }
    Some(out)
}

fn cut(list: &[Part], offset: usize, expected: char) -> Option<(Vec<Part>, Vec<Part>)> {
    let index = list.iter().position(|part| match part {
        Part::Text { text, at } => *at <= offset && offset < at + text.len(),
        _ => false,
    })?;
    let Part::Text { text, at } = &list[index] else {
        return None;
    };
    let local = offset - at;
    let tail = text.get(local..)?;
    if !tail.starts_with(expected) {
        return None;
    }
    let mut before = list[..index].to_vec();
    if local > 0 {
        before.push(Part::Text {
            text: text.get(..local)?.to_string(),
            at: *at,
        });
    }
    let mut after = vec![Part::Text {
        text: tail.to_string(),
        at: offset,
    }];
    after.extend_from_slice(&list[index + 1..]);
    Some((before, after))
}

fn strip(mut list: Vec<Part>) -> Vec<Part> {
    if let Some(Part::Text { text, at }) = list.first_mut() {
        text.remove(0);
        *at += 1;
    }
    list
}

type Choice = (Vec<Part>, Vec<Brace>);

const ALTERNATIVES: usize = 4096;

fn brace_choices(inner: &[Part], brace: &Brace, braces: &[Brace]) -> Option<Vec<Choice>> {
    let nested: Vec<Brace> = braces
        .iter()
        .filter(|other| other.start > brace.start && other.end < brace.end)
        .copied()
        .collect();
    let inside = |offset: usize| {
        nested
            .iter()
            .any(|other| other.start <= offset && offset < other.end)
    };
    let mut choices = Vec::new();
    let mut current = Vec::new();
    let mut start = brace.start + 1;
    for part in inner {
        let Part::Text { text, at } = part else {
            current.push(part.clone());
            continue;
        };
        let mut piece = 0;
        let mut chars = text.char_indices();
        while let Some((index, c)) = chars.next() {
            match c {
                '\\' => {
                    chars.next();
                }
                ',' if !inside(at + index) => {
                    current.push(Part::Text {
                        text: text[piece..index].to_string(),
                        at: at + piece,
                    });
                    let within = nested
                        .iter()
                        .filter(|other| other.start >= start && other.end <= at + index)
                        .copied()
                        .collect();
                    choices.push((std::mem::take(&mut current), within));
                    piece = index + 1;
                    start = at + index + 1;
                }
                _ => {}
            }
        }
        current.push(Part::Text {
            text: text[piece..].to_string(),
            at: at + piece,
        });
    }
    let within = nested
        .iter()
        .filter(|other| other.start >= start)
        .copied()
        .collect();
    choices.push((current, within));
    (choices.len() > 1).then_some(choices)
}

fn sequence(inner: &[Part]) -> Option<Vec<Choice>> {
    let [Part::Text { text, .. }] = inner else {
        return None;
    };
    let (from, to) = text.split_once("..")?;
    let number = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        let padded = digits.len() > 1 && digits.starts_with('0');
        let valid = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
        (valid && !padded)
            .then(|| text.parse::<i64>().ok())
            .flatten()
    };
    let (from, to) = (number(from)?, number(to)?);
    if from.abs_diff(to) >= ALTERNATIVES as u64 {
        return None;
    }
    let values: Vec<i64> = match from <= to {
        true => (from..=to).collect(),
        false => (to..=from).rev().collect(),
    };
    let choice = |value: i64| (vec![Part::Quoted(value.to_string())], Vec::new());
    Some(values.into_iter().map(choice).collect())
}

fn modify_all(value: &str, modifiers: &str) -> Option<String> {
    let mut chars = modifiers.chars();
    let mut value = value.to_string();
    while let Some(colon) = chars.next() {
        if colon != ':' {
            return None;
        }
        value = modify(&value, chars.next()?)?;
    }
    (!modifiers.is_empty()).then_some(value)
}

fn modify(value: &str, modifier: char) -> Option<String> {
    Some(match modifier {
        'h' => head(value),
        't' => {
            let trimmed = value.trim_end_matches('/');
            trimmed
                .rfind('/')
                .map_or(trimmed, |slash| &trimmed[slash + 1..])
                .to_string()
        }
        'r' => {
            let start = value.rfind('/').map_or(0, |slash| slash + 1);
            match value[start..].rfind('.') {
                Some(dot) => value[..start + dot].to_string(),
                None => value.to_string(),
            }
        }
        'e' => {
            let start = value.rfind('/').map_or(0, |slash| slash + 1);
            value[start..]
                .rfind('.')
                .map_or_else(String::new, |dot| value[start + dot + 1..].to_string())
        }
        'a' => absolute(value)?,
        'A' => real(value)?,
        'l' if value.is_ascii() => value.to_ascii_lowercase(),
        'u' if value.is_ascii() => value.to_ascii_uppercase(),
        _ => return None,
    })
}

fn head(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b'/' {
        end -= 1;
    }
    while end > 0 && bytes[end - 1] != b'/' {
        end -= 1;
    }
    if end == 0 {
        return if value.starts_with('/') { "/" } else { "." }.to_string();
    }
    let mut slash = end - 1;
    while slash > 0 && bytes[slash - 1] == b'/' {
        slash -= 1;
    }
    if slash == 0 {
        slash = match (bytes.get(1), bytes.get(2)) {
            (Some(b'/'), next) if next != Some(&b'/') => 2,
            _ => 1,
        };
    }
    value[..slash].to_string()
}

fn absolute(value: &str) -> Option<String> {
    if !value.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::from("/");
    for component in Path::new(value).components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
            _ => {}
        }
    }
    Some(out.to_string_lossy().into_owned())
}

fn real(value: &str) -> Option<String> {
    let absolute = absolute(value)?;
    let mut prefix = PathBuf::from(&absolute);
    let mut rest = Vec::new();
    loop {
        if let Ok(mut real) = crate::exec::observe::canonicalize(&prefix) {
            real.extend(rest.iter().rev());
            return real.into_os_string().into_string().ok();
        }
        rest.push(prefix.file_name()?.to_os_string());
        prefix.pop();
    }
}

#[cfg(test)]
#[path = "../../tests/unit/eval/expand_tests.rs"]
mod tests;
