//! dot-zsh's own syntax tree, built from the parser's tree by `zshrs::lower`.

use super::zshrs::{self, Fingerprint};

#[derive(Debug, Clone)]
pub(crate) struct Word {
    text: String,
    spelling: Option<Box<str>>,
}

impl Word {
    pub(super) fn new(text: String, spelling: String) -> Self {
        let spelling = (spelling != text).then(|| spelling.into_boxed_str());
        Self { text, spelling }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    // the parser's own spelling: comparisons use it so they agree with the parser
    pub(super) fn spelling(&self) -> &str {
        self.spelling.as_deref().unwrap_or(&self.text)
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
}

#[derive(Debug, Clone)]
pub(crate) struct Sublist {
    pub pipe: Pipe,
    pub next: Option<(Logic, Box<Sublist>)>,
    pub negated: bool,
    pub coproc: bool,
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
    pub line: usize,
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

impl Assign {
    // state keys have always used the parser's spelling, subscript tokens included
    pub(crate) fn state_name(&self) -> &str {
        self.name.spelling()
    }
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
    InPipe,
    OutPipe,
}

#[derive(Debug, Clone)]
pub(crate) struct Heredoc {
    pub body: Word,
    pub terminator: Word,
    pub quoted: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct For {
    pub var: Word,
    pub list: ForList,
    pub body: Program,
    pub select: bool,
}

impl For {
    // see Assign::state_name
    pub(crate) fn state_name(&self) -> &str {
        self.var.spelling()
    }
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
    pub tracing: bool,
    pub source: Option<Word>,
}

impl Function {
    pub(crate) fn is_anonymous(&self) -> bool {
        self.arguments.is_some()
    }

    pub(crate) fn fingerprint(&self) -> Fingerprint {
        zshrs::body_fingerprint(&self.body)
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
                    line: 0,
                    stderr: false,
                },
                next: None,
                negated: false,
                coproc: false,
            },
            background: false,
            disown: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    Structure,
    Shape,
    Exact,
}

trait Same {
    fn same(&self, other: &Self, compare: Compare) -> bool;
}

fn all<T: Same>(left: &[T], right: &[T], compare: Compare) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| left.same(right, compare))
}

fn both<T: Same>(left: Option<&T>, right: Option<&T>, compare: Compare) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.same(right, compare),
        _ => false,
    }
}

impl<T: Same> Same for Box<T> {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        (**self).same(other, compare)
    }
}

impl Same for Word {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        match compare {
            Compare::Shape => true,
            Compare::Structure => zshrs::same_spelling(self.spelling(), other.spelling()),
            Compare::Exact => self.spelling() == other.spelling(),
        }
    }
}

impl Same for Program {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        all(&self.lists, &other.lists, compare)
    }
}

impl Same for List {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        self.sublist.same(&other.sublist, compare)
            && self.background == other.background
            && self.disown == other.disown
    }
}

impl Same for Sublist {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        let next = match (&self.next, &other.next) {
            (None, None) => true,
            (Some((logic, left)), Some((other_logic, right))) => {
                (compare == Compare::Shape || logic == other_logic) && left.same(right, compare)
            }
            _ => false,
        };
        next && self.pipe.same(&other.pipe, compare)
            && self.negated == other.negated
            && self.coproc == other.coproc
    }
}

impl Same for Pipe {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        self.command.same(&other.command, compare)
            && both(self.next.as_ref(), other.next.as_ref(), compare)
            && self.stderr == other.stderr
    }
}

