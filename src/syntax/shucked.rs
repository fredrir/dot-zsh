//! shucked: parsing in zsh mode, and lowering its tree into `tree`.

mod expansions;
mod typed;
mod untyped;

use shucked_ast::{
    ArrayElem, ArrayExpr, Assignment, AssignmentValue, BackgroundOperator, BinaryOp,
    BuiltinCommand, CaseCommand, CaseTerminator, Command as Node, CompoundCommand,
    ConditionalBinaryOp, ConditionalExpr, ConditionalUnaryOp, DeclClause, DeclOperand, ForTarget,
    RedirectKind as NodeRedirect, RedirectTarget, SimpleCommand, Span, StaticCommandWrapperTarget,
    Stmt, StmtSeq, StmtTerminator, VarRef, Word as NodeWord, static_command_name_text,
    static_command_wrapper_target_index, static_word_text,
};
use shucked_parser::parser::{ParseResult, ParseStatus, Parser};
use shucked_parser::{Error, ShellDialect};

use super::tree::{
    Arm, ArmEnd, Assign, Case, Command, Cond, Control, Flow, For, ForList, Function, Heredoc, If,
    List, Logic, Pipe, Program, Redirect, RedirectKind, Repeat, Shape, Simple, Sublist, Try, Value,
    While, Word,
};
use crate::diag::ParseError;

pub(super) fn parse(text: &str) -> Result<Program, ParseError> {
    let result = Parser::with_dialect(text, ShellDialect::Zsh).parse();
    if result.status != ParseStatus::Clean {
        return Err(error(&result));
    }
    let mut lower = Lower {
        text,
        reach: 0,
        open_heredoc: false,
    };
    let program = lower.program(&result.file.body);
    match lower.open_heredoc {
        true => Err(ParseError::Incomplete),
        false => Ok(program),
    }
}

fn error(result: &ParseResult) -> ParseError {
    if result.terminal_error.is_none() && result.diagnostics.is_empty() {
        return ParseError::Unspecified;
    }
    match result.strict_error() {
        Error::Parse {
            message, line: 0, ..
        } => ParseError::Syntax(message),
        Error::Parse {
            message,
            line,
            column,
        } => ParseError::Syntax(format!("line {line}, column {column}: {message}")),
    }
}

struct Lower<'a> {
    text: &'a str,
    reach: usize,
    open_heredoc: bool,
}

const MODIFIERS: &[&str] = &["-", "builtin", "noglob"];

