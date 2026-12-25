use super::*;
use crate::syntax::fingerprint;

fn owned(text: &str) -> Vec<Option<(usize, usize)>> {
    let script = Script::parse(text.to_string()).unwrap();
    script
        .segments(&script.program.lists)
        .into_iter()
        .map(|segment| segment.map(|segment| (*segment.lines.start(), *segment.lines.end())))
        .collect()
}

#[test]
fn statements_own_their_lines_and_trailing_comments() {
    let text = "a=1\n# note\nif true; then\n  b\nfi\n\nc <<EOF\nbody\nEOF\nd\n";
    assert_eq!(
        owned(text),
        vec![Some((1, 2)), Some((3, 6)), Some((7, 9)), Some((10, 10))]
    );
}

#[test]
fn statements_on_one_line_share_a_segment() {
    assert_eq!(owned("a; b\nc\n"), vec![Some((1, 1)), Some((2, 2))]);
}

#[test]
fn anonymous_functions_reproduce_despite_counter_names() {
    assert_eq!(
        owned("() {\n  local x\n}\n() {\n  :\n}\n"),
        vec![Some((1, 3)), Some((4, 6))]
    );
}

#[test]
fn array_lines_starting_like_commands_stay_elements() {
    let text = "f() {\n  a=( do\n    if { [[\n    FOO=1 (x|y)\n  )\n}\nb=(\n  c\n)\n";
    let script = Script::parse(text.to_string()).unwrap();
    let Command::Function(function) = &script.program.lists[0].sublist.pipe.command else {
        panic!("function expected");
    };
    let one_line = parse("a=( do if { [[ FOO=1 (x|y) )").unwrap();
    assert_eq!(
        fingerprint(&function.body.lists),
        fingerprint(&one_line.lists)
    );
    assert_eq!(script.program.lists[1].line, 7);
    assert_eq!(
        script
            .segments(&script.program.lists)
            .into_iter()
            .map(|segment| segment.map(|segment| *segment.lines.end()))
            .collect::<Vec<_>>(),
        vec![Some(6), Some(9)]
    );
}

#[test]
fn a_comment_inside_an_array_ends_at_its_line() {
    let program = parse("a=( b # note\n  if )").unwrap();
    let Command::Simple(simple) = &program.lists[0].sublist.pipe.command else {
        panic!("simple command expected");
    };
    let Value::Array(values) = &simple.assigns[0].value else {
        panic!("array expected");
    };
    assert_eq!(
        values.iter().map(Word::text).collect::<Vec<_>>(),
        ["b", "if"]
    );
}

#[test]
fn text_parsed_again_reads_the_same() {
    let text = "f() {\n  [[ -n $1 ]] && print -r -- $1\n}\nf x\n";
    let first = parse(text).unwrap();
    let again = parse(text).unwrap();
    assert_eq!(fingerprint(&first.lists), fingerprint(&again.lists));
    assert_eq!(first.lists[1].span, again.lists[1].span);
    let error = parse("if true; then").err();
    assert!(error.is_some());
    assert_eq!(parse("if true; then").err(), error);
}

#[test]
fn subscripted_names_reprint_as_written() {
    for (text, expected) in [
        ("a[$k[(i)x]]+=(x y) print", "a[$k[(i)x]]+=(x y) print"),
        ("a['k]']=1 b[\\]]=2", "a['k]']=1 b[\\]]=2"),
        ("a[${b[1]}]=\"$(f)\" g", "a[${b[1]}]=\"$(f)\" g"),
        ("b=([k]=v [j]+=w)", "b=([k]=v [j]+=w)"),
        ("c=(x # note\n  y)", "c=(x y)"),
        (
            "local -a x=(\n  1 # one\n  2\n) m[k]=$z",
            "local -a x=(1 2) m[k]=$z",
        ),
    ] {
        let program = parse(text).unwrap();
        let Command::Simple(simple) = &program.lists[0].sublist.pipe.command else {
            panic!("simple command expected");
        };
        assert_eq!(reprint(simple).as_deref(), Some(expected), "{text}");
    }
}

#[test]
fn a_change_to_one_parse_of_a_text_leaves_every_other_as_it_was() {
    let text = "f() { one; { one; } }\ntwo\n";
    let before = fingerprint(&parse(text).unwrap().lists);
    let kept = parse(text).unwrap();

    let block = || Command::Group(parse("other").unwrap());
    let replaced = crate::syntax::replace_in_functions(&kept.lists, &|_| Some(block()));
    assert_ne!(fingerprint(&replaced), before);

    let mut changed = parse(text).unwrap();
    let Some(Command::Function(function)) = sole_command(&mut changed.lists[0]) else {
        panic!("{text}");
    };
    function.body.lists.clear();
    changed.lists.truncate(1);
    assert_ne!(fingerprint(&changed.lists), before);

    let mut taken = parse(text).unwrap().lists.into_iter();
    assert_eq!(taken.len(), 2);
    drop(taken.next());

    assert_eq!(fingerprint(&kept.lists), before);
    assert_eq!(fingerprint(&parse(text).unwrap().lists), before);
}

fn sole_command(list: &mut List) -> Option<&mut Command> {
    let pipe = &mut list.sublist.pipe;
    pipe.next.is_none().then_some(&mut pipe.command)
}