impl Same for Command {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        match (self, other) {
            (Command::Simple(left), Command::Simple(right)) => left.same(right, compare),
            (Command::Subshell(left), Command::Subshell(right))
            | (Command::Group(left), Command::Group(right)) => left.same(right, compare),
            (Command::For(left), Command::For(right)) => left.same(right, compare),
            (Command::Case(left), Command::Case(right)) => left.same(right, compare),
            (Command::If(left), Command::If(right)) => left.same(right, compare),
            (Command::While(left), Command::While(right)) => {
                left.cond.same(&right.cond, compare)
                    && left.body.same(&right.body, compare)
                    && left.until == right.until
            }
            (Command::Repeat(left), Command::Repeat(right)) => {
                left.count.same(&right.count, compare) && left.body.same(&right.body, compare)
            }
            (Command::Function(left), Command::Function(right)) => left.same(right, compare),
            (Command::Time(left), Command::Time(right)) => {
                both(left.as_ref(), right.as_ref(), compare)
            }
            (Command::Cond(left), Command::Cond(right)) => left.same(right, compare),
            (Command::Arith(left), Command::Arith(right)) => left.same(right, compare),
            (Command::Try(left), Command::Try(right)) => {
                left.body.same(&right.body, compare) && left.always.same(&right.always, compare)
            }
            (
                Command::Redirected(left, left_redirects),
                Command::Redirected(right, right_redirects),
            ) => left.same(right, compare) && all(left_redirects, right_redirects, compare),
            _ => false,
        }
    }
}

impl Same for Simple {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        all(&self.assigns, &other.assigns, compare)
            && (compare == Compare::Shape || all(&self.words, &other.words, compare))
            && all(&self.redirects, &other.redirects, compare)
    }
}

impl Same for Assign {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        let value = match (&self.value, &other.value) {
            (Value::Scalar(left), Value::Scalar(right)) => left.same(right, compare),
            (Value::Array(left), Value::Array(right)) => all(left, right, compare),
            _ => false,
        };
        value && self.name.same(&other.name, compare) && self.append == other.append
    }
}

impl Same for Redirect {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        let heredoc = match (&self.heredoc, &other.heredoc) {
            (None, None) => true,
            (Some(left), Some(right)) => {
                left.body.same(&right.body, compare)
                    && left.terminator.same(&right.terminator, compare)
                    && left.quoted == right.quoted
            }
            _ => false,
        };
        heredoc
            && (compare == Compare::Shape || self.kind == other.kind)
            && self.fd == other.fd
            && self.target.same(&other.target, compare)
            && both(self.variable.as_ref(), other.variable.as_ref(), compare)
    }
}

impl Same for For {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        let list = match (&self.list, &other.list) {
            (ForList::Words(left), ForList::Words(right)) => all(left, right, compare),
            (
                ForList::Arithmetic { init, cond, step },
                ForList::Arithmetic {
                    init: other_init,
                    cond: other_cond,
                    step: other_step,
                },
            ) => {
                init.same(other_init, compare)
                    && cond.same(other_cond, compare)
                    && step.same(other_step, compare)
            }
            (ForList::Positional, ForList::Positional) => true,
            _ => false,
        };
        list && self.var.same(&other.var, compare)
            && self.body.same(&other.body, compare)
            && self.select == other.select
    }
}

impl Same for Case {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        self.word.same(&other.word, compare) && all(&self.arms, &other.arms, compare)
    }
}

impl Same for Arm {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        all(&self.patterns, &other.patterns, compare)
            && self.body.same(&other.body, compare)
            && (compare == Compare::Shape || self.end == other.end)
    }
}

impl Same for If {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        let elif = self.elif.len() == other.elif.len()
            && self.elif.iter().zip(&other.elif).all(|(left, right)| {
                left.0.same(&right.0, compare) && left.1.same(&right.1, compare)
            });
        elif && self.cond.same(&other.cond, compare)
            && self.then.same(&other.then, compare)
            && both(self.else_.as_ref(), other.else_.as_ref(), compare)
    }
}

impl Same for Function {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        let names = match (&self.arguments, &other.arguments) {
            (Some(left), Some(right)) => all(left, right, compare),
            (None, None) => all(&self.names, &other.names, compare),
            _ => false,
        };
        let source =
            compare == Compare::Shape || both(self.source.as_ref(), other.source.as_ref(), compare);
        names && source && self.tracing == other.tracing && self.body.same(&other.body, compare)
    }
}