impl Lower<'_> {
    fn slice(&self, span: Span) -> &str {
        self.text
            .get(span.start.offset()..span.end.offset())
            .unwrap_or_default()
    }

    fn typed(&self) -> typed::Typed<'_> {
        typed::Typed { text: self.text }
    }

    fn words(&mut self, words: &[NodeWord]) -> Vec<Word> {
        words.iter().map(|word| self.word(word)).collect()
    }

    fn program(&mut self, seq: &StmtSeq) -> Program {
        Program {
            lists: seq.stmts.iter().map(|stmt| self.list(stmt)).collect(),
        }
    }

    fn list(&mut self, stmt: &Stmt) -> List {
        let outer = std::mem::take(&mut self.reach);
        let sublist = self.sublist(stmt);
        let end = [
            stmt.span.end.offset(),
            stmt.terminator_span.map_or(0, |span| span.end.offset()),
            self.reach,
        ];
        self.reach = self.reach.max(outer);
        let (background, disown) = match stmt.terminator {
            Some(StmtTerminator::Background(operator)) => {
                (true, operator != BackgroundOperator::Plain)
            }
            Some(StmtTerminator::Semicolon) | None => (false, false),
        };
        List {
            sublist,
            background,
            disown,
            span: stmt.span.start.offset()..end.into_iter().max().unwrap_or_default(),
            line: stmt.span.start.line(),
        }
    }

    fn sublist(&mut self, stmt: &Stmt) -> Sublist {
        let mut items = Vec::new();
        let mut operators = Vec::new();
        chain(stmt, &mut items, &mut operators);
        let mut sublist = None;
        for (index, item) in items.into_iter().enumerate().rev() {
            let next = sublist
                .take()
                .and_then(|next| Some((*operators.get(index)?, Box::new(next))));
            sublist = Some(self.element(item, next));
        }
        sublist.unwrap_or_else(|| self.element(stmt, None))
    }

    fn element(&mut self, stmt: &Stmt, next: Option<(Logic, Box<Sublist>)>) -> Sublist {
        let (inner, coproc) = match &stmt.command {
            Node::Compound(CompoundCommand::Coproc(coproc)) => (&*coproc.body, true),
            _ => (stmt, false),
        };
        Sublist {
            pipe: self.pipe(inner),
            next,
            negated: stmt.negated || inner.negated,
            coproc,
            start: stmt.span.start.offset(),
        }
    }

    fn pipe(&mut self, stmt: &Stmt) -> Pipe {
        let mut stages = Vec::new();
        pipeline(stmt, &mut stages);
        let mut pipe = None;
        for (stage, stderr) in stages.into_iter().rev() {
            pipe = Some(Pipe {
                command: self.command(stage),
                next: pipe.map(Box::new),
                stderr,
            });
        }
        pipe.unwrap_or_else(|| Pipe {
            command: self.command(stmt),
            next: None,
            stderr: false,
        })
    }

    fn command(&mut self, stmt: &Stmt) -> Command {
        let redirects: Vec<Redirect> = stmt
            .redirects
            .iter()
            .map(|redirect| self.redirect(redirect))
            .collect();
        let command = match &stmt.command {
            Node::Simple(node) => return Command::Simple(self.simple(node, redirects)),
            Node::Builtin(node) => return Command::Simple(self.builtin(node, redirects)),
            Node::Decl(node) => return Command::Simple(self.declaration(node, redirects)),
            Node::Binary(_) => Command::Group(Program {
                lists: vec![self.list(stmt)].into(),
            }),
            Node::Compound(node) => self.compound(node),
            Node::Function(node) => Command::Function(Function {
                names: node
                    .header
                    .entries
                    .iter()
                    .map(|entry| self.word(&entry.word))
                    .collect(),
                arguments: None,
                body: self.body(&node.body),
            }),
            Node::AnonymousFunction(node) => Command::Function(Function {
                names: Vec::new(),
                arguments: Some(self.words(&node.args)),
                body: self.body(&node.body),
            }),
        };
        match redirects.is_empty() {
            true => command,
            false => Command::Redirected(Box::new(command), redirects),
        }
    }

    fn body(&mut self, stmt: &Stmt) -> Program {
        match &stmt.command {
            Node::Compound(CompoundCommand::BraceGroup(group))
                if stmt.redirects.is_empty() && !stmt.negated =>
            {
                self.program(&group.body)
            }
            _ => Program {
                lists: vec![self.list(stmt)].into(),
            },
        }
    }

    fn compound(&mut self, node: &CompoundCommand) -> Command {
        match node {
            CompoundCommand::If(node) => Command::If(If {
                cond: self.program(&node.condition),
                then: self.program(&node.then_branch),
                elif: node
                    .elif_branches
                    .iter()
                    .map(|(cond, body)| (self.program(cond), self.program(body)))
                    .collect(),
                else_: node.else_branch.as_ref().map(|body| self.program(body)),
            }),
            CompoundCommand::For(node) => {
                let list = match &node.words {
                    Some(words) => ForList::Words(self.words(words)),
                    None => ForList::Positional,
                };
                let vars = self.targets(&node.targets);
                self.looped(vars, list, &node.body, false)
            }
            CompoundCommand::Foreach(node) => {
                let list = ForList::Words(self.words(&node.words));
                let vars = self.targets(&node.targets);
                self.looped(vars, list, &node.body, false)
            }
            CompoundCommand::Select(node) => {
                let vars = vec![Word::new(self.slice(node.variable_span))];
                let list = ForList::Words(self.words(&node.words));
                self.looped(vars, list, &node.body, true)
            }
            CompoundCommand::ArithmeticFor(node) => {
                let list = ForList::Arithmetic {
                    init: self.arithmetic(node.init_span, node.init_ast.as_ref()),
                    cond: self.arithmetic(node.condition_span, node.condition_ast.as_ref()),
                    step: self.arithmetic(node.step_span, node.step_ast.as_ref()),
                };
                self.looped(Vec::new(), list, &node.body, false)
            }
            CompoundCommand::Repeat(node) => Command::Repeat(Repeat {
                count: self.word(&node.count),
                body: self.program(&node.body),
            }),
            CompoundCommand::While(node) => Command::While(While {
                cond: self.program(&node.condition),
                body: self.program(&node.body),
                until: false,
            }),
            CompoundCommand::Until(node) => Command::While(While {
                cond: self.program(&node.condition),
                body: self.program(&node.body),
                until: true,
            }),
            CompoundCommand::Case(node) => self.case(node),
            CompoundCommand::Subshell(node) => Command::Subshell(self.program(&node.body)),
            CompoundCommand::BraceGroup(node) => Command::Group(self.program(&node.body)),
            CompoundCommand::Arithmetic(node) => {
                Command::Arith(self.arithmetic(node.expr_span, node.expr_ast.as_ref()))
            }
            CompoundCommand::Time(node) => Command::Time(
                node.command
                    .as_ref()
                    .map(|timed| Box::new(self.sublist(timed))),
            ),
            CompoundCommand::Conditional(node) => Command::Cond(self.cond(&node.expression)),
            CompoundCommand::Coproc(node) => Command::Group(Program {
                lists: vec![self.list(&node.body)].into(),
            }),
            CompoundCommand::Always(node) => Command::Try(Try {
                body: self.program(&node.body),
                always: self.program(&node.always_body),
            }),
        }
    }

    fn targets(&mut self, targets: &[ForTarget]) -> Vec<Word> {
        targets
            .iter()
            .map(|target| self.word(&target.word))
            .collect()
    }

    fn looped(&mut self, vars: Vec<Word>, list: ForList, body: &StmtSeq, select: bool) -> Command {
        Command::For(For {
            vars,
            list,
            body: self.program(body),
            select,
        })
    }

    fn case(&mut self, node: &CaseCommand) -> Command {
        Command::Case(Case {
            word: self.word(&node.word),
            arms: node
                .cases
                .iter()
                .map(|item| Arm {
                    patterns: item
                        .patterns
                        .iter()
                        .map(|pattern| self.pattern_word(pattern))
                        .collect(),
                    body: self.program(&item.body),
                    end: match item.terminator {
                        CaseTerminator::Break => ArmEnd::Break,
                        CaseTerminator::FallThrough => ArmEnd::FallThrough,
                        CaseTerminator::Continue | CaseTerminator::ContinueMatching => {
                            ArmEnd::TestNext
                        }
                    },
                })
                .collect(),
        })
    }

    fn simple(&mut self, node: &SimpleCommand, redirects: Vec<Redirect>) -> Simple {
        let named: Vec<(Option<usize>, &NodeWord)> = std::iter::once((None, &node.name))
            .filter(|_| node.has_name())
            .chain(
                node.args
                    .iter()
                    .enumerate()
                    .map(|(at, word)| (Some(at), word)),
            )
            // zsh drops the reserved word `nocorrect` before a command
            .skip_while(|(_, word)| self.slice(word.span) == "nocorrect")
            .collect();
        let nodes: Vec<&NodeWord> = named.iter().map(|(_, word)| *word).collect();
        let invoked = self.invoked(&nodes);
        let lets = nodes
            .get(invoked)
            .and_then(|word| static_command_name_text(word, self.text))
            .is_some_and(|name| name == "let");
        let words = named
            .iter()
            .enumerate()
            .map(|(position, (arg, word))| match lets && position > invoked {
                true => self.let_operand(word, node, *arg),
                false => self.word(word),
            })
            .collect();
        Simple {
            assigns: self.assigns(&node.assignments),
            words,
            redirects,
            control: self.control(&nodes[invoked..]),
        }
    }

    fn invoked(&self, words: &[&NodeWord]) -> usize {
        words
            .iter()
            .take_while(|word| {
                static_command_name_text(word, self.text)
                    .is_some_and(|name| MODIFIERS.contains(&name.as_ref()))
            })
            .count()
    }

    fn control(&self, words: &[&NodeWord]) -> Option<Control> {
        let first = words.first()?;
        let flow = match static_command_name_text(first, self.text)?.as_ref() {
            "return" => Flow::Return,
            "exit" => Flow::Exit,
            "break" => Flow::Break,
            "continue" => Flow::Continue,
            "exec" if self.execs(words) => Flow::Exec,
            _ => return None,
        };
        let end = words.last().map_or(first.span, |word| word.span);
        Some(Control {
            flow,
            span: first.span.start.offset()..end.end.offset(),
        })
    }

    fn execs(&self, words: &[&NodeWord]) -> bool {
        let text = |index: usize| static_word_text(words.get(index)?, self.text);
        let StaticCommandWrapperTarget::Wrapper {
            target_index: Some(target),
        } = static_command_wrapper_target_index(words.len(), 0, "exec", text)
        else {
            return false;
        };
        let command = words
            .get(target..)
            .unwrap_or_default()
            .iter()
            .map(|word| static_word_text(word, self.text))
            .find(|word| word.as_deref() != Some("-"));
        matches!(command, Some(Some(_)))
    }

    fn builtin(&mut self, node: &BuiltinCommand, redirects: Vec<Redirect>) -> Simple {
        let (flow, operand, extra, assignments, span) = match node {
            BuiltinCommand::Break(node) => (
                Flow::Break,
                &node.depth,
                &node.extra_args,
                &node.assignments,
                node.span,
            ),
            BuiltinCommand::Continue(node) => (
                Flow::Continue,
                &node.depth,
                &node.extra_args,
                &node.assignments,
                node.span,
            ),
            BuiltinCommand::Return(node) => (
                Flow::Return,
                &node.code,
                &node.extra_args,
                &node.assignments,
                node.span,
            ),
            BuiltinCommand::Exit(node) => (
                Flow::Exit,
                &node.code,
                &node.extra_args,
                &node.assignments,
                node.span,
            ),
        };
        let after = assignments
            .last()
            .map_or(span.start.offset(), |assign| assign.span.end.offset());
        let rest = self.text.get(after..span.end.offset()).unwrap_or_default();
        let start = after + rest.len() - rest.trim_start().len();
        let keyword = rest.split_ascii_whitespace().next().unwrap_or_default();
        let operands: Vec<&NodeWord> = operand.iter().chain(extra).collect();
        let end = operands
            .last()
            .map_or(start + keyword.len(), |word| word.span.end.offset());
        let words = std::iter::once(Word::new(keyword))
            .chain(operands.iter().map(|word| self.word(word)))
            .collect();
        Simple {
            assigns: self.assigns(assignments),
            words,
            redirects,
            control: Some(Control {
                flow,
                span: start..end,
            }),
        }
    }

    fn declaration(&mut self, node: &DeclClause, redirects: Vec<Redirect>) -> Simple {
        let variant = Word::new(self.slice(node.variant_span));
        let operands: Vec<Word> = node
            .operands
            .iter()
            .map(|operand| match operand {
                DeclOperand::Flag(word) | DeclOperand::Dynamic(word) => self.word(word),
                DeclOperand::Name(reference) => self.reference_word(reference),
                DeclOperand::Assignment(assign) => self.declared(assign),
            })
            .collect();
        Simple {
            assigns: self.assigns(&node.assignments),
            words: std::iter::once(variant).chain(operands).collect(),
            redirects,
            control: None,
        }
    }

    // an array operand is spelled as zsh prints it: its elements in one line, comments dropped
    fn declared(&mut self, assign: &Assignment) -> Word {
        let mut expansions = self.subscript_expansions(&assign.target);
        let shape = match &assign.value {
            AssignmentValue::Scalar(value) => {
                self.typed().declared(assign.span.start.offset(), value)
            }
            AssignmentValue::Compound(_) => Shape::Unparsed,
        };
        let text = match &assign.value {
            AssignmentValue::Scalar(value) => {
                expansions.extend(self.word(value).into_expansions());
                self.slice(assign.span).to_string()
            }
            AssignmentValue::Compound(array) => {
                let operator = if assign.append { "+=" } else { "=" };
                let elements: Vec<String> = self
                    .elements(array)
                    .into_iter()
                    .map(|word| {
                        let text = word.text().to_string();
                        expansions.extend(word.into_expansions());
                        text
                    })
                    .collect();
                format!("{}{operator}({})", self.name(assign), elements.join(" "))
            }
        };
        Word::expanded(text, expansions).shaped(shape)
    }

    fn assigns(&mut self, assignments: &[Assignment]) -> Vec<Assign> {
        assignments
            .iter()
            .map(|assign| Assign {
                name: Word::expanded(self.name(assign), self.subscript_expansions(&assign.target)),
                value: match &assign.value {
                    AssignmentValue::Scalar(value) => Value::Scalar(self.word(value)),
                    AssignmentValue::Compound(array) => Value::Array(self.elements(array)),
                },
                append: assign.append,
            })
            .collect()
    }

    fn name(&self, assign: &Assignment) -> String {
        self.reference_text(&assign.target).to_string()
    }

    fn reference_text(&self, reference: &VarRef) -> &str {
        let end = reference
            .subscript
            .as_ref()
            .map_or(reference.name_span.end.offset(), |subscript| {
                subscript.syntax_source_text().span().end.offset() + 1
            });
        self.text
            .get(reference.name_span.start.offset()..end)
            .unwrap_or_default()
    }

    fn reference_word(&mut self, reference: &VarRef) -> Word {
        let expansions = self.subscript_expansions(reference);
        Word::expanded(self.slice(reference.span), expansions)
    }

    fn elements(&mut self, array: &ArrayExpr) -> Vec<Word> {
        array
            .elements
            .iter()
            .map(|element| match element {
                ArrayElem::Sequential(value) => self.word(value),
                ArrayElem::Keyed { key, value } | ArrayElem::KeyedAppend { key, value } => {
                    let start = key
                        .syntax_source_text()
                        .span()
                        .start
                        .offset()
                        .saturating_sub(1);
                    let mut expansions = self.key_expansions(key);
                    expansions.extend(self.word(value).into_expansions());
                    let text = self
                        .text
                        .get(start..value.span().end.offset())
                        .unwrap_or_default();
                    Word::expanded(text, expansions)
                }
            })
            .collect()
    }

    fn redirect(&mut self, redirect: &shucked_ast::Redirect) -> Redirect {
        let clobber = self.slice(redirect.operator_span).ends_with(['|', '!']);
        let kind = match (redirect.kind, clobber) {
            (NodeRedirect::Output, _) => RedirectKind::Write,
            (NodeRedirect::Clobber, _) => RedirectKind::Clobber,
            (NodeRedirect::Append, false) => RedirectKind::Append,
            (NodeRedirect::Append, true) => RedirectKind::AppendClobber,
            (NodeRedirect::Input, _) => RedirectKind::Read,
            (NodeRedirect::ReadWrite, _) => RedirectKind::ReadWrite,
            (NodeRedirect::HereDoc, _) => RedirectKind::Heredoc,
            (NodeRedirect::HereDocStrip, _) => RedirectKind::HeredocDash,
            (NodeRedirect::HereString, _) => RedirectKind::Herestring,
            (NodeRedirect::DupOutput, _) => RedirectKind::DupOut,
            (NodeRedirect::DupInput, _) => RedirectKind::DupIn,
            (NodeRedirect::OutputBoth, false) => RedirectKind::ErrWrite,
            (NodeRedirect::OutputBoth, true) => RedirectKind::ErrClobber,
            (NodeRedirect::AppendBoth, false) => RedirectKind::ErrAppend,
            (NodeRedirect::AppendBoth, true) => RedirectKind::ErrAppendClobber,
        };
        let input = matches!(
            kind,
            RedirectKind::Read
                | RedirectKind::ReadWrite
                | RedirectKind::Heredoc
                | RedirectKind::HeredocDash
                | RedirectKind::Herestring
                | RedirectKind::DupIn
        );
        let (target, heredoc) = match &redirect.target {
            RedirectTarget::Word(word) => (self.word(word), None),
            RedirectTarget::Heredoc(heredoc) => {
                let body_end = heredoc.body.span.end.offset();
                let closer = self.text.get(body_end..).unwrap_or_default();
                self.reach = self
                    .reach
                    .max(body_end + closer.find('\n').map_or(closer.len(), |at| at + 1));
                self.open_heredoc |= !heredoc.closer_is_exact();
                let terminator = self.word(&heredoc.delimiter.raw);
                let body = Heredoc {
                    body: self.heredoc_body(&heredoc.body),
                    terminator: terminator.clone(),
                    quoted: heredoc.delimiter.quoted,
                };
                (terminator, Some(body))
            }
        };
        Redirect {
            kind,
            fd: redirect.fd.unwrap_or(i32::from(!input)),
            target,
            heredoc,
            variable: redirect.fd_var_span.map(|span| Word::new(self.slice(span))),
        }
    }

    fn cond(&mut self, expr: &ConditionalExpr) -> Cond {
        match expr {
            ConditionalExpr::Binary(node) => {
                let (left, right) = (&*node.left, &*node.right);
                match node.op {
                    ConditionalBinaryOp::And => {
                        Cond::And(Box::new(self.cond(left)), Box::new(self.cond(right)))
                    }
                    ConditionalBinaryOp::Or => {
                        Cond::Or(Box::new(self.cond(left)), Box::new(self.cond(right)))
                    }
                    ConditionalBinaryOp::RegexMatch => {
                        Cond::Regex(self.cond_word(left), self.cond_word(right))
                    }
                    _ => Cond::Binary(
                        self.cond_word(left),
                        Word::new(self.slice(node.op_span)),
                        self.cond_word(right),
                    ),
                }
            }
            ConditionalExpr::Unary(node) => match node.op {
                ConditionalUnaryOp::Not => Cond::Not(Box::new(self.cond(&node.expr))),
                _ => Cond::Unary(
                    Word::new(self.slice(node.op_span)),
                    self.cond_word(&node.expr),
                ),
            },
            ConditionalExpr::Parenthesized(node) => self.cond(&node.expr),
            ConditionalExpr::Module(node) => {
                Cond::Module(self.word(&node.name), self.words(&node.operands))
            }
            ConditionalExpr::Word(_)
            | ConditionalExpr::Pattern(_)
            | ConditionalExpr::Regex(_)
            | ConditionalExpr::VarRef(_) => Cond::Unary(Word::new("-n"), self.cond_word(expr)),
        }
    }
}

