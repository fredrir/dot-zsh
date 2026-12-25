use shucked_ast::{
    ArithmeticExpr, ArithmeticExprNode, ArithmeticLvalue, ArithmeticUnaryOp,
    BourneParameterExpansion, CommandSubstitutionSyntax, ConditionalExpr, HeredocBody,
    HeredocBodyPart, ParameterExpansion, ParameterExpansionSyntax, ParameterOp, Pattern,
    PatternPart, SimpleCommand, Span, StmtSeq, Subscript, VarRef, Word as NodeWord, WordPart,
    WordPartNode, ZshDefaultingOp, ZshExpansionOperation, ZshExpansionTarget, ZshGlobSegment,
    ZshParameterExpansion, static_word_text,
};

use super::{Lower, untyped};
use crate::syntax::tree::{Assigned, Expansions, Substitution, Word, ZeroForm, ZeroRef};

#[derive(Clone, Copy, Default)]
struct Context {
    quoted: bool,
    in_param: bool,
}

impl Context {
    fn param(self) -> Self {
        Self {
            in_param: true,
            ..self
        }
    }
}

impl Lower<'_> {
    pub(super) fn word(&mut self, word: &NodeWord) -> Word {
        let mut out = Expansions::default();
        self.parts(&word.parts, Context::default(), &mut out);
        Word::expanded(self.slice(word.span), out).shaped(self.typed().word(word))
    }

    pub(super) fn let_operand(
        &mut self,
        word: &NodeWord,
        node: &SimpleCommand,
        arg: Option<usize>,
    ) -> Word {
        let mut out = Expansions::default();
        self.parts(&word.parts, Context::default(), &mut out);
        let typed = node
            .arithmetic_args
            .iter()
            .find(|typed| Some(typed.arg_index) == arg);
        match typed {
            Some(typed) => self.arithmetic_node(&typed.expression, None, &mut out),
            None => {
                let text = static_word_text(word, self.text);
                let text = text.as_deref().unwrap_or_else(|| self.slice(word.span));
                out.assigned.extend(untyped::assigned(text));
            }
        }
        Word::expanded(self.slice(word.span), out).shaped(self.typed().word(word))
    }

    pub(super) fn arithmetic(
        &mut self,
        span: Option<Span>,
        node: Option<&ArithmeticExprNode>,
    ) -> Word {
        let text = span.map_or("", |span| self.slice(span)).to_string();
        let mut out = Expansions::default();
        match node {
            Some(node) => self.arithmetic_node(node, Some(Context::default()), &mut out),
            None => out.assigned.extend(untyped::assigned(&text)),
        }
        Word::expanded(text, out)
    }

    pub(super) fn pattern_word(&mut self, pattern: &Pattern) -> Word {
        let mut out = Expansions::default();
        self.pattern(pattern, Context::default(), &mut out);
        Word::expanded(self.slice(pattern.span), out).shaped(self.typed().pattern(pattern))
    }

    pub(super) fn cond_word(&mut self, expr: &ConditionalExpr) -> Word {
        let mut out = Expansions::default();
        self.cond_expansions(expr, &mut out);
        Word::expanded(self.slice(expr.span()), out).shaped(self.typed().operand(expr))
    }

    pub(super) fn heredoc_body(&mut self, body: &HeredocBody) -> Word {
        let mut out = Expansions::default();
        let quoted = Context {
            quoted: true,
            in_param: false,
        };
        for part in body.parts.iter().filter(|_| body.mode.expands()) {
            match &part.kind {
                HeredocBodyPart::Literal(_) => {}
                HeredocBodyPart::Variable(name) => {
                    zero(name.as_str(), part.span, quoted, &mut out);
                }
                HeredocBodyPart::CommandSubstitution { body, syntax } => {
                    self.substitution(body, *syntax, part.span, quoted, &mut out);
                }
                HeredocBodyPart::ArithmeticExpansion {
                    expression_ast,
                    expression_word_ast,
                    ..
                } => self.arithmetic_expansion(
                    expression_ast.as_deref(),
                    expression_word_ast,
                    quoted,
                    &mut out,
                ),
                HeredocBodyPart::Parameter(parameter) => {
                    self.parameter(parameter, quoted, &mut out);
                }
            }
        }
        Word::expanded(self.slice(body.span), out)
    }

    pub(super) fn subscript_expansions(&mut self, reference: &VarRef) -> Expansions {
        let mut out = Expansions::default();
        self.subscript(reference.subscript.as_deref(), Context::default(), &mut out);
        out
    }

    pub(super) fn key_expansions(&mut self, key: &Subscript) -> Expansions {
        let mut out = Expansions::default();
        self.subscript(Some(key), Context::default(), &mut out);
        out
    }

    fn parts(&mut self, parts: &[WordPartNode], context: Context, out: &mut Expansions) {
        for part in parts {
            self.part(part, context, out);
        }
    }

    fn part(&mut self, part: &WordPartNode, context: Context, out: &mut Expansions) {
        let span = part.span;
        match &part.kind {
            WordPart::Literal(_) | WordPart::SingleQuoted { .. } | WordPart::PrefixMatch { .. } => {
            }
            WordPart::ZshQualifiedGlob(glob) => {
                for segment in &glob.segments {
                    if let ZshGlobSegment::Pattern(pattern) = segment {
                        self.pattern(pattern, context, out);
                    }
                }
            }
            WordPart::DoubleQuoted { parts, .. } => {
                let quoted = Context {
                    quoted: true,
                    ..context
                };
                self.parts(parts, quoted, out);
            }
            WordPart::Variable(name) => zero(name.as_str(), span, context, out),
            WordPart::CommandSubstitution { body, syntax } => {
                self.substitution(body, *syntax, span, context, out);
            }
            WordPart::ArithmeticExpansion {
                expression_ast,
                expression_word_ast,
                ..
            } => self.arithmetic_expansion(
                expression_ast.as_deref(),
                expression_word_ast,
                context,
                out,
            ),
            WordPart::Parameter(parameter) => self.parameter(parameter, context, out),
            WordPart::ParameterExpansion {
                reference,
                operator,
                operand_word_ast,
                ..
            } => {
                self.reference(reference, span, context, out);
                self.operation(
                    reference,
                    operator,
                    operand_word_ast.as_deref(),
                    context,
                    out,
                );
            }
            WordPart::IndirectExpansion {
                reference,
                operator,
                operand_word_ast,
                ..
            } => {
                self.reference(reference, span, context, out);
                self.word_parts([operand_word_ast.as_deref()], context.param(), out);
                if let Some(operator) = operator {
                    self.operator(operator, context.param(), out);
                }
            }
            WordPart::Length(reference)
            | WordPart::ArrayAccess(reference)
            | WordPart::ArrayLength(reference)
            | WordPart::ArrayIndices(reference)
            | WordPart::Transformation { reference, .. } => {
                self.reference(reference, span, context, out);
            }
            WordPart::Substring {
                reference,
                offset_word_ast,
                length_word_ast,
                ..
            }
            | WordPart::ArraySlice {
                reference,
                offset_word_ast,
                length_word_ast,
                ..
            } => {
                self.reference(reference, span, context, out);
                let words = [Some(&**offset_word_ast), length_word_ast.as_deref()];
                self.word_parts(words, context.param(), out);
            }
            WordPart::ProcessSubstitution { body, .. } => {
                let program = self.program(body);
                out.processes.push(program);
            }
        }
    }

    fn word_parts<'w>(
        &mut self,
        words: impl IntoIterator<Item = Option<&'w NodeWord>>,
        context: Context,
        out: &mut Expansions,
    ) {
        for word in words.into_iter().flatten() {
            self.parts(&word.parts, context, out);
        }
    }

    fn reference(
        &mut self,
        reference: &VarRef,
        span: Span,
        context: Context,
        out: &mut Expansions,
    ) {
        zero(reference.name.as_str(), span, context, out);
        if reference.name.as_str() == "commands" && reference.subscript.is_some() {
            out.command_refs
                .push(span.start.offset()..span.end.offset());
        }
        self.subscript(reference.subscript.as_deref(), context.param(), out);
    }

    fn subscript(&mut self, subscript: Option<&Subscript>, context: Context, out: &mut Expansions) {
        self.word_parts([subscript.and_then(Subscript::word_ast)], context, out);
        if let Some(index) = subscript.and_then(|subscript| subscript.arithmetic_ast.as_ref()) {
            self.subscript_node(index, None, out);
        }
    }

    fn substitution(
        &mut self,
        body: &StmtSeq,
        syntax: CommandSubstitutionSyntax,
        span: Span,
        context: Context,
        out: &mut Expansions,
    ) {
        let open = match syntax {
            CommandSubstitutionSyntax::DollarParen => 2,
            CommandSubstitutionSyntax::Backtick => 1,
        };
        let range = span.start.offset()..span.end.offset();
        let inner =
            (range.start + open).min(range.end)..range.end.saturating_sub(1).max(range.start);
        let body = self.program(body);
        out.substitutions.push(Substitution {
            range,
            inner,
            quoted: context.quoted,
            in_param: context.in_param,
            body,
        });
    }

    fn arithmetic_expansion(
        &mut self,
        node: Option<&ArithmeticExprNode>,
        word: &NodeWord,
        context: Context,
        out: &mut Expansions,
    ) {
        self.parts(&word.parts, context, out);
        match node {
            Some(node) => self.arithmetic_node(node, None, out),
            None => out
                .assigned
                .extend(untyped::assigned(self.slice(word.span))),
        }
    }

    // no context where a word view of the expression already gave its expansions
    fn arithmetic_node(
        &mut self,
        node: &ArithmeticExprNode,
        context: Option<Context>,
        out: &mut Expansions,
    ) {
        match &node.kind {
            ArithmeticExpr::Number(_) => {}
            ArithmeticExpr::Variable(name) => {
                if let Some(context) = context.filter(|_| self.expands(node)) {
                    zero(name.as_str(), node.span, context, out);
                }
            }
            ArithmeticExpr::ShellWord(word) => {
                if let Some(context) = context {
                    self.parts(&word.parts, context, out);
                }
            }
            ArithmeticExpr::Indexed { index, .. } => self.subscript_node(index, context, out),
            ArithmeticExpr::Parenthesized { expression } => {
                self.arithmetic_node(expression, context, out);
            }
            ArithmeticExpr::Unary { op, expr } => {
                if matches!(
                    op,
                    ArithmeticUnaryOp::PreIncrement | ArithmeticUnaryOp::PreDecrement
                ) {
                    let target = self.lvalue(expr);
                    out.assigned.push(target);
                }
                self.arithmetic_node(expr, context, out);
            }
            ArithmeticExpr::Postfix { expr, .. } => {
                let target = self.lvalue(expr);
                out.assigned.push(target);
                self.arithmetic_node(expr, context, out);
            }
            ArithmeticExpr::Binary { left, right, .. } => {
                self.arithmetic_node(left, context, out);
                self.arithmetic_node(right, context, out);
            }
            ArithmeticExpr::Conditional {
                condition,
                then_expr,
                else_expr,
            } => {
                self.arithmetic_node(condition, context, out);
                self.arithmetic_node(then_expr, context, out);
                self.arithmetic_node(else_expr, context, out);
            }
            ArithmeticExpr::Assignment { target, value, .. } => {
                let assigned = match target {
                    _ if self.expands(node) => Assigned::Dynamic,
                    ArithmeticLvalue::Variable(name) => Assigned::Name(name.as_str().to_string()),
                    ArithmeticLvalue::Indexed { name, index } => {
                        self.subscript_node(index, context, out);
                        Assigned::Name(format!("{name}[{}]", self.slice(index.span)))
                    }
                };
                out.assigned.push(assigned);
                self.arithmetic_node(value, context, out);
            }
        }
    }

    // zsh reads a subscript that starts with flags as a pattern, not as arithmetic
    fn subscript_node(
        &mut self,
        index: &ArithmeticExprNode,
        context: Option<Context>,
        out: &mut Expansions,
    ) {
        if !self.slice(index.span).starts_with('(') {
            self.arithmetic_node(index, context, out);
        }
    }

    fn lvalue(&self, node: &ArithmeticExprNode) -> Assigned {
        match &node.kind {
            _ if self.expands(node) => Assigned::Dynamic,
            ArithmeticExpr::Variable(name) => Assigned::Name(name.as_str().to_string()),
            ArithmeticExpr::Indexed { name, index } => {
                Assigned::Name(format!("{name}[{}]", self.slice(index.span)))
            }
            ArithmeticExpr::Parenthesized { expression } => self.lvalue(expression),
            _ => Assigned::Dynamic,
        }
    }

    // zsh expands `$x` in arithmetic before it reads the expression; the typed view drops the `$`
    fn expands(&self, node: &ArithmeticExprNode) -> bool {
        self.slice(node.span).trim_start().starts_with('$')
    }

    fn parameter(
        &mut self,
        parameter: &ParameterExpansion,
        context: Context,
        out: &mut Expansions,
    ) {
        let span = parameter.span;
        let inner = context.param();
        match &parameter.syntax {
            ParameterExpansionSyntax::Zsh(syntax) => self.zsh_parameter(syntax, span, context, out),
            ParameterExpansionSyntax::Bourne(syntax) => match syntax {
                BourneParameterExpansion::Access { reference }
                | BourneParameterExpansion::Length { reference }
                | BourneParameterExpansion::Indices { reference }
                | BourneParameterExpansion::Transformation { reference, .. } => {
                    self.reference(reference, span, context, out);
                }
                BourneParameterExpansion::PrefixMatch { .. } => {}
                BourneParameterExpansion::Indirect {
                    reference,
                    operator,
                    operand_word_ast,
                    ..
                } => {
                    self.reference(reference, span, context, out);
                    self.word_parts([operand_word_ast.as_deref()], inner, out);
                    if let Some(operator) = operator {
                        self.operator(operator, inner, out);
                    }
                }
                BourneParameterExpansion::Slice {
                    reference,
                    offset_word_ast,
                    length_word_ast,
                    ..
                } => {
                    self.reference(reference, span, context, out);
                    if self.assigns_always(reference) {
                        out.assigned
                            .push(Assigned::Name(self.reference_text(reference).to_string()));
                    }
                    let words = [Some(&**offset_word_ast), length_word_ast.as_deref()];
                    self.word_parts(words, inner, out);
                }
                BourneParameterExpansion::Operation {
                    reference,
                    operator,
                    operand_word_ast,
                    ..
                } => {
                    self.reference(reference, span, context, out);
                    self.operation(
                        reference,
                        operator,
                        operand_word_ast.as_deref(),
                        context,
                        out,
                    );
                }
            },
        }
    }

    fn operation(
        &mut self,
        reference: &VarRef,
        operator: &ParameterOp,
        operand: Option<&NodeWord>,
        context: Context,
        out: &mut Expansions,
    ) {
        if matches!(operator, ParameterOp::AssignDefault) {
            out.assigned
                .push(Assigned::Name(self.reference_text(reference).to_string()));
        }
        self.word_parts([operand], context.param(), out);
        self.operator(operator, context.param(), out);
    }

    fn operator(&mut self, operator: &ParameterOp, context: Context, out: &mut Expansions) {
        match operator {
            ParameterOp::RemovePrefixShort { pattern }
            | ParameterOp::RemovePrefixLong { pattern }
            | ParameterOp::RemoveSuffixShort { pattern }
            | ParameterOp::RemoveSuffixLong { pattern } => self.pattern(pattern, context, out),
            ParameterOp::ReplaceFirst {
                pattern,
                replacement_word_ast,
                ..
            }
            | ParameterOp::ReplaceAll {
                pattern,
                replacement_word_ast,
                ..
            } => {
                self.pattern(pattern, context, out);
                self.word_parts([Some(&**replacement_word_ast)], context, out);
            }
            _ => {}
        }
    }

    fn zsh_parameter(
        &mut self,
        syntax: &ZshParameterExpansion,
        span: Span,
        context: Context,
        out: &mut Expansions,
    ) {
        if let Some(file) = self.prompt(syntax) {
            out.zero_refs.push(ZeroRef {
                range: span.start.offset()..span.end.offset(),
                form: ZeroForm::Prompt { file },
                in_param: context.in_param,
            });
            return;
        }
        let inner = context.param();
        match &syntax.target {
            ZshExpansionTarget::Reference(reference) => {
                self.reference(reference, span, context, out);
            }
            ZshExpansionTarget::Nested(parameter) => self.parameter(parameter, inner, out),
            ZshExpansionTarget::Word(word) => self.parts(&word.parts, inner, out),
            ZshExpansionTarget::Empty => {}
        }
        for subscript in &syntax.chained_subscripts {
            self.subscript(Some(subscript), inner, out);
        }
        for modifier in &syntax.modifiers {
            self.word_parts([modifier.argument_word_ast()], inner, out);
        }
        let Some(operation) = &syntax.operation else {
            return;
        };
        if let ZshExpansionTarget::Reference(reference) = &syntax.target {
            let assigns = match operation {
                ZshExpansionOperation::Defaulting { kind, .. } => {
                    *kind == ZshDefaultingOp::AssignDefault
                }
                _ => self.assigns_always(reference),
            };
            let indirect = syntax.modifiers.iter().any(|modifier| modifier.name == 'P');
            match (assigns, indirect) {
                (true, true) => out.assigned.push(Assigned::Dynamic),
                (true, false) => {
                    out.assigned
                        .push(Assigned::Name(self.reference_text(reference).to_string()));
                }
                (false, _) => {}
            }
        }
        let words = [
            operation.operand_word_ast(),
            operation.pattern_word_ast(),
            operation.replacement_word_ast(),
            operation.offset_word_ast(),
            operation.length_word_ast(),
        ];
        self.word_parts(words, inner, out);
    }

    // shucked reads zsh's `${name::=word}` as a slice or an unknown operation
    fn assigns_always(&self, reference: &VarRef) -> bool {
        let end = reference.name_span.start.offset() + self.reference_text(reference).len();
        self.text
            .get(end..)
            .is_some_and(|rest| rest.starts_with("::="))
    }

    fn prompt(&self, syntax: &ZshParameterExpansion) -> Option<bool> {
        let [flag] = syntax.modifiers.as_slice() else {
            return None;
        };
        let simple = matches!(syntax.target, ZshExpansionTarget::Empty)
            && flag.name == '%'
            && flag.argument.is_none()
            && syntax.chained_subscripts.is_empty()
            && syntax.length_prefix.is_none();
        match syntax.operation.as_ref().filter(|_| simple)? {
            ZshExpansionOperation::Defaulting {
                kind: ZshDefaultingOp::UseDefault,
                operand,
                colon_variant: true,
                ..
            } => match operand.slice(self.text) {
                "%x" => Some(true),
                "%N" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    fn pattern(&mut self, pattern: &Pattern, context: Context, out: &mut Expansions) {
        for part in &pattern.parts {
            match &part.kind {
                PatternPart::Group { patterns, .. } => {
                    for pattern in patterns {
                        self.pattern(pattern, context, out);
                    }
                }
                PatternPart::Word(word) => self.parts(&word.parts, context, out),
                PatternPart::Literal(_)
                | PatternPart::AnyString
                | PatternPart::AnyChar
                | PatternPart::CharClass(_) => {}
            }
        }
    }

    fn cond_expansions(&mut self, expr: &ConditionalExpr, out: &mut Expansions) {
        let context = Context::default();
        match expr {
            ConditionalExpr::Binary(node) => {
                self.cond_expansions(&node.left, out);
                self.cond_expansions(&node.right, out);
            }
            ConditionalExpr::Unary(node) => self.cond_expansions(&node.expr, out),
            ConditionalExpr::Parenthesized(node) => self.cond_expansions(&node.expr, out),
            ConditionalExpr::Word(word) | ConditionalExpr::Regex(word) => {
                self.parts(&word.parts, context, out);
            }
            ConditionalExpr::Pattern(pattern) => self.pattern(pattern, context, out),
            ConditionalExpr::VarRef(reference) => {
                self.subscript(reference.subscript.as_deref(), context, out);
            }
            ConditionalExpr::Module(node) => {
                self.word_parts(
                    std::iter::once(&node.name).chain(&node.operands).map(Some),
                    context,
                    out,
                );
            }
        }
    }
}

fn zero(name: &str, span: Span, context: Context, out: &mut Expansions) {
    if name == "0" {
        out.zero_refs.push(ZeroRef {
            range: span.start.offset()..span.end.offset(),
            form: ZeroForm::Name,
            in_param: context.in_param,
        });
    }
}
