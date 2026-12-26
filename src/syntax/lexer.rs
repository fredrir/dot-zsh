use std::ops::Range;

use super::known::Known;

const RESERVED: &[&str] = &[
    "!",
    "[[",
    "{",
    "}",
    "case",
    "coproc",
    "do",
    "done",
    "elif",
    "else",
    "esac",
    "fi",
    "for",
    "foreach",
    "function",
    "if",
    "nocorrect",
    "repeat",
    "select",
    "then",
    "time",
    "until",
    "while",
    "always",
];

const COMMAND_NEXT: &[&str] = &[
    "!",
    "{",
    "coproc",
    "do",
    "elif",
    "else",
    "if",
    "nocorrect",
    "then",
    "time",
    "until",
    "while",
    "always",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Word {
    pub range: Range<usize>,
    pub command: bool,
    pub plain: bool,
    pub function: bool,
}

pub(crate) fn words(text: &str) -> Option<Vec<Word>> {
    lex(text).map(|lexer| lexer.words)
}

pub(crate) fn value_words(text: &str) -> Option<Vec<Word>> {
    lex(text).and_then(|lexer| lexer.simple.then_some(lexer.words))
}

fn lex(text: &str) -> Option<Lexer<'_>> {
    let mut lexer = Lexer {
        bytes: text.as_bytes(),
        pos: 0,
        words: Vec::new(),
        command: true,
        mode: Mode::Normal,
        cases: 0,
        heredocs: Vec::new(),
        simple: true,
    };
    lexer.run()?;
    Some(lexer)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Cond,
    LoopNames,
    LoopWords { paren: bool },
    CaseWord,
    Pattern { parens: usize },
    FunctionNames,
    Count,
}

struct Lexer<'a> {
    bytes: &'a [u8],
    pos: usize,
    words: Vec<Word>,
    command: bool,
    mode: Mode,
    cases: usize,
    heredocs: Vec<(Vec<u8>, bool)>,
    simple: bool,
}