pub(super) fn word(text: &str) -> Word {
    let source = format!(": {text}");
    let result = Parser::with_dialect(&source, ShellDialect::Zsh).parse();
    let mut lower = Lower {
        text: &source,
        reach: 0,
        open_heredoc: false,
    };
    let (ParseStatus::Clean, [stmt]) = (result.status, result.file.body.stmts.as_slice()) else {
        return Word::new(text);
    };
    let Node::Simple(simple) = &stmt.command else {
        return Word::new(text);
    };
    match simple.args.as_slice() {
        [word]
            if stmt.redirects.is_empty()
                && word.span.start.offset() == 2
                && word.span.end.offset() == source.len() =>
        {
            lower.word(word)
        }
        _ => Word::new(text),
    }
}

fn chain<'a>(stmt: &'a Stmt, items: &mut Vec<&'a Stmt>, operators: &mut Vec<Logic>) {
    let logic = match &stmt.command {
        Node::Binary(node) => match node.op {
            BinaryOp::And => Some((Logic::And, node)),
            BinaryOp::Or => Some((Logic::Or, node)),
            BinaryOp::Pipe | BinaryOp::PipeAll => None,
        },
        _ => None,
    };
    match logic {
        Some((logic, node)) => {
            chain(&node.left, items, operators);
            operators.push(logic);
            chain(&node.right, items, operators);
        }
        None => items.push(stmt),
    }
}

fn pipeline<'a>(stmt: &'a Stmt, stages: &mut Vec<(&'a Stmt, bool)>) {
    match &stmt.command {
        Node::Binary(node) if matches!(node.op, BinaryOp::Pipe | BinaryOp::PipeAll) => {
            pipeline(&node.left, stages);
            if let Some(last) = stages.last_mut() {
                last.1 = node.op == BinaryOp::PipeAll;
            }
            pipeline(&node.right, stages);
        }
        _ => stages.push((stmt, false)),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/syntax/shucked_tests.rs"]
mod tests;
