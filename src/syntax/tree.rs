//! dot-zsh's own syntax tree, built from the parser's tree by `shucked::parse`.

use std::borrow::Cow;
use std::ops::{Deref, DerefMut, Range};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(crate) struct Word {
    text: String,
    shape: Shape,
    expansions: Option<Box<Expansions>>,
}

#[derive(Debug, Clone)]
pub(super) enum Shape {
    Unparsed,
    Literal,
    Quoted,
    Parts(Arc<Parts>),
}

#[derive(Clone, Copy)]
pub(crate) enum Plain<'a> {
    Literal(&'a str),
    Quoted(&'a str),
}

impl Word {
    pub(super) fn new(text: impl Into<String>) -> Self {
        Self::expanded(text, Expansions::default())
    }

    pub(super) fn expanded(text: impl Into<String>, expansions: Expansions) -> Self {
        Self {
            text: text.into(),
            shape: Shape::Unparsed,
            expansions: (!expansions.is_empty()).then(|| Box::new(expansions)),
        }
    }

    fn parsed(text: impl Into<String>, parts: Parts) -> Self {
        Self::new(text).shaped(Shape::Parts(Arc::new(parts)))
    }

    pub(super) fn shaped(self, shape: Shape) -> Self {
        Self { shape, ..self }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn expansions(&self) -> &Expansions {
        static NONE: Expansions = Expansions {
            substitutions: Vec::new(),
            processes: Vec::new(),
            zero_refs: Vec::new(),
            command_refs: Vec::new(),
            assigned: Vec::new(),
        };
        self.expansions.as_deref().unwrap_or(&NONE)
    }

    pub(super) fn into_expansions(self) -> Expansions {
        self.expansions
            .map(|expansions| *expansions)
            .unwrap_or_default()
    }

    pub(crate) fn plain(&self) -> Option<Plain<'_>> {
        match self.shape {
            Shape::Literal => Some(Plain::Literal(&self.text)),
            Shape::Quoted => Some(Plain::Quoted(self.text.get(1..self.text.len() - 1)?)),
            Shape::Unparsed | Shape::Parts(_) => None,
        }
    }

    pub(crate) fn parts(&self) -> Option<Cow<'_, Parts>> {
        let part = match self.plain() {
            Some(Plain::Literal(text)) => Part::Text {
                text: text.to_string(),
                at: 0,
            },
            Some(Plain::Quoted(text)) => Part::Quoted(text.to_string()),
            None => {
                return match &self.shape {
                    Shape::Parts(parts) => Some(Cow::Borrowed(parts)),
                    _ => None,
                };
            }
        };
        Some(Cow::Owned(Parts {
            list: vec![part],
            braces: Vec::new(),
        }))
    }

    pub(crate) fn split_at_equals(&self) -> Option<(Word, Word)> {
        let parts = self.parts()?;
        let (index, text, at, offset) =
            parts
                .list
                .iter()
                .enumerate()
                .find_map(|(index, part)| match part {
                    Part::Text { text, at } => Some((index, text, *at, unescaped(text, '=')?)),
                    _ => None,
                })?;
        let split = at + offset;
        let piece = |text: &str, at| {
            (!text.is_empty()).then(|| Part::Text {
                text: text.to_string(),
                at,
            })
        };
        let name = parts.list[..index]
            .iter()
            .cloned()
            .chain(piece(&text[..offset], at));
        let value = piece(&text[offset + 1..], split + 1)
            .into_iter()
            .chain(parts.list[index + 1..].iter().cloned());
        let braces = |range: Range<usize>| {
            parts
                .braces
                .iter()
                .filter(|brace| range.contains(&brace.start))
                .copied()
                .collect()
        };
        Some((
            Word::parsed(
                self.text.get(..split)?,
                Parts {
                    list: name.collect(),
                    braces: braces(0..split),
                },
            ),
            Word::parsed(
                self.text.get(split + 1..)?,
                Parts {
                    list: value.collect(),
                    braces: braces(split + 1..usize::MAX),
                },
            ),
        ))
    }
}

