//! The word parts the evaluator reads, lowered from the parser's word.

use shucked_ast::{
    BourneParameterExpansion, BraceExpansionKind, BraceQuoteContext, BraceSyntax, BraceSyntaxKind,
    ConditionalExpr, LiteralText, ParameterExpansion, ParameterExpansionSyntax, ParameterOp,
    Pattern, PatternPart, Span, Subscript as NodeSubscript, SubscriptSelector, VarRef,
    Word as NodeWord, WordPart, WordPartNode, ZshExpansionOperation, ZshExpansionTarget,
    ZshGlobSegment, ZshParameterExpansion, ZshPatternOp, ZshQualifiedGlob,
};

use crate::syntax::tree::{
    Brace, BraceKind, Index, Operation, Param, Part, Parts, Shape, Subscript,
};

pub(super) struct Typed<'a> {
    pub text: &'a str,
}

impl Typed<'_> {
    fn slice(&self, span: Span) -> &str {
        self.text
            .get(span.start.offset()..span.end.offset())
            .unwrap_or_default()
    }

    pub(super) fn word(&self, word: &NodeWord) -> Shape {
        let [part] = word.parts.as_slice() else {
            return self.parts(word);
        };
        match &part.kind {
            _ if part.span != word.span => self.parts(word),
            WordPart::Literal(LiteralText::Source) if word.brace_syntax.is_empty() => {
                Shape::Literal
            }
            WordPart::SingleQuoted {
                value,
                dollar: false,
            } if value.is_source_backed() && !self.slice(value.span()).contains('\'') => {
                Shape::Quoted
            }
            WordPart::DoubleQuoted {
                parts,
                dollar: false,
            } if self.plain_double(parts, part.span) => Shape::Quoted,
            _ => self.parts(word),
        }
    }

    fn plain_double(&self, parts: &[WordPartNode], span: Span) -> bool {
        let inside = (span.start.offset() + 1, span.end.offset() - 1);
        match parts {
            [] => inside.0 == inside.1,
            [part] => {
                matches!(part.kind, WordPart::Literal(LiteralText::Source))
                    && (part.span.start.offset(), part.span.end.offset()) == inside
                    && !self.slice(part.span).contains('\\')
            }
            _ => false,
        }
    }

    fn parts(&self, word: &NodeWord) -> Shape {
        let base = word.span.start.offset();
        let list = self.word_parts(word, base);
        shape(Parts {
            list,
            braces: word
                .brace_syntax
                .iter()
                .filter_map(|brace| brace_at(brace, base))
                .collect(),
        })
    }

    pub(super) fn declared(&self, start: usize, value: &NodeWord) -> Shape {
        let name = self
            .text
            .get(start..value.span.start.offset())
            .unwrap_or_default();
        let list = std::iter::once(Part::Text {
            text: name.to_string(),
            at: 0,
        })
        .chain(self.word_parts(value, start))
        .collect();
        shape(Parts {
            list,
            braces: Vec::new(),
        })
    }

    fn tiles(&self, nodes: &[WordPartNode], start: usize, end: usize) -> bool {
        let continued = |from: usize, to: usize| {
            self.text
                .get(from..to)
                .is_some_and(|gap| gap.split_terminator("\\\n").all(str::is_empty))
        };
        let mut at = start;
        for node in nodes {
            if !continued(at, node.span.start.offset()) {
                return false;
            }
            at = node.span.end.offset();
        }
        continued(at, end)
    }

    fn word_parts(&self, word: &NodeWord, base: usize) -> Vec<Part> {
        let (start, end) = (word.span.start.offset(), word.span.end.offset());
        match self.tiles(&word.parts, start, end) {
            true => word
                .parts
                .iter()
                .map(|part| self.part(part, base))
                .collect(),
            false => vec![Part::Unknown],
        }
    }

    fn part(&self, node: &WordPartNode, base: usize) -> Part {
        let at = node.span.start.offset().saturating_sub(base);
        match &node.kind {
            WordPart::Literal(text) => Part::Text {
                text: text.syntax_str(self.text, node.span).to_string(),
                at,
            },
            WordPart::ZshQualifiedGlob(glob) if plain(glob) => Part::Text {
                text: self.slice(node.span).to_string(),
                at,
            },
            WordPart::SingleQuoted { value, dollar } => {
                let raw = self.slice(value.span());
                let cooked = !value.is_source_backed() || !raw.contains('\\');
                let read = match dollar {
                    true => cooked && ansi_escapes(raw),
                    false => !raw.contains('\''),
                };
                match read {
                    true => Part::Quoted(value.slice(self.text).to_string()),
                    false => Part::Unknown,
                }
            }
            WordPart::DoubleQuoted {
                parts,
                dollar: false,
            } if self.tiles(
                parts,
                node.span.start.offset() + 1,
                node.span.end.offset() - 1,
            ) =>
            {
                Part::Double(parts.iter().map(|part| self.quoted(part)).collect())
            }
            WordPart::Variable(name) => param(name.as_str(), false, None, Operation::None),
            WordPart::ArrayAccess(reference) => {
                self.reference_part(reference, false, Operation::None)
            }
            WordPart::Parameter(expansion) => self.parameter(expansion),
            _ => Part::Unknown,
        }
    }

    fn quoted(&self, node: &WordPartNode) -> Part {
        match &node.kind {
            WordPart::Literal(text) => Part::Quoted(text.as_str(self.text, node.span).to_string()),
            WordPart::Variable(_) | WordPart::ArrayAccess(_) | WordPart::Parameter(_) => {
                self.part(node, 0)
            }
            _ => Part::Unknown,
        }
    }

    fn parameter(&self, expansion: &ParameterExpansion) -> Part {
        let lowered = match &expansion.syntax {
            ParameterExpansionSyntax::Bourne(BourneParameterExpansion::Access { reference }) => {
                Some((reference, Operation::None))
            }
            ParameterExpansionSyntax::Bourne(BourneParameterExpansion::Operation {
                reference,
                operator,
                operand_word_ast,
                colon_variant,
                ..
            }) => self
                .operation(operator, operand_word_ast.as_deref(), *colon_variant)
                .map(|operation| (reference, operation)),
            ParameterExpansionSyntax::Zsh(zsh) => {
                return self.modified(zsh).map_or(
                    Part::Unknown,
                    |(reference, operation, at_flag)| match self
                        .reference_part(reference, true, operation)
                    {
                        Part::Param(mut param) if at_flag.is_some() => {
                            param.subscript = param.subscript.or(at_flag);
                            Part::Param(param)
                        }
                        part => part,
                    },
                );
            }
            ParameterExpansionSyntax::Bourne(_) => None,
        };
        lowered.map_or(Part::Unknown, |(reference, operation)| {
            self.reference_part(reference, true, operation)
        })
    }

    fn reference_part(&self, reference: &VarRef, braced: bool, operation: Operation) -> Part {
        let subscript = reference.subscript.as_deref();
        let (subscript, operation) = match (subscript.map(NodeSubscript::selector), operation) {
            (None, operation) => (None, operation),
            (Some(Some(SubscriptSelector::At)), operation) => (Some(Subscript::All), operation),
            (Some(Some(SubscriptSelector::Star)), operation) => {
                (Some(Subscript::Joined), operation)
            }
            (Some(None), Operation::None) => match subscript.and_then(|node| self.index(node)) {
                Some(index) => (None, Operation::Index(index)),
                None => return Part::Unknown,
            },
            (Some(None), _) => return Part::Unknown,
        };
        param(reference.name.as_str(), braced, subscript, operation)
    }

    // `[(i)word]` and `[(I)word]`, with `e`: the index of the element that is `word`
    fn index(&self, subscript: &NodeSubscript) -> Option<Index> {
        let after = self.text.get(subscript.span().end.offset()..)?;
        let word = subscript.word_ast().filter(|_| after.starts_with(']'))?;
        let mut word = self.word_parts(word, word.span.start.offset());
        let Some(Part::Text { text, at }) = word.first_mut() else {
            return None;
        };
        let (flags, rest) = text.strip_prefix('(')?.split_once(')')?;
        let (last, exact) = match flags {
            "i" => (false, false),
            "I" => (true, false),
            "ie" | "ei" => (false, true),
            "Ie" | "eI" => (true, true),
            _ => return None,
        };
        *at += flags.len() + 2;
        *text = rest.to_string();
        Some(Index { last, exact, word })
    }

    fn operation(
        &self,
        operator: &ParameterOp,
        operand: Option<&NodeWord>,
        colon: bool,
    ) -> Option<Operation> {
        let word = match operand {
            Some(word) if word.has_active_brace_expansion() => return None,
            Some(word) => self.word_parts(word, word.span.start.offset()),
            None => Vec::new(),
        };
        match operator {
            ParameterOp::UseDefault => Some(Operation::Default { colon, word }),
            ParameterOp::UseReplacement => Some(Operation::Alternate { colon, word }),
            _ => None,
        }
    }

    fn modified<'n>(
        &self,
        zsh: &'n ZshParameterExpansion,
    ) -> Option<(&'n VarRef, Operation, Option<Subscript>)> {
        let all = matches!(zsh.modifiers.as_slice(), [flag] if flag.name == '@' && flag.argument.is_none());
        let bare = zsh.chained_subscripts.is_empty() && zsh.length_prefix.is_none();
        match (&zsh.target, &zsh.operation) {
            (
                ZshExpansionTarget::Reference(reference),
                Some(ZshExpansionOperation::Unknown { text, .. }),
            ) if bare && zsh.modifiers.is_empty() => Some((
                reference,
                Operation::Modifiers(text.slice(self.text).to_string()),
                None,
            )),
            (
                ZshExpansionTarget::Reference(reference),
                Some(ZshExpansionOperation::PatternOperation {
                    kind: ZshPatternOp::Filter,
                    operand_word_ast,
                    ..
                }),
            ) if bare && (all || zsh.modifiers.is_empty()) => {
                let base = operand_word_ast.span.start.offset();
                let pattern = self.word_parts(operand_word_ast, base);
                let at_flag = all.then_some(Subscript::All);
                Some((reference, Operation::Filter(pattern), at_flag))
            }
            _ => None,
        }
    }

    pub(super) fn pattern(&self, pattern: &Pattern) -> Shape {
        let base = pattern.span.start.offset();
        let mut list = Vec::new();
        for node in &pattern.parts {
            match &node.kind {
                PatternPart::Word(word) => list.extend(self.word_parts(word, base)),
                PatternPart::Group { .. } => list.push(Part::Unknown),
                PatternPart::Literal(_)
                | PatternPart::AnyString
                | PatternPart::AnyChar
                | PatternPart::CharClass(_) => list.push(Part::Text {
                    text: self.slice(node.span).to_string(),
                    at: node.span.start.offset().saturating_sub(base),
                }),
            }
        }
        shape(Parts {
            list,
            braces: Vec::new(),
        })
    }

    pub(super) fn operand(&self, expr: &ConditionalExpr) -> Shape {
        match expr {
            ConditionalExpr::Word(word) => self.word(word),
            ConditionalExpr::Pattern(pattern) => self.pattern(pattern),
            _ => Shape::Unparsed,
        }
    }
}

