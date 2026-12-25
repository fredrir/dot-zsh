use super::*;
use crate::syntax::script::{Script, parse, reprint};
use crate::syntax::{Assigned, Part};

fn owned(text: &str) -> Vec<Option<(usize, usize)>> {
    let script = Script::parse(text.to_string()).unwrap();
    script
        .segments(&script.program.lists)
        .into_iter()
        .map(|segment| segment.map(|segment| (*segment.lines.start(), *segment.lines.end())))
        .collect()
}

fn simple(program: &Program) -> &Simple {
    match &program.lists[0].sublist.pipe.command {
        Command::Simple(simple) => simple,
        _ => panic!("simple command expected"),
    }
}

fn texts(words: &[Word]) -> Vec<&str> {
    words.iter().map(Word::text).collect()
}

#[test]
fn simple_commands_reprint_to_the_same_command() {
    let program = parse(r#"x=1 source "$ZCONF/a b.zsh" 'q'"#).unwrap();
    assert_eq!(
        reprint(simple(&program)).unwrap(),
        r#"x=1 source "$ZCONF/a b.zsh" 'q'"#
    );
}

#[test]
fn incomplete_input_is_an_error() {
    assert!(parse("if true; then").is_err());
    assert!(parse("f() {\n  :").is_err());
    assert!(parse("cat <<EOF\nbody").is_err());
    assert!(parse("a &&").is_err());
    assert!(parse("echo $(").is_err());
    assert!(parse("a\n# trailing").is_ok());
}

#[test]
fn a_heredoc_ends_only_at_its_exact_closer() {
    assert!(parse("cat <<-X\n\tq\n\tX \nmore\n").is_err());
    let program = parse("cat <<EOF; b\nbody\nEOF\nc\n").unwrap();
    assert_eq!(program.lists[0].span, 0..22);
    assert_eq!(
        owned("cat <<EOF; b\nbody\nEOF\nc\n"),
        [Some((1, 3)), Some((4, 4))]
    );
}

#[test]
fn subshells_around_double_parens_parse_as_written() {
    let program = parse("if ((( a )) && [[ $s == x ]]); then :; fi\n").unwrap();
    let Command::If(node) = &program.lists[0].sublist.pipe.command else {
        panic!("if expected");
    };
    let Command::Subshell(inner) = &node.cond.lists[0].sublist.pipe.command else {
        panic!("subshell expected");
    };
    assert!(matches!(
        inner.lists[0].sublist.pipe.command,
        Command::Arith(_)
    ));
    let program = parse("(((a + 1) * 2)) && :\n").unwrap();
    assert!(matches!(
        program.lists[0].sublist.pipe.command,
        Command::Arith(_)
    ));
}

#[test]
fn words_carry_their_source_text() {
    let program = parse("a[k]+=1 b=(x [k]=v \"q r\") print -r -- $x[(I)--] 'y z'").unwrap();
    let simple = simple(&program);
    assert_eq!(simple.assigns[0].name.text(), "a[k]");
    assert!(simple.assigns[0].append);
    let Value::Array(values) = &simple.assigns[1].value else {
        panic!("array expected");
    };
    assert_eq!(texts(values), ["x", "[k]=v", "\"q r\""]);
    assert_eq!(
        texts(&simple.words),
        ["print", "-r", "--", "$x[(I)--]", "'y z'"]
    );
}

#[test]
fn declarations_and_builtins_read_as_words() {
    let program = parse("local -a x=(\n  1 # one\n  2\n) y=$z\nx=1 return 2\n").unwrap();
    assert_eq!(
        texts(&simple(&program).words),
        ["local", "-a", "x=(1 2)", "y=$z"]
    );
    let Command::Simple(builtin) = &program.lists[1].sublist.pipe.command else {
        panic!("simple command expected");
    };
    assert_eq!(texts(&builtin.words), ["return", "2"]);
    assert_eq!(builtin.assigns[0].name.text(), "x");
}

#[test]
fn a_bare_word_condition_reads_as_zsh_reads_it() {
    let program = parse("[[ x ]] && [[ -n y ]]").unwrap();
    let list = &program.lists[0].sublist;
    assert!(matches!(
        &list.pipe.command,
        Command::Cond(Cond::Unary(operator, operand)) if operator.text() == "-n" && operand.text() == "x"
    ));
    let Some((Logic::And, next)) = &list.next else {
        panic!("chain expected");
    };
    assert!(matches!(
        &next.pipe.command,
        Command::Cond(Cond::Unary(operator, operand)) if operator.text() == "-n" && operand.text() == "y"
    ));
    let fingerprint = |text: &str| crate::syntax::fingerprint(&parse(text).unwrap().lists);
    assert_eq!(
        fingerprint("[[ x && ( $y ) ]]"),
        fingerprint("[[ -n x && -n $y ]]")
    );
    assert_ne!(fingerprint("[[ x ]]"), fingerprint("[[ -z x ]]"));
}

#[test]
fn a_short_for_loop_with_several_names_keeps_its_body() {
    let program = parse("for k v (a b) :").unwrap();
    let Command::For(node) = &program.lists[0].sublist.pipe.command else {
        panic!("for expected");
    };
    assert_eq!(texts(&node.vars), ["k", "v"]);
    assert!(matches!(&node.list, ForList::Words(words) if texts(words) == ["a", "b"]));
    assert_eq!(node.body.lists.len(), 1);
    assert_eq!(
        crate::syntax::fingerprint(&program.lists),
        crate::syntax::fingerprint(&parse("for k v in a b; do :; done").unwrap().lists)
    );
}

#[test]
fn control_characters_in_the_source_are_plain_text() {
    let controls: String = ('\u{83}'..='\u{9f}').collect();
    let text = format!("print -r -- '{controls}' x{controls}y # {controls}\na=\"{controls}\"\n");
    let program = parse(&text).unwrap();
    assert_eq!(program.lists.len(), 2);
    let simple = simple(&program);
    assert_eq!(
        texts(&simple.words),
        [
            "print",
            "-r",
            "--",
            &format!("'{controls}'"),
            &format!("x{controls}y")
        ]
    );
    assert_eq!(
        reprint(simple).unwrap(),
        format!("print -r -- '{controls}' x{controls}y")
    );
    assert_eq!(owned(&text), [Some((1, 1)), Some((2, 2))]);
}

#[test]
fn chains_and_pipelines_keep_their_operators() {
    let program = parse("! a | b && c |& d || e &|").unwrap();
    let list = &program.lists[0];
    assert!(list.background && list.disown);
    let first = &list.sublist;
    assert!(first.negated);
    assert!(first.pipe.next.is_some() && !first.pipe.stderr);
    let Some((Logic::And, second)) = &first.next else {
        panic!("and expected");
    };
    assert!(second.pipe.stderr);
    assert!(matches!(second.next, Some((Logic::Or, _))));
}

#[test]
fn multiple_loop_variables_are_kept() {
    let program = parse("for k v in a b; do :; done").unwrap();
    let Command::For(node) = &program.lists[0].sublist.pipe.command else {
        panic!("for expected");
    };
    assert_eq!(texts(&node.vars), ["k", "v"]);
}

fn else_body(text: &str) -> Vec<List> {
    let program = parse(text).unwrap();
    let Command::If(node) = &program.lists[0].sublist.pipe.command else {
        panic!("if expected");
    };
    node.else_.as_ref().unwrap().lists.to_vec()
}

#[test]
fn a_block_starting_an_else_body_stays_in_it() {
    let block = else_body("if c; then\n  :\nelse\n  { a; }\nfi\n");
    assert!(
        matches!(block.as_slice(), [list] if matches!(list.sublist.pipe.command, Command::Group(_)))
    );
    let tried = else_body("if c; then\n  :\nelse\n{\na\n} always { TRY_BLOCK_ERROR=0 }\nfi\n");
    assert!(
        matches!(tried.as_slice(), [list] if matches!(list.sublist.pipe.command, Command::Try(_)))
    );
    assert!(parse("f() {\n  if c; then :; else\n    { a; }\n  fi\n}\n").is_ok());
}

#[test]
fn a_brace_form_else_reads_as_before() {
    let body = else_body("if [[ -n $c ]] {\n  a\n} else {\n  b\n}\n");
    assert!(
        matches!(body.as_slice(), [list] if matches!(list.sublist.pipe.command, Command::Simple(_)))
    );
}

#[test]
fn an_else_argument_is_not_marked() {
    let program = parse("print else\n{ a; }\nif c; then\n  :\nelse\n  { b; }\nfi\n").unwrap();
    assert_eq!(simple(&program).words.len(), 2);
    assert!(matches!(
        program.lists[1].sublist.pipe.command,
        Command::Group(_)
    ));
}

#[test]
fn statements_around_an_else_block_keep_their_lines() {
    let text = "if c; then\n  :\nelse\n  { a; }\nfi\nafter\n";
    let program = parse(text).unwrap();
    assert_eq!(program.lists[1].line, 6);
    assert_eq!(else_body(text)[0].line, 4);
    assert_eq!(owned(text), vec![Some((1, 5)), Some((6, 6))]);
}

fn arms(list: &List) -> (Vec<&'static str>, Vec<&'static str>) {
    let Command::If(node) = &list.sublist.pipe.command else {
        panic!("if expected");
    };
    let kinds = |program: &Program| {
        program
            .lists
            .iter()
            .map(|list| match list.sublist.pipe.command {
                Command::Simple(_) => "simple",
                Command::Group(_) => "block",
                Command::Try(_) => "try",
                _ => "other",
            })
            .collect()
    };
    (kinds(&node.then), node.else_.as_ref().map(kinds).unwrap())
}

#[test]
fn brace_and_then_forms_in_one_file_each_keep_their_else_body() {
    let text =
        "if [[ -n $c ]] {\n  a\n} else {\n  b\n}\nif d; then\n  :\nelse\n  { e; }\nfi\nafter\n";
    let program = parse(text).unwrap();
    assert_eq!(arms(&program.lists[0]), (vec!["simple"], vec!["simple"]));
    assert_eq!(arms(&program.lists[1]), (vec!["simple"], vec!["block"]));
    assert_eq!(program.lists[2].line, 11);
    assert_eq!(
        owned(text),
        vec![Some((1, 5)), Some((6, 10)), Some((11, 11))]
    );
}

#[test]
fn a_then_body_ending_in_a_block_keeps_the_else_block() {
    for (text, then) in [
        ("if c; then\n  { a; }\nelse\n  { b; }\nfi\n", "block"),
        (
            "if c; then\n{\na\n} always { TRY_BLOCK_ERROR=0 }\nelse\n{ b; }\nfi\n",
            "try",
        ),
        ("if c; then { a; } else\n{ b; }\nfi\n", "block"),
    ] {
        let program = parse(text).unwrap();
        assert_eq!(
            arms(&program.lists[0]),
            (vec![then], vec!["block"]),
            "{text}"
        );
    }
}

#[test]
fn an_else_after_a_brace_is_marked_as_its_if_reads() {
    let text = "if [[ -n $c ]] { a; } else { b; }\nif d; then { e; } else\n{ f; }\nfi\nafter\n";
    let program = parse(text).unwrap();
    assert_eq!(arms(&program.lists[0]), (vec!["simple"], vec!["simple"]));
    assert_eq!(arms(&program.lists[1]), (vec!["block"], vec!["block"]));
    assert_eq!(program.lists[2].line, 5);
}

#[test]
fn an_else_takes_then_from_its_own_if() {
    let text = "if a; then\n  if b; then c; fi\n  { d; } else\n{ e; }\nfi\n";
    let program = parse(text).unwrap();
    assert_eq!(
        arms(&program.lists[0]),
        (vec!["other", "block"], vec!["block"])
    );
}

fn rejected_or_read_as(text: &str, zsh: &str) {
    if let Ok(program) = parse(text) {
        assert_eq!(
            crate::syntax::fingerprint(&program.lists),
            crate::syntax::fingerprint(&parse(zsh).unwrap().lists),
            "{text}"
        );
    }
}

#[test]
fn a_semicolon_after_case_in_is_rejected_or_ignored() {
    rejected_or_read_as(
        "case $x in;\n  (a) b ;;\nesac\n",
        "case $x in (a) b ;; esac",
    );
}

#[test]
fn a_brace_group_the_parser_cannot_close_is_rejected_or_read_whole() {
    let text = "{\n  ${a/\\(/(}\n  ${g[(#i)x]}\n}\n";
    if let Ok(program) = parse(text) {
        let Command::Group(body) = &program.lists[0].sublist.pipe.command else {
            panic!("group expected");
        };
        let words: Vec<&str> = body
            .lists
            .iter()
            .map(|list| match &list.sublist.pipe.command {
                Command::Simple(simple) => simple.words[0].text(),
                _ => panic!("simple command expected"),
            })
            .collect();
        assert_eq!(words, ["${a/\\(/(}", "${g[(#i)x]}"]);
    }
}

#[test]
fn a_quote_in_a_comment_in_a_declared_array_is_rejected_or_ignored() {
    rejected_or_read_as("local a=(\n  # `x'\n)\n", "local a=()");
}

#[test]
fn an_if_closed_by_the_end_of_input_is_rejected_or_read_as_zsh_does() {
    rejected_or_read_as("if a; then\nif c\nfi\n", "if a; then if c; then fi; fi");
}

#[test]
fn nocorrect_is_dropped_before_a_command() {
    rejected_or_read_as("nocorrect noglob ls *", "noglob ls *");
    rejected_or_read_as("x=1 nocorrect nocorrect ls", "x=1 ls");
    rejected_or_read_as("'nocorrect' ls", "'nocorrect' ls");
}

fn lowered(program: &Program, list: usize) -> Vec<String> {
    let Command::Simple(simple) = &program.lists[list].sublist.pipe.command else {
        panic!("simple command expected");
    };
    simple
        .words
        .iter()
        .skip(1)
        .map(|word| match word.parts() {
            Some(parts) => format!("{:?}", parts.list),
            None => "unparsed".to_string(),
        })
        .collect()
}

#[test]
fn words_lower_into_the_parts_zsh_expands() {
    let program = parse(r#"print a\ b "x$y" ${w:-d}"#).unwrap();
    assert_eq!(
        lowered(&program, 0),
        [
            r#"[Text { text: "a", at: 0 }, Text { text: "\\ b", at: 1 }]"#,
            r#"[Double([Quoted("x"), Param(Param { name: "y", braced: false, subscript: None, operation: None })])]"#,
            r#"[Param(Param { name: "w", braced: true, subscript: None, operation: Default { colon: true, word: [Text { text: "d", at: 0 }] } })]"#,
        ]
    );
}

#[test]
fn quotes_the_parser_may_read_otherwise_are_left_unread() {
    let program = parse(
        "print \"x\\$\" $'\\u00e9' \"a\\\\b\" $'\\e'\nsetopt rc_quotes\nprint 'a''b'\na=($'\\x41')\n",
    )
    .unwrap();
    assert_eq!(
        lowered(&program, 0),
        [
            "[Unknown]",
            "[Unknown]",
            r#"[Double([Quoted("a\\b")])]"#,
            r#"[Quoted("\u{1b}")]"#
        ]
    );
    assert_eq!(lowered(&program, 2), ["[Unknown]"]);
    let Command::Simple(assign) = &program.lists[3].sublist.pipe.command else {
        panic!("simple command expected");
    };
    let Value::Array(values) = &assign.assigns[0].value else {
        panic!("array expected");
    };
    assert!(matches!(
        values[0].parts().unwrap().list.as_slice(),
        [Part::Unknown]
    ));
}

#[test]
fn a_function_after_nocorrect_is_rejected_or_read_as_zsh_does() {
    rejected_or_read_as("nocorrect f() { :; }", "f () { : }");
}

#[test]
fn parse_errors_name_their_line_and_column_once() {
    let Err(ParseError::Syntax(message)) = parse("a=1\nif true; then\n  print (\nfi\n") else {
        panic!("syntax error expected");
    };
    assert!(message.starts_with("line 3, column "), "{message}");
    assert!(!message.contains("parse error"), "{message}");
}

fn assigned(words: &[Word]) -> Vec<String> {
    words
        .iter()
        .flat_map(|word| &word.expansions().assigned)
        .map(|assigned| match assigned {
            Assigned::Name(name) => name.clone(),
            Assigned::Dynamic => "*".to_string(),
        })
        .collect()
}

#[test]
fn words_name_the_parameters_their_expansions_assign() {
    let program = parse(
        ": ${a:=1} ${b::=2} ${c=3} ${(f)d:=4} ${map[k]:=5} ${e:-6} ${#f} ${=g} '${h:=7}' $(: ${i:=8}) \"${j:=9}\" ${(P)k:=10} $(( n++ )) $(print $(( m = 1 )))",
    )
    .unwrap();
    assert_eq!(
        assigned(&simple(&program).words),
        ["a", "b", "c", "d", "map[k]", "j", "*", "n"]
    );
}

#[test]
fn arithmetic_is_read_from_the_typed_tree() {
    let program = parse("(( x = 1, y += 2, z == 3, ++a, b--, c[i] = 5, w[(I)--o] ))").unwrap();
    let Command::Arith(expr) = &program.lists[0].sublist.pipe.command else {
        panic!("arithmetic expected");
    };
    assert_eq!(
        assigned(std::slice::from_ref(expr)),
        ["x", "y", "a", "b", "c[i]"]
    );
    let program = parse("let 'p = 1' q++ $r=2").unwrap();
    assert_eq!(assigned(&simple(&program).words), ["p", "q", "*"]);
}

fn control(text: &str) -> Option<(Flow, &str)> {
    let program = parse(text).unwrap();
    let control = simple(&program).control.clone()?;
    Some((control.flow, &text[control.span]))
}

#[test]
fn leaving_commands_are_typed_with_their_span() {
    assert_eq!(
        control("x=1 exit 3 >/dev/null"),
        Some((Flow::Exit, "exit 3"))
    );
    assert_eq!(
        control("builtin return 1"),
        Some((Flow::Return, "return 1"))
    );
    assert_eq!(control("\\return"), Some((Flow::Return, "\\return")));
    assert_eq!(
        control("noglob 'break' 2"),
        Some((Flow::Break, "'break' 2"))
    );
    assert_eq!(control("continue"), Some((Flow::Continue, "continue")));
    assert_eq!(control("command return"), None);
    assert_eq!(control("print return"), None);
}

#[test]
fn exec_with_a_command_ends_the_shell_and_without_one_does_not() {
    for text in [
        "exec zsh",
        "exec -l zsh",
        "exec -a name zsh -i",
        "builtin exec tmux",
        "exec - zsh",
    ] {
        assert_eq!(
            control(text).map(|(flow, _)| flow),
            Some(Flow::Exec),
            "{text}"
        );
    }
    for text in [
        "exec >/dev/null 2>&1",
        "exec",
        "exec -a name",
        "exec $cmd",
        "command exec zsh",
    ] {
        assert_eq!(control(text), None, "{text}");
    }
}