impl Same for Cond {
    fn same(&self, other: &Self, compare: Compare) -> bool {
        match (self, other) {
            (Cond::Not(left), Cond::Not(right)) => left.same(right, compare),
            (Cond::And(left, left_next), Cond::And(right, right_next))
            | (Cond::Or(left, left_next), Cond::Or(right, right_next)) => {
                left.same(right, compare) && left_next.same(right_next, compare)
            }
            (Cond::Unary(left, left_operand), Cond::Unary(right, right_operand))
            | (Cond::Regex(left, left_operand), Cond::Regex(right, right_operand)) => {
                left.same(right, compare) && left_operand.same(right_operand, compare)
            }
            (
                Cond::Binary(left, left_op, left_right),
                Cond::Binary(right, right_op, right_right),
            ) => {
                left.same(right, compare)
                    && left_op.same(right_op, compare)
                    && left_right.same(right_right, compare)
            }
            _ => false,
        }
    }
}

pub(crate) fn same_structure(left: &List, right: &List) -> bool {
    left.same(right, Compare::Structure)
}

pub(crate) fn same_lists(left: &[List], right: &[List]) -> bool {
    all(left, right, Compare::Structure)
}

pub(crate) fn same_shape(left: &[List], right: &[List]) -> bool {
    all(left, right, Compare::Shape)
}

pub(super) fn same_exactly(left: &Simple, right: &Simple) -> bool {
    left.same(right, Compare::Exact)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Bodies {
    Enter,
    Skip,
}

pub(super) fn each_word<'a>(lists: &'a [List], bodies: Bodies, visit: &mut dyn FnMut(&'a Word)) {
    for list in lists {
        sublist_words(&list.sublist, bodies, visit);
    }
}

fn sublist_words<'a>(sublist: &'a Sublist, bodies: Bodies, visit: &mut dyn FnMut(&'a Word)) {
    let mut pipe = Some(&sublist.pipe);
    while let Some(stage) = pipe {
        command_words(&stage.command, bodies, visit);
        pipe = stage.next.as_deref();
    }
    if let Some((_, next)) = &sublist.next {
        sublist_words(next, bodies, visit);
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
    }
}

fn command_words<'a>(command: &'a Command, bodies: Bodies, visit: &mut dyn FnMut(&'a Word)) {
    match command {
        Command::Simple(simple) => simple_words(simple, visit),
        Command::Subshell(body) | Command::Group(body) => each_word(&body.lists, bodies, visit),
        Command::For(node) => {
            visit(&node.var);
            match &node.list {
                ForList::Words(words) => words.iter().for_each(&mut *visit),
                ForList::Arithmetic { init, cond, step } => {
                    visit(init);
                    visit(cond);
                    visit(step);
                }
                ForList::Positional => {}
            }
            each_word(&node.body.lists, bodies, visit);
        }
        Command::Case(node) => {
            visit(&node.word);
            for arm in &node.arms {
                arm.patterns.iter().for_each(&mut *visit);
                each_word(&arm.body.lists, bodies, visit);
            }
        }
        Command::If(node) => {
            each_word(&node.cond.lists, bodies, visit);
            each_word(&node.then.lists, bodies, visit);
            for (cond, body) in &node.elif {
                each_word(&cond.lists, bodies, visit);
                each_word(&body.lists, bodies, visit);
            }
            if let Some(body) = &node.else_ {
                each_word(&body.lists, bodies, visit);
            }
        }
        Command::While(node) => {
            each_word(&node.cond.lists, bodies, visit);
            each_word(&node.body.lists, bodies, visit);
        }
        Command::Repeat(node) => {
            visit(&node.count);
            each_word(&node.body.lists, bodies, visit);
        }
        Command::Function(node) => {
            node.names.iter().for_each(&mut *visit);
            if bodies == Bodies::Enter {
                each_word(&node.body.lists, bodies, visit);
                node.arguments.iter().flatten().for_each(&mut *visit);
                node.source.iter().for_each(&mut *visit);
            }
        }
        Command::Time(sublist) => {
            if let Some(sublist) = sublist {
                sublist_words(sublist, bodies, visit);
            }
        }
        Command::Cond(cond) => cond_words(cond, visit),
        Command::Arith(expr) => visit(expr),
        Command::Try(node) => {
            each_word(&node.body.lists, bodies, visit);
            each_word(&node.always.lists, bodies, visit);
        }
        Command::Redirected(inner, redirects) => {
            command_words(inner, bodies, visit);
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
