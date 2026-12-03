//! dot-zsh's own syntax tree, built from the parser's tree by `shucked::parse`.

use std::ops::Range;

#[derive(Debug, Clone)]
pub(crate) struct Word {
    text: String,
}

impl Word {
    pub(super) fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Program {
    pub lists: Vec<List>,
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
    for list in lists {
        sublist_words(&list.sublist, visit);
    }
}

fn sublist_words<'a>(sublist: &'a Sublist, visit: &mut dyn FnMut(&'a Word)) {
    let mut pipe = Some(&sublist.pipe);
    while let Some(stage) = pipe {
        command_words(&stage.command, visit);
        pipe = stage.next.as_deref();
    }
    if let Some((_, next)) = &sublist.next {
        sublist_words(next, visit);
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

fn command_words<'a>(command: &'a Command, visit: &mut dyn FnMut(&'a Word)) {
    match command {
        Command::Simple(simple) => simple_words(simple, visit),
        Command::Subshell(body) | Command::Group(body) => {
            words_outside_functions(&body.lists, visit);
        }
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
            words_outside_functions(&node.body.lists, visit);
        }
        Command::Case(node) => {
            visit(&node.word);
            for arm in &node.arms {
                arm.patterns.iter().for_each(&mut *visit);
                words_outside_functions(&arm.body.lists, visit);
            }
        }
        Command::If(node) => {
            words_outside_functions(&node.cond.lists, visit);
            words_outside_functions(&node.then.lists, visit);
            for (cond, body) in &node.elif {
                words_outside_functions(&cond.lists, visit);
                words_outside_functions(&body.lists, visit);
            }
            if let Some(body) = &node.else_ {
                words_outside_functions(&body.lists, visit);
            }
        }
        Command::While(node) => {
            words_outside_functions(&node.cond.lists, visit);
            words_outside_functions(&node.body.lists, visit);
        }
        Command::Repeat(node) => {
            visit(&node.count);
            words_outside_functions(&node.body.lists, visit);
        }
        Command::Function(node) => node.names.iter().for_each(&mut *visit),
        Command::Time(sublist) => {
            if let Some(sublist) = sublist {
                sublist_words(sublist, visit);
            }
        }
        Command::Cond(cond) => cond_words(cond, visit),
        Command::Arith(expr) => visit(expr),
        Command::Try(node) => {
            words_outside_functions(&node.body.lists, visit);
            words_outside_functions(&node.always.lists, visit);
        }
        Command::Redirected(inner, redirects) => {
            command_words(inner, visit);
            redirect_words(redirects, visit);
        }
    }
}

pub(crate) fn replace_in_functions(
    lists: &[List],
    replace: &dyn Fn(&Simple) -> Option<Command>,
) -> Vec<List> {
    let mut lists = lists.to_vec();
    for list in &mut lists {
        replace_sublist(&mut list.sublist, false, replace);
    }
    lists
}

fn replace_lists(
    lists: &mut [List],
    in_function: bool,
    replace: &dyn Fn(&Simple) -> Option<Command>,
) {
    for list in lists {
        replace_sublist(&mut list.sublist, in_function, replace);
    }
}

fn replace_sublist(
    sublist: &mut Sublist,
    in_function: bool,
    replace: &dyn Fn(&Simple) -> Option<Command>,
) {
    let mut pipe = Some(&mut sublist.pipe);
    while let Some(stage) = pipe {
        replace_command(&mut stage.command, in_function, replace);
        pipe = stage.next.as_deref_mut();
    }
    if let Some((_, next)) = &mut sublist.next {
        replace_sublist(next, in_function, replace);
    }
}

fn replace_command(
    command: &mut Command,
    in_function: bool,
    replace: &dyn Fn(&Simple) -> Option<Command>,
) {
    let lists = |program: &mut Program, in_function| {
        replace_lists(&mut program.lists, in_function, replace);
    };
    match command {
        Command::Simple(simple) => {
            if let Some(replacement) = in_function.then(|| replace(simple)).flatten() {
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