impl AsRef<str> for Word {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

fn unescaped(text: &str, wanted: char) -> Option<usize> {
    let mut chars = text.char_indices();
    while let Some((index, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            _ if c == wanted => return Some(index),
            _ => {}
        }
    }
    None
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Expansions {
    pub substitutions: Vec<Substitution>,
    pub processes: Vec<Program>,
    pub zero_refs: Vec<ZeroRef>,
    /// Each expansion of an element of `commands`, from its `$` to its end.
    pub command_refs: Vec<Range<usize>>,
    pub assigned: Vec<Assigned>,
}

impl Expansions {
    fn is_empty(&self) -> bool {
        self.substitutions.is_empty()
            && self.processes.is_empty()
            && self.zero_refs.is_empty()
            && self.command_refs.is_empty()
            && self.assigned.is_empty()
    }

    pub(super) fn extend(&mut self, other: Expansions) {
        self.substitutions.extend(other.substitutions);
        self.processes.extend(other.processes);
        self.zero_refs.extend(other.zero_refs);
        self.command_refs.extend(other.command_refs);
        self.assigned.extend(other.assigned);
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Substitution {
    pub range: Range<usize>,
    pub inner: Range<usize>,
    pub quoted: bool,
    pub in_param: bool,
    pub body: Program,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZeroForm {
    Name,
    Prompt { file: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ZeroRef {
    pub range: Range<usize>,
    pub form: ZeroForm,
    pub in_param: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Assigned {
    Name(String),
    Dynamic,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Parts {
    pub list: Vec<Part>,
    pub braces: Vec<Brace>,
}

#[derive(Debug, Clone)]
pub(crate) enum Part {
    Text { text: String, at: usize },
    Quoted(String),
    Double(Vec<Part>),
    Param(Box<Param>),
    Unknown,
}

#[derive(Debug, Clone)]
pub(crate) struct Param {
    pub name: String,
    pub braced: bool,
    pub subscript: Option<Subscript>,
    pub operation: Operation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Subscript {
    All,
    Joined,
}

#[derive(Debug, Clone)]
pub(crate) enum Operation {
    None,
    Default { colon: bool, word: Vec<Part> },
    Alternate { colon: bool, word: Vec<Part> },
    Modifiers(String),
    Filter(Vec<Part>),
    Index(Index),
}

#[derive(Debug, Clone)]
pub(crate) struct Index {
    pub last: bool,
    pub exact: bool,
    pub word: Vec<Part>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Brace {
    pub start: usize,
    pub end: usize,
    pub kind: BraceKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BraceKind {
    List,
    Sequence,
    Literal,
}

#[derive(Debug, Clone)]
pub(crate) struct Program {
    pub lists: Lists,
}

/// The lists of a program, which its clones share until one changes them.
#[derive(Debug, Clone, Default)]
pub(crate) struct Lists(Arc<Vec<List>>);

impl Deref for Lists {
    type Target = Vec<List>;

    fn deref(&self) -> &Vec<List> {
        &self.0
    }
}

impl DerefMut for Lists {
    fn deref_mut(&mut self) -> &mut Vec<List> {
        Arc::make_mut(&mut self.0)
    }
}

impl From<Vec<List>> for Lists {
    fn from(lists: Vec<List>) -> Self {
        Self(Arc::new(lists))
    }
}

impl FromIterator<List> for Lists {
    fn from_iter<I: IntoIterator<Item = List>>(lists: I) -> Self {
        Self(Arc::new(lists.into_iter().collect()))
    }
}

impl IntoIterator for Lists {
    type Item = List;
    type IntoIter = std::vec::IntoIter<List>;

    fn into_iter(self) -> Self::IntoIter {
        Arc::unwrap_or_clone(self.0).into_iter()
    }
}

impl<'a> IntoIterator for &'a Lists {
    type Item = &'a List;
    type IntoIter = std::slice::Iter<'a, List>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct List {
    pub sublist: Sublist,
    pub background: bool,
    pub disown: bool,
    pub span: Range<usize>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Sublist {
    pub pipe: Pipe,
    pub next: Option<(Logic, Box<Sublist>)>,
    pub negated: bool,
    pub coproc: bool,
    pub start: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Logic {
    And,
    Or,
}

#[derive(Debug, Clone)]
pub(crate) struct Pipe {
    pub command: Command,
    pub next: Option<Box<Pipe>>,
    pub stderr: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum Command {
    Simple(Simple),
    Subshell(Program),
    Group(Program),
    For(For),
    Case(Case),
    If(If),
    While(While),
    Repeat(Repeat),
    Function(Function),
    Time(Option<Box<Sublist>>),
    Cond(Cond),
    Arith(Word),
    Try(Try),
    Redirected(Box<Command>, Vec<Redirect>),
}

#[derive(Debug, Clone)]
pub(crate) struct Simple {
    pub assigns: Vec<Assign>,
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
    pub control: Option<Control>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Control {
    pub flow: Flow,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flow {
    Return,
    Exit,
    Break,
    Continue,
    Exec,
}

#[derive(Debug, Clone)]
pub(crate) struct Assign {
    pub name: Word,
    pub value: Value,
    pub append: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum Value {
    Scalar(Word),
    Array(Vec<Word>),
}

#[derive(Debug, Clone)]
pub(crate) struct Redirect {
    pub kind: RedirectKind,
    pub fd: i32,
    pub target: Word,
    pub heredoc: Option<Heredoc>,
    pub variable: Option<Word>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RedirectKind {
    Write,
    Clobber,
    Append,
    AppendClobber,
    Read,
    ReadWrite,
    Heredoc,
    HeredocDash,
    Herestring,
    DupIn,
    DupOut,
    ErrWrite,
    ErrClobber,
    ErrAppend,
    ErrAppendClobber,
}

#[derive(Debug, Clone)]
pub(crate) struct Heredoc {
    pub body: Word,
    pub terminator: Word,
    pub quoted: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct For {
    pub vars: Vec<Word>,
    pub list: ForList,
    pub body: Program,
    pub select: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum ForList {
    Words(Vec<Word>),
    Arithmetic { init: Word, cond: Word, step: Word },
    Positional,
}

#[derive(Debug, Clone)]
pub(crate) struct Case {
    pub word: Word,
    pub arms: Vec<Arm>,
}

#[derive(Debug, Clone)]
pub(crate) struct Arm {
    pub patterns: Vec<Word>,
    pub body: Program,
    pub end: ArmEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArmEnd {
    Break,
    FallThrough,
    TestNext,
}

#[derive(Debug, Clone)]
pub(crate) struct If {
    pub cond: Program,
    pub then: Program,
    pub elif: Vec<(Program, Program)>,
    pub else_: Option<Program>,
}

#[derive(Debug, Clone)]
pub(crate) struct While {
    pub cond: Program,
    pub body: Program,
    pub until: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Repeat {
    pub count: Word,
    pub body: Program,
}

#[derive(Debug, Clone)]
pub(crate) struct Function {
    pub names: Vec<Word>,
    pub arguments: Option<Vec<Word>>,
    pub body: Program,
}

impl Function {
    pub(crate) fn is_anonymous(&self) -> bool {
        self.arguments.is_some()
    }

    /// Whether an argument of an anonymous function may ask the prompt for a name:
    /// zsh expands it where the function stands, not inside it.
    pub(crate) fn prompted_from_outside(&self) -> bool {
        let arguments = self.arguments.iter().flatten();
        arguments.into_iter().any(|word| word.text().contains('%'))
    }

    pub(crate) fn fingerprint(&self) -> u64 {
        fingerprint(&self.body.lists)
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Cond {
    Not(Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    Or(Box<Cond>, Box<Cond>),
    Unary(Word, Word),
    Binary(Word, Word, Word),
    Regex(Word, Word),
    Module(Word, Vec<Word>),
}

#[derive(Debug, Clone)]
pub(crate) struct Try {
    pub body: Program,
    pub always: Program,
}

impl List {
    pub(crate) fn of(command: Command) -> List {
        List {
            sublist: Sublist {
                pipe: Pipe {
                    command,
                    next: None,
                    stderr: false,
                },
                next: None,
                negated: false,
                coproc: false,
                start: 0,
            },
            background: false,
            disown: false,
            span: 0..0,
            line: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    Words,
    Shape,
}

// a canonical text of the parts two trees are compared on: spans, lines and comments are left out
struct Encoder {
    out: String,
    compare: Compare,
}

impl Encoder {
    fn encode(compare: Compare, write: impl FnOnce(&mut Self)) -> String {
        let mut encoder = Self {
            out: String::new(),
            compare,
        };
        write(&mut encoder);
        encoder.out
    }

    fn tag(&mut self, tag: &str) {
        self.out.push_str(tag);
        self.out.push(' ');
    }

    fn flag(&mut self, value: bool) {
        self.out.push(if value { '1' } else { '0' });
    }

    fn count(&mut self, count: usize) {
        self.out.push_str(&count.to_string());
        self.out.push(':');
    }

    fn word(&mut self, word: &Word) {
        if self.compare == Compare::Words {
            self.count(word.text.len());
            self.out.push_str(&word.text);
        }
        self.out.push('w');
    }

    fn words(&mut self, words: &[Word]) {
        self.count(words.len());
        for word in words {
            self.word(word);
        }
    }

    fn program(&mut self, program: &Program) {
        self.lists(&program.lists);
    }

    fn lists(&mut self, lists: &[List]) {
        self.count(lists.len());
        for list in lists {
            self.sublist(&list.sublist);
            self.flag(list.background);
            self.flag(list.disown);
        }
    }

    fn sublist(&mut self, sublist: &Sublist) {
        self.tag("sublist");
        self.pipe(&sublist.pipe);
        self.flag(sublist.negated);
        self.flag(sublist.coproc);
        match &sublist.next {
            None => self.tag("end"),
            Some((logic, next)) => {
                match (self.compare, logic) {
                    (Compare::Shape, _) => self.tag("then"),
                    (Compare::Words, Logic::And) => self.tag("and"),
                    (Compare::Words, Logic::Or) => self.tag("or"),
                }
                self.sublist(next);
            }
        }
    }

    fn pipe(&mut self, pipe: &Pipe) {
        self.command(&pipe.command);
        self.flag(pipe.stderr);
        match &pipe.next {
            None => self.tag("end"),
            Some(next) => {
                self.tag("pipe");
                self.pipe(next);
            }
        }
    }

    fn command(&mut self, command: &Command) {
        match command {
            Command::Simple(simple) => self.simple(simple),
            Command::Subshell(body) => {
                self.tag("subshell");
                self.program(body);
            }
            Command::Group(body) => {
                self.tag("group");
                self.program(body);
            }
            Command::For(node) => self.for_loop(node),
            Command::Case(node) => {
                self.tag("case");
                self.word(&node.word);
                self.count(node.arms.len());
                for arm in &node.arms {
                    self.words(&arm.patterns);
                    self.program(&arm.body);
                    if self.compare == Compare::Words {
                        self.tag(match arm.end {
                            ArmEnd::Break => "break",
                            ArmEnd::FallThrough => "fall",
                            ArmEnd::TestNext => "next",
                        });
                    }
                }
            }
            Command::If(node) => {
                self.tag("if");
                self.program(&node.cond);
                self.program(&node.then);
                self.count(node.elif.len());
                for (cond, body) in &node.elif {
                    self.program(cond);
                    self.program(body);
                }
                match &node.else_ {
                    None => self.tag("fi"),
                    Some(body) => {
                        self.tag("else");
                        self.program(body);
                    }
                }
            }
            Command::While(node) => {
                self.tag(if node.until { "until" } else { "while" });
                self.program(&node.cond);
                self.program(&node.body);
            }
            Command::Repeat(node) => {
                self.tag("repeat");
                self.word(&node.count);
                self.program(&node.body);
            }
            Command::Function(node) => {
                match &node.arguments {
                    Some(arguments) => {
                        self.tag("anonymous");
                        self.words(arguments);
                    }
                    None => {
                        self.tag("function");
                        self.words(&node.names);
                    }
                }
                self.program(&node.body);
            }
            Command::Time(timed) => {
                self.tag("time");
                match timed {
                    None => self.tag("none"),
                    Some(sublist) => self.sublist(sublist),
                }
            }
            Command::Cond(cond) => {
                self.tag("cond");
                self.cond(cond);
            }
            Command::Arith(expr) => {
                self.tag("arith");
                self.word(expr);
            }
            Command::Try(node) => {
                self.tag("try");
                self.program(&node.body);
                self.program(&node.always);
            }
            Command::Redirected(inner, redirects) => {
                self.tag("redirected");
                self.command(inner);
                self.redirects(redirects);
            }
        }
    }

    fn simple(&mut self, simple: &Simple) {
        self.tag("simple");
        self.count(simple.assigns.len());
        for assign in &simple.assigns {
            self.word(&assign.name);
            self.flag(assign.append);
            match &assign.value {
                Value::Scalar(value) => {
                    self.tag("scalar");
                    self.word(value);
                }
                Value::Array(values) => {
                    self.tag("array");
                    self.words(values);
                }
            }
        }
        if self.compare == Compare::Words {
            self.words(&simple.words);
        }
        self.redirects(&simple.redirects);
    }

    fn redirects(&mut self, redirects: &[Redirect]) {
        self.count(redirects.len());
        for redirect in redirects {
            if self.compare == Compare::Words {
                self.tag(&format!("{:?}", redirect.kind));
            }
            self.count(usize::try_from(redirect.fd).unwrap_or(usize::MAX));
            self.word(&redirect.target);
            match &redirect.heredoc {
                None => self.tag("none"),
                Some(heredoc) => {
                    self.tag("heredoc");
                    self.word(&heredoc.body);
                    self.word(&heredoc.terminator);
                    self.flag(heredoc.quoted);
                }
            }
            match &redirect.variable {
                None => self.tag("none"),
                Some(variable) => self.word(variable),
            }
        }
    }

    fn for_loop(&mut self, node: &For) {
        self.tag(if node.select { "select" } else { "for" });
        self.words(&node.vars);
        match &node.list {
            ForList::Words(words) => {
                self.tag("in");
                self.words(words);
            }
            ForList::Arithmetic { init, cond, step } => {
                self.tag("arithmetic");
                self.word(init);
                self.word(cond);
                self.word(step);
            }
            ForList::Positional => self.tag("positional"),
        }
        self.program(&node.body);
    }

    fn cond(&mut self, cond: &Cond) {
        match cond {
            Cond::Not(inner) => {
                self.tag("not");
                self.cond(inner);
            }
            Cond::And(left, right) => {
                self.tag("and");
                self.cond(left);
                self.cond(right);
            }
            Cond::Or(left, right) => {
                self.tag("or");
                self.cond(left);
                self.cond(right);
            }
            Cond::Unary(operator, operand) => {
                self.tag("unary");
                self.word(operator);
                self.word(operand);
            }
            Cond::Binary(left, operator, right) => {
                self.tag("binary");
                self.word(left);
                self.word(operator);
                self.word(right);
            }
            Cond::Regex(left, right) => {
                self.tag("regex");
                self.word(left);
                self.word(right);
            }
            Cond::Module(name, operands) => {
                self.tag("module");
                self.word(name);
                self.words(operands);
            }
        }
    }
}

pub(crate) fn fingerprint(lists: &[List]) -> u64 {
    super::script::hash(&Encoder::encode(Compare::Words, |encoder| {
        encoder.lists(lists);
    }))
}

pub(crate) fn same_shape(left: &[List], right: &[List]) -> bool {
    let encode = |lists| Encoder::encode(Compare::Shape, |encoder| encoder.lists(lists));
    encode(left) == encode(right)
}

pub(super) fn same_simple(left: &Simple, right: &Simple) -> bool {
    let encode = |simple| Encoder::encode(Compare::Words, |encoder| encoder.simple(simple));
    encode(left) == encode(right)
}

pub(super) fn words_outside_functions<'a>(lists: &'a [List], visit: &mut dyn FnMut(&'a Word)) {
    lists_words(lists, false, visit);
}

pub(super) fn all_words<'a>(lists: &'a [List], visit: &mut dyn FnMut(&'a Word)) {
    lists_words(lists, true, visit);
}

fn lists_words<'a>(lists: &'a [List], functions: bool, visit: &mut dyn FnMut(&'a Word)) {
    for list in lists {
        sublist_words(&list.sublist, functions, visit);
    }
}

fn sublist_words<'a>(sublist: &'a Sublist, functions: bool, visit: &mut dyn FnMut(&'a Word)) {
    let mut pipe = Some(&sublist.pipe);
    while let Some(stage) = pipe {
        command_words(&stage.command, functions, visit);
        pipe = stage.next.as_deref();
    }
    if let Some((_, next)) = &sublist.next {
        sublist_words(next, functions, visit);
    }
}

pub(super) fn simple_words<'a>(simple: &'a Simple, visit: &mut dyn FnMut(&'a Word)) {
    for assign in &simple.assigns {
        visit(&assign.name);
        match &assign.value {
            Value::Scalar(value) => visit(value),
            Value::Array(values) => values.iter().for_each(&mut *visit),
        }
    }
    simple.words.iter().for_each(&mut *visit);
    redirect_words(&simple.redirects, visit);
}

fn redirect_words<'a>(redirects: &'a [Redirect], visit: &mut dyn FnMut(&'a Word)) {
    for redirect in redirects {
        visit(&redirect.target);
        if let Some(heredoc) = &redirect.heredoc {
            visit(&heredoc.body);
            visit(&heredoc.terminator);
        }
        if let Some(variable) = &redirect.variable {
            visit(variable);
        }
    }
}

fn cond_words<'a>(cond: &'a Cond, visit: &mut dyn FnMut(&'a Word)) {
    match cond {
        Cond::Not(inner) => cond_words(inner, visit),
        Cond::And(left, right) | Cond::Or(left, right) => {
            cond_words(left, visit);
            cond_words(right, visit);
        }
        Cond::Unary(left, right) | Cond::Regex(left, right) => {
            visit(left);
            visit(right);
        }
        Cond::Binary(left, operator, right) => {
            visit(left);
            visit(operator);
            visit(right);
        }
        Cond::Module(name, operands) => {
            visit(name);
            operands.iter().for_each(&mut *visit);
        }
    }
}

fn command_words<'a>(command: &'a Command, functions: bool, visit: &mut dyn FnMut(&'a Word)) {
    let lists = |program: &'a Program, visit: &mut dyn FnMut(&'a Word)| {
        lists_words(&program.lists, functions, visit);
    };
    match command {
        Command::Simple(simple) => simple_words(simple, visit),
        Command::Subshell(body) | Command::Group(body) => lists(body, visit),
        Command::For(node) => {
            node.vars.iter().for_each(&mut *visit);
            match &node.list {
                ForList::Words(words) => words.iter().for_each(&mut *visit),
                ForList::Arithmetic { init, cond, step } => {
                    visit(init);
                    visit(cond);
                    visit(step);
                }
                ForList::Positional => {}
            }
            lists(&node.body, visit);
        }
        Command::Case(node) => {
            visit(&node.word);
            for arm in &node.arms {
                arm.patterns.iter().for_each(&mut *visit);
                lists(&arm.body, visit);
            }
        }
        Command::If(node) => {
            lists(&node.cond, visit);
            lists(&node.then, visit);
            for (cond, body) in &node.elif {
                lists(cond, visit);
                lists(body, visit);
            }
            if let Some(body) = &node.else_ {
                lists(body, visit);
            }
        }
        Command::While(node) => {
            lists(&node.cond, visit);
            lists(&node.body, visit);
        }
        Command::Repeat(node) => {
            visit(&node.count);
            lists(&node.body, visit);
        }
        Command::Function(node) => {
            node.names.iter().for_each(&mut *visit);
            node.arguments.iter().flatten().for_each(&mut *visit);
            if functions || node.is_anonymous() {
                lists(&node.body, visit);
            }
        }
        Command::Time(sublist) => {
            if let Some(sublist) = sublist {
                sublist_words(sublist, functions, visit);
            }
        }
        Command::Cond(cond) => cond_words(cond, visit),
        Command::Arith(expr) => visit(expr),
        Command::Try(node) => {
            lists(&node.body, visit);
            lists(&node.always, visit);
        }
        Command::Redirected(inner, redirects) => {
            command_words(inner, functions, visit);
            redirect_words(redirects, visit);
        }
    }
}

pub(crate) fn replace_in_functions(
    lists: &[List],
    replace: &dyn Fn(&Simple) -> Option<Command>,
) -> Vec<List> {
    replace_where(lists, true, replace)
}

pub(crate) fn replace_outside_functions(
    lists: &[List],
    replace: &dyn Fn(&Simple) -> Option<Command>,
) -> Vec<List> {
    replace_where(lists, false, replace)
}

fn replace_where(
    lists: &[List],
    inside: bool,
    replace: &dyn Fn(&Simple) -> Option<Command>,
) -> Vec<List> {
    let mut lists = lists.to_vec();
    let replace = Replace { inside, replace };
    for list in &mut lists {
        replace_sublist(&mut list.sublist, false, &replace);
    }
    lists
}

struct Replace<'a> {
    inside: bool,
    replace: &'a dyn Fn(&Simple) -> Option<Command>,
}

fn replace_lists(lists: &mut [List], in_function: bool, replace: &Replace) {
    for list in lists {
        replace_sublist(&mut list.sublist, in_function, replace);
    }
}

fn replace_sublist(sublist: &mut Sublist, in_function: bool, replace: &Replace) {
    let mut pipe = Some(&mut sublist.pipe);
    while let Some(stage) = pipe {
        replace_command(&mut stage.command, in_function, replace);
        pipe = stage.next.as_deref_mut();
    }
    if let Some((_, next)) = &mut sublist.next {
        replace_sublist(next, in_function, replace);
    }
}

fn replace_command(command: &mut Command, in_function: bool, replace: &Replace) {
    let lists = |program: &mut Program, in_function| {
        replace_lists(&mut program.lists, in_function, replace);
    };
    match command {
        Command::Simple(simple) => {
            let here = in_function == replace.inside;
            if let Some(replacement) = here.then(|| (replace.replace)(simple)).flatten() {
                *command = replacement;
            }
        }
        Command::Subshell(body) | Command::Group(body) => lists(body, in_function),
        Command::For(node) => lists(&mut node.body, in_function),
        Command::Case(node) => node
            .arms
            .iter_mut()
            .for_each(|arm| lists(&mut arm.body, in_function)),
        Command::If(node) => {
            lists(&mut node.cond, in_function);
            lists(&mut node.then, in_function);
            for (cond, body) in &mut node.elif {
                lists(cond, in_function);
                lists(body, in_function);
            }
            if let Some(body) = &mut node.else_ {
                lists(body, in_function);
            }
        }
        Command::While(node) => {
            lists(&mut node.cond, in_function);
            lists(&mut node.body, in_function);
        }
        Command::Repeat(node) => lists(&mut node.body, in_function),
        Command::Function(node) => lists(&mut node.body, true),
        Command::Time(sublist) => {
            if let Some(sublist) = sublist {
                replace_sublist(sublist, in_function, replace);
            }
        }
        Command::Try(node) => {
            lists(&mut node.body, in_function);
            lists(&mut node.always, in_function);
        }
        Command::Redirected(inner, _) => replace_command(inner, in_function, replace),
        Command::Cond(_) | Command::Arith(_) => {}
    }
}