fn shape(parts: Parts) -> Shape {
    Shape::Parts(std::sync::Arc::new(parts))
}

fn param(name: &str, braced: bool, subscript: Option<Subscript>, operation: Operation) -> Part {
    Part::Param(Box::new(Param {
        name: name.to_string(),
        braced,
        subscript,
        operation,
    }))
}

// the parser's reading of these quotes is checked; one it may have cooked otherwise is declined
fn ansi_escapes(raw: &str) -> bool {
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && !chars.next().is_some_and(|c| "ntrabfveE\\'\"".contains(c)) {
            return false;
        }
    }
    true
}

fn plain(glob: &ZshQualifiedGlob) -> bool {
    glob.segments.iter().all(|segment| match segment {
        ZshGlobSegment::Pattern(pattern) => pattern.parts.iter().all(|part| {
            matches!(
                part.kind,
                PatternPart::Literal(_)
                    | PatternPart::AnyString
                    | PatternPart::AnyChar
                    | PatternPart::CharClass(_)
            )
        }),
        ZshGlobSegment::InlineControl(_) => false,
    })
}

fn brace_at(brace: &BraceSyntax, base: usize) -> Option<Brace> {
    let kind = match (brace.quote_context, brace.kind) {
        (
            BraceQuoteContext::Unquoted,
            BraceSyntaxKind::Expansion(BraceExpansionKind::CommaList),
        ) => BraceKind::List,
        (BraceQuoteContext::Unquoted, BraceSyntaxKind::Expansion(BraceExpansionKind::Sequence)) => {
            BraceKind::Sequence
        }
        (BraceQuoteContext::Unquoted, _) => BraceKind::Literal,
        _ => return None,
    };
    Some(Brace {
        start: brace.span.start.offset().checked_sub(base)?,
        end: brace.span.end.offset().checked_sub(base)?,
        kind,
    })
}
