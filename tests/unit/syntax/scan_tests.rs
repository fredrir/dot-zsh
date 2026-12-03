use super::*;

fn substitutions(text: &str) -> Vec<(&str, bool, bool)> {
    scan(text)
        .substitutions
        .iter()
        .map(|found| (&text[found.inner.clone()], found.quoted, found.in_param))
        .collect()
}

fn zero_forms(text: &str) -> Vec<(&str, ZeroForm)> {
    scan(text)
        .zero_refs
        .iter()
        .map(|zero| (&text[zero.range.clone()], zero.form))
        .collect()
}

#[test]
fn substitutions_record_their_quoting() {
    assert_eq!(
        substitutions(r#"a=$(brew --prefix)/x; eval "$(fzf --zsh)""#),
        vec![("brew --prefix", false, false), ("fzf --zsh", true, false)]
    );
}

#[test]
fn substitutions_nested_in_parameters_are_marked() {
    assert_eq!(
        substitutions(r#"v="${${(As: :)$(git version)}[3]}""#),
        vec![("git version", true, true)]
    );
}

#[test]
fn backticks_are_substitutions() {
    assert_eq!(
        substitutions("eval `path_helper -s`"),
        vec![("path_helper -s", false, false)]
    );
}

#[test]
fn single_quotes_and_comments_hide_expansions() {
    assert!(substitutions("echo '$(no)' # $(no)\n").is_empty());
    assert!(scan("print '$0'").zero_refs.is_empty());
}

#[test]
fn quoted_heredocs_are_literal_and_plain_ones_expand() {
    let text = "cat <<'EOF'\n$(no) $0\nEOF\ncat <<EOF\n$(yes)\nEOF\necho $(after)\n";
    assert_eq!(
        substitutions(text),
        vec![("yes", true, false), ("after", false, false)]
    );
    assert!(scan(text).zero_refs.is_empty());
}

#[test]
fn a_herestring_is_not_a_heredoc() {
    let found = scan("x=$(sed 's/ *$//' <<< \"$cmd\")\necho $(after)\n");
    assert_eq!(found.substitutions.len(), 2);
}

#[test]
fn a_case_pattern_does_not_close_its_substitution() {
    let text = "x=$(case $y in\n  a) print a ;;\nesac)\n";
    assert_eq!(
        substitutions(text),
        vec![("case $y in\n  a) print a ;;\nesac", false, false)]
    );
}

#[test]
fn substitutions_in_arithmetic_backticks_and_process_substitutions_are_found() {
    let text = "n=$(( $(< file) + 1 ))\nprint `a $(b)` <(c $(d))\n";
    let mut inner: Vec<&str> = substitutions(text)
        .iter()
        .map(|(inner, ..)| *inner)
        .collect();
    inner.sort_unstable();
    assert_eq!(inner, ["< file", "a $(b)", "b", "d"]);
}

#[test]
fn zero_references_are_found_in_every_form() {
    let text = r#"a=$0 b=$0:h c="${0:A:h}" d=${${(%):-%x}:a} e=${(%):-%N} f=${(M)0:#/*} g=${#0}"#;
    assert_eq!(
        zero_forms(text),
        vec![
            ("$0", ZeroForm::Name),
            ("$0", ZeroForm::Name),
            ("${0:A:h}", ZeroForm::Name),
            ("${(%):-%x}", ZeroForm::Prompt { file: true }),
            ("${(%):-%N}", ZeroForm::Prompt { file: false }),
            ("${(M)0:#/*}", ZeroForm::Name),
            ("${#0}", ZeroForm::Name),
        ]
    );
    assert!(scan(text).zero_refs[3].in_param);
}

#[test]
fn zero_references_inside_patterns_and_subshells_are_found() {
    let text = r#"0="${${ZERO:-${0:#$ZSH_ARGZERO}}:-${(%):-%N}}"; print <(print $0)"#;
    assert_eq!(
        zero_forms(text),
        vec![
            ("${0:#$ZSH_ARGZERO}", ZeroForm::Name),
            ("${(%):-%N}", ZeroForm::Prompt { file: false }),
            ("$0", ZeroForm::Name),
        ]
    );
}

#[test]
fn positional_parameters_past_zero_are_not_zero() {
    assert!(scan("echo $01 ${01}").zero_refs.is_empty());
}

#[test]
fn text_that_does_not_parse_reports_nothing() {
    assert!(scan("echo \"$(open)").substitutions.is_empty());
    assert!(scan("echo $0 $(open").zero_refs.is_empty());
}

#[test]
fn statements_are_read_relative_to_where_they_start() {
    let text = "a=1\nprint $(b) $0\n";
    let program = crate::syntax::script::parse(text).unwrap();
    let found = within(&program.lists[1..], 4);
    assert_eq!(found.substitutions[0].range, 6..10);
    assert_eq!(found.zero_refs[0].range, 11..13);
}