impl Lexer<'_> {
    fn peek(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn starts_with(&self, prefix: &[u8]) -> bool {
        self.bytes[self.pos..].starts_with(prefix)
    }

    fn separator(&mut self) {
        self.simple = false;
        self.command = true;
        if matches!(
            self.mode,
            Mode::LoopWords { paren: false } | Mode::LoopNames
        ) {
            self.mode = Mode::Normal;
        }
    }

    fn run(&mut self) -> Option<()> {
        while let Some(byte) = self.peek(0) {
            match byte {
                b' ' | b'\t' => self.pos += 1,
                b'\\' if self.peek(1) == Some(b'\n') => self.pos += 2,
                b'\n' => {
                    self.pos += 1;
                    self.heredoc_bodies()?;
                    if self.mode != Mode::Cond {
                        self.separator();
                    }
                }
                b'#' if !matches!(self.mode, Mode::Pattern { parens: 1.. }) => {
                    self.simple = false;
                    while self.peek(0).is_some_and(|byte| byte != b'\n') {
                        self.pos += 1;
                    }
                }
                _ if self.mode == Mode::Cond => self.cond_token()?,
                b';' => {
                    self.pos += 1;
                    if matches!(self.peek(0), Some(b';' | b'&' | b'|')) && self.cases > 0 {
                        self.pos += 1;
                        self.simple = false;
                        self.mode = Mode::Pattern { parens: 0 };
                        self.command = false;
                    } else {
                        self.separator();
                    }
                }
                b'&' if self.peek(1) == Some(b'>') => self.redirection()?,
                b'&' => {
                    self.pos += 1;
                    if matches!(self.peek(0), Some(b'&' | b'!' | b'|')) {
                        self.pos += 1;
                    }
                    self.separator();
                }
                b'|' => {
                    self.pos += 1;
                    if matches!(self.peek(0), Some(b'|' | b'&')) {
                        self.pos += 1;
                    }
                    if !matches!(self.mode, Mode::Pattern { .. }) {
                        self.separator();
                    }
                }
                b'<' | b'>' if self.peek(1) == Some(b'(') => self.word()?,
                b'<' | b'>' => self.redirection()?,
                b'0'..=b'9' if self.fd_redirection() => self.redirection()?,
                b'(' => self.open_paren()?,
                b')' => {
                    self.pos += 1;
                    self.simple = false;
                    match self.mode {
                        Mode::Pattern { parens }
                            if parens > 1 || (parens == 1 && self.pattern_goes_on()) =>
                        {
                            self.mode = Mode::Pattern { parens: parens - 1 };
                        }
                        Mode::Pattern { .. } | Mode::LoopWords { paren: true } => {
                            self.mode = Mode::Normal;
                            self.command = true;
                        }
                        _ => self.command = false,
                    }
                }
                _ => self.word()?,
            }
        }
        (self.heredocs.is_empty() && self.mode != Mode::Cond).then_some(())
    }

    fn fd_redirection(&self) -> bool {
        let digits = self.bytes[self.pos..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        matches!(self.peek(digits), Some(b'<' | b'>')) && self.peek(digits + 1) != Some(b'(')
    }

    fn pattern_goes_on(&self) -> bool {
        let rest = &self.bytes[self.pos..];
        let blanks = rest
            .iter()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count();
        match rest.get(blanks) {
            Some(b')' | b'|') => true,
            Some(byte) => blanks == 0 && !matches!(byte, b'\n' | b';' | b'&' | b'<' | b'>'),
            None => false,
        }
    }

    fn open_paren(&mut self) -> Option<()> {
        self.simple = false;
        let command = self.command && self.mode == Mode::Normal;
        if command && self.starts_with(b"()") {
            self.pos += 2;
            return Some(());
        }
        if self.mode == Mode::LoopNames && self.starts_with(b"((") {
            self.pos = arithmetic_for(self.bytes, self.pos + 2)?;
            self.command = true;
            self.mode = Mode::Normal;
            return Some(());
        }
        if command
            && self.starts_with(b"((")
            && let Opened::Arithmetic(end) = arithmetic(self.bytes, self.pos + 2)?
        {
            self.pos = end;
            self.command = false;
            return Some(());
        }
        match self.mode {
            Mode::Pattern { parens } => {
                self.pos += 1;
                self.mode = Mode::Pattern { parens: parens + 1 };
            }
            Mode::LoopNames => {
                self.pos += 1;
                self.mode = Mode::LoopWords { paren: true };
                self.command = false;
            }
            _ => {
                self.pos += 1;
                self.command = true;
            }
        }
        Some(())
    }

    fn redirection(&mut self) -> Option<()> {
        self.simple = false;
        while self.peek(0).is_some_and(|byte| byte.is_ascii_digit()) {
            self.pos += 1;
        }
        let heredoc = self.starts_with(b"<<") && !self.starts_with(b"<<<");
        let strip = heredoc && self.peek(2) == Some(b'-');
        while matches!(self.peek(0), Some(b'<' | b'>' | b'&' | b'|' | b'!' | b'-')) {
            self.pos += 1;
        }
        if self.bytes[..self.pos].ends_with(b"&-") {
            return Some(());
        }
        while matches!(self.peek(0), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
        let start = self.pos;
        let (end, _) = word_end(self.bytes, start)?;
        if end == start {
            return None;
        }
        if heredoc {
            let delimiter: Vec<u8> = self.bytes[start..end]
                .iter()
                .copied()
                .filter(|byte| !matches!(byte, b'\'' | b'"' | b'\\'))
                .collect();
            self.heredocs.push((delimiter, strip));
        }
        self.pos = end;
        Some(())
    }

    fn heredoc_bodies(&mut self) -> Option<()> {
        for (delimiter, strip) in std::mem::take(&mut self.heredocs) {
            loop {
                let end = self.bytes[self.pos..]
                    .iter()
                    .position(|byte| *byte == b'\n')
                    .map_or(self.bytes.len(), |offset| self.pos + offset);
                let mut line = &self.bytes[self.pos..end];
                if strip {
                    while line.first() == Some(&b'\t') {
                        line = &line[1..];
                    }
                }
                let last = end >= self.bytes.len();
                self.pos = (end + 1).min(self.bytes.len());
                if line == delimiter.as_slice() {
                    break;
                }
                if last {
                    return None;
                }
            }
        }
        Some(())
    }

    fn cond_token(&mut self) -> Option<()> {
        let start = self.pos;
        let (end, plain) = word_end(self.bytes, start)?;
        if end == start {
            self.pos += 1;
            return Some(());
        }
        self.pos = end;
        if &self.bytes[start..end] == b"]]" {
            self.mode = Mode::Normal;
            self.command = false;
            return Some(());
        }
        self.push(start..end, false, plain);
        Some(())
    }

    fn word(&mut self) -> Option<()> {
        let start = self.pos;
        let (end, plain) = word_end(self.bytes, start)?;
        if end == start {
            return None;
        }
        self.pos = end;
        let text = &self.bytes[start..end];
        let name = std::str::from_utf8(text).ok()?;
        match self.mode {
            Mode::LoopNames => {
                if name == "in" {
                    self.mode = Mode::LoopWords { paren: false };
                }
                return Some(());
            }
            Mode::FunctionNames => {
                if name == "{" || self.skip_parens() {
                    self.mode = Mode::Normal;
                    self.command = true;
                }
                return Some(());
            }
            Mode::Count => {
                self.mode = Mode::Normal;
                self.command = true;
                return Some(());
            }
            Mode::CaseWord => {
                if name == "in" {
                    self.mode = Mode::Pattern { parens: 0 };
                    self.command = false;
                } else {
                    self.push(start..end, false, plain);
                }
                return Some(());
            }
            Mode::Pattern { .. } if name == "esac" => {
                self.cases = self.cases.saturating_sub(1);
                self.mode = Mode::Normal;
                self.command = false;
                return Some(());
            }
            Mode::Pattern { parens: 1.. } => return Some(()),
            Mode::Pattern { .. } | Mode::LoopWords { .. } => {
                self.push(start..end, false, plain);
                return Some(());
            }
            Mode::Normal | Mode::Cond => {}
        }
        if plain && name == "}" {
            self.simple = false;
            self.command = false;
            return Some(());
        }
        if self.command && plain && reserved(name) {
            self.simple = false;
            self.reserved(name);
            return Some(());
        }
        if self.command && assignment(text) {
            self.simple = false;
            if self.peek(0) == Some(b'(') {
                self.pos = balanced(self.bytes, self.pos)?;
            }
            return Some(());
        }
        if self.command && plain && self.skip_parens() {
            self.simple = false;
            self.words.push(Word {
                range: start..end,
                command: true,
                plain,
                function: true,
            });
            return Some(());
        }
        self.push(start..end, self.command, plain);
        self.command = false;
        Some(())
    }

    fn push(&mut self, range: Range<usize>, command: bool, plain: bool) {
        self.words.push(Word {
            range,
            command,
            plain,
            function: false,
        });
    }

    fn reserved(&mut self, name: &str) {
        self.command = COMMAND_NEXT.contains(&name);
        match name {
            "for" | "foreach" | "select" => self.mode = Mode::LoopNames,
            "case" => {
                self.cases += 1;
                self.mode = Mode::CaseWord;
            }
            "function" => self.mode = Mode::FunctionNames,
            "repeat" => self.mode = Mode::Count,
            "[[" => self.mode = Mode::Cond,
            "esac" => self.cases = self.cases.saturating_sub(1),
            _ => {}
        }
    }

    fn skip_parens(&mut self) -> bool {
        let mut at = self.pos;
        while matches!(self.bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
        if self.bytes[at..].starts_with(b"()") {
            self.pos = at + 2;
            return true;
        }
        false
    }
}

/// Whether zsh reads the word as a reserved one where a command may start.
pub(crate) fn reserved(name: &str) -> bool {
    RESERVED.contains(&name) || Known::parse(name).is_some_and(Known::declares)
}

fn assignment(text: &[u8]) -> bool {
    let name = text
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
        .count();
    if name == 0 || text[0].is_ascii_digit() {
        return false;
    }
    let mut rest = &text[name..];
    if rest.first() == Some(&b'[') {
        let Some(close) = rest.iter().position(|byte| *byte == b']') else {
            return false;
        };
        rest = &rest[close + 1..];
    }
    rest.starts_with(b"=") || rest.starts_with(b"+=")
}

fn word_end(bytes: &[u8], start: usize) -> Option<(usize, bool)> {
    let mut pos = start;
    let mut plain = true;
    let mut special = false;
    while let Some(&byte) = bytes.get(pos) {
        match byte {
            b'<' | b'>' if bytes.get(pos + 1) == Some(&b'(') => {
                plain = false;
                pos = balanced(bytes, pos + 1)?;
            }
            b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b')' | b'<' | b'>' => break,
            b'(' if pos == start || bytes.get(pos + 1) == Some(&b')') => break,
            b'(' => {
                plain = false;
                pos = balanced(bytes, pos)?;
            }
            b'\\' => {
                plain = false;
                pos += 2;
            }
            b'\'' => {
                plain = false;
                pos += 1 + bytes[pos + 1..].iter().position(|byte| *byte == b'\'')? + 1;
            }
            b'"' => {
                plain = false;
                pos = double_quoted(bytes, pos)?;
            }
            b'`' => {
                plain = false;
                pos = backquoted(bytes, pos)?;
            }
            b'$' => {
                plain = false;
                pos = dollar(bytes, pos)?;
            }
            b'*' | b'?' | b'[' | b']' | b'{' | b'}' | b'=' | b'~' | b'#' | b'^' | b'!' => {
                special = true;
                pos += 1;
            }
            _ => pos += 1,
        }
    }
    let end = pos.min(bytes.len());
    let reserved = matches!(&bytes[start..end], b"{" | b"}" | b"!" | b"[[" | b"]]");
    Some((end, plain && (!special || reserved)))
}

enum Read {
    End(usize),
    Bad,
    Eof,
}

enum Opened {
    Arithmetic(usize),
    Subshell,
}

// zsh's cmd_or_math: `((` opens arithmetic only when its text up to the unmatched `)` is followed by another `)`
fn arithmetic(bytes: &[u8], start: usize) -> Option<Opened> {
    match double_quoted_to(bytes, start, b')') {
        Read::End(at) if bytes.get(at + 1) == Some(&b')') => Some(Opened::Arithmetic(at + 2)),
        Read::End(_) | Read::Bad => Some(Opened::Subshell),
        Read::Eof => None,
    }
}

fn arithmetic_for(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    for end in *b";;)" {
        match double_quoted_to(bytes, pos, end) {
            Read::End(at) => pos = at + 1,
            Read::Bad | Read::Eof => return None,
        }
    }
    (bytes.get(pos) == Some(&b')')).then_some(pos + 1)
}

// zsh's dquote_parse, which reads arithmetic too: there quotes count only inside `${...}` and backquotes
fn double_quoted_to(bytes: &[u8], start: usize, end: u8) -> Read {
    let math = end != b'"';
    let mut pos = start;
    let (mut parens, mut brackets, mut braces, mut tick) = (0i32, 0i32, 0usize, 0u8);
    let mut pending = None;
    loop {
        let byte = match pending.take() {
            Some(byte) => byte,
            None => {
                let Some(&byte) = bytes.get(pos) else {
                    return Read::Eof;
                };
                let open = braces > 0 || tick > 0 || (math && (parens > 0 || brackets > 0));
                if byte == end && !open {
                    return Read::End(pos);
                }
                pos += 1;
                byte
            }
        };
        let counted = !math || braces == 0;
        match byte {
            b'\\' => {
                let Some(&next) = bytes.get(pos) else {
                    return Read::Eof;
                };
                pos += 1;
                let escaped = matches!(next, b'\n' | b'$' | b'\\' | b'`')
                    || next == end
                    || (next == b'}' && tick == 0 && braces > 0)
                    || (end == b']' && matches!(next, b'[' | b']' | b'(' | b')' | b'{' | b'}'));
                if !escaped {
                    pending = Some(next);
                }
            }
            b'$' if tick == 0 => match bytes.get(pos) {
                Some(b'(') => match substitution(bytes, pos) {
                    Some(after) => pos = after,
                    None => return Read::Eof,
                },
                Some(b'[') => match double_quoted_to(bytes, pos + 1, b']') {
                    Read::End(at) => pos = at + 1,
                    other => return other,
                },
                Some(b'{') => {
                    pos += 1;
                    braces += 1;
                }
                Some(b'$') => pos += 1,
                _ => {}
            },
            b'}' if tick == 0 && braces > 0 => braces -= 1,
            b'`' => tick = u8::from(tick == 0),
            b'\'' if tick > 0 => tick = if tick == 1 { 2 } else { 1 },
            b'(' if counted => parens += 1,
            b'[' if counted => brackets += 1,
            b')' | b']' if counted => {
                let depth = if byte == b')' {
                    &mut parens
                } else {
                    &mut brackets
                };
                if math && *depth == 0 {
                    return Read::Bad;
                }
                *depth -= 1;
            }
            b'"' if tick == 0 && braces > 0 => match double_quoted_to(bytes, pos, b'"') {
                Read::End(at) => pos = at + 1,
                other => return other,
            },
            _ => {}
        }
    }
}

fn substitution(bytes: &[u8], open: usize) -> Option<usize> {
    if bytes.get(open + 1) == Some(&b'(')
        && let Opened::Arithmetic(end) = arithmetic(bytes, open + 2)?
    {
        return Some(end);
    }
    balanced(bytes, open)
}

fn balanced(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = open;
    while let Some(&byte) = bytes.get(pos) {
        match byte {
            b'(' => {
                depth += 1;
                pos += 1;
            }
            b')' => {
                depth -= 1;
                pos += 1;
                if depth == 0 {
                    return Some(pos);
                }
            }
            b'\\' => pos += 2,
            b'\'' => pos += 1 + bytes[pos + 1..].iter().position(|byte| *byte == b'\'')? + 1,
            b'"' => pos = double_quoted(bytes, pos)?,
            b'`' => pos = backquoted(bytes, pos)?,
            b'$' if bytes.get(pos + 1) == Some(&b'\'') => pos = dollar(bytes, pos)?,
            _ => pos += 1,
        }
    }
    None
}

fn double_quoted(bytes: &[u8], open: usize) -> Option<usize> {
    let mut pos = open + 1;
    while let Some(&byte) = bytes.get(pos) {
        match byte {
            b'"' => return Some(pos + 1),
            b'\\' => pos += 2,
            b'`' => pos = backquoted(bytes, pos)?,
            b'$' => pos = dollar(bytes, pos)?,
            _ => pos += 1,
        }
    }
    None
}

fn backquoted(bytes: &[u8], open: usize) -> Option<usize> {
    let mut pos = open + 1;
    while let Some(&byte) = bytes.get(pos) {
        match byte {
            b'`' => return Some(pos + 1),
            b'\\' => pos += 2,
            _ => pos += 1,
        }
    }
    None
}

fn dollar(bytes: &[u8], at: usize) -> Option<usize> {
    match bytes.get(at + 1) {
        Some(b'\'') => {
            let mut pos = at + 2;
            while let Some(&byte) = bytes.get(pos) {
                match byte {
                    b'\\' => pos += 2,
                    b'\'' => return Some(pos + 1),
                    _ => pos += 1,
                }
            }
            None
        }
        Some(b'(') => substitution(bytes, at + 1),
        Some(b'{') => {
            let mut depth = 0usize;
            let mut pos = at + 1;
            while let Some(&byte) = bytes.get(pos) {
                match byte {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(pos + 1);
                        }
                    }
                    b'\\' => pos += 1,
                    b'\'' => {
                        pos += bytes[pos + 1..].iter().position(|byte| *byte == b'\'')? + 1;
                    }
                    b'"' => pos = double_quoted(bytes, pos)? - 1,
                    b'`' => pos = backquoted(bytes, pos)? - 1,
                    b'$' if bytes.get(pos + 1) == Some(&b'(') => {
                        pos = balanced(bytes, pos + 1)? - 1;
                    }
                    _ => {}
                }
                pos += 1;
            }
            None
        }
        _ => Some(at + 1),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/syntax/lexer_tests.rs"]
mod tests;
