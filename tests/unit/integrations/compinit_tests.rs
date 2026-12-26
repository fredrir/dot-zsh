use super::*;

fn words(call: &str) -> Vec<String> {
    call.split(' ').map(str::to_string).collect()
}

#[test]
fn a_call_is_guarded_with_the_options_it_was_given() {
    assert_eq!(
        guarded(&words("compinit -i -d \"$ZSH_COMPDUMP\""), false).unwrap(),
        "if _dot_zsh_dump_current '' '' -i -d \"$ZSH_COMPDUMP\"; then\n\
         compinit -C -i -d \"$ZSH_COMPDUMP\" \"${_dot_zsh_dump_code[@]}\"\n\
         _dot_zsh_audited\n\
         else\n\
         {\n\
         compinit -i -d \"$ZSH_COMPDUMP\"\n\
         _dot_zsh_dump_stamp\n\
         } 9> >(exec >/dev/null 2>&1; _dot_zsh_dump_go && { { _dot_zsh_dump_link && { \
         _dot_zsh_dump_full=$(compinit -i -d \"$ZSH_COMPDUMP\" </dev/null >/dev/null; _dot_zsh_dump_state $?); \
         compinit -C -i -d \"$ZSH_COMPDUMP\" </dev/null; _dot_zsh_dump_settle } } & \
         _dot_zsh_dump_follows || wait })\n\
         fi\n"
    );
}

#[test]
fn the_guard_is_told_when_the_targets_code_shows_the_table_of_commands() {
    let first_line = |table| {
        let text = guarded(&words("compinit -u"), table).unwrap();
        text.lines().next().unwrap().to_string()
    };
    assert_eq!(first_line(true), "if _dot_zsh_dump_current '' 1 -u; then");
    assert_eq!(first_line(false), "if _dot_zsh_dump_current '' '' -u; then");
}

#[test]
fn a_dump_name_that_only_expands_parameters_is_read() {
    for call in [
        "compinit",
        "compinit -u",
        "compinit -d",
        "compinit -d ~/.cache/zcompdump",
        "compinit -u -d ${ZDOTDIR:-$HOME}/.zcompdump-$HOST",
        "compinit -d \"$XDG_CACHE_HOME/zsh/dump\" -i",
    ] {
        assert!(guarded(&words(call), false).is_some(), "{call}");
    }
}

#[test]
fn a_call_the_build_cannot_read_is_not_guarded() {
    for call in [
        "compinit -C",
        "compinit -D",
        "compinit -w",
        "compinit -d -i",
        "compinit -d $(dump)",
        "compinit -d dump*",
        "compinit -d ${dump:=x}",
        "compinit -d \"$dumps[1]\"",
        "compinit -d 'a'",
        "compinit -u extra",
        "compinit $options",
        "bashcompinit",
    ] {
        assert!(guarded(&words(call), true).is_none(), "{call}");
    }
}

// `?` stands for a word the build does not know
fn dump_of(args: &str) -> Option<Dumped> {
    let args: Vec<Option<String>> = args
        .split_whitespace()
        .map(|arg| (arg != "?").then(|| arg.to_string()))
        .collect();
    dumped(&args)
}

#[test]
fn the_dump_is_the_word_after_d_as_compinit_reads_its_options() {
    assert_eq!(dump_of(""), Some(Dumped::Default));
    assert_eq!(dump_of("-i -u -C -w -D"), Some(Dumped::Default));
    assert_eq!(dump_of("-d"), Some(Dumped::Default));
    assert_eq!(dump_of("-d file"), Some(Dumped::Word(1)));
    assert_eq!(dump_of("-u -d ? -i"), Some(Dumped::Word(2)));
    assert_eq!(dump_of("-d one -d two"), Some(Dumped::Word(3)));
    assert_eq!(dump_of("-d -C"), Some(Dumped::Default));
    assert_eq!(dump_of("-d -Q"), Some(Dumped::Default));
    assert_eq!(dump_of("-d -i"), Some(Dumped::Word(1)));
    assert_eq!(dump_of("-D -d file"), Some(Dumped::Word(2)));
    assert_eq!(dump_of("file -d other"), Some(Dumped::Default));
    assert_eq!(dump_of("-d one rest -d two"), Some(Dumped::Word(1)));
}

#[test]
fn an_option_the_build_does_not_know_leaves_the_dump_unknown() {
    assert_eq!(dump_of("?"), None);
    assert_eq!(dump_of("-u ? -d file"), None);
    assert_eq!(dump_of("-d file ?"), None);
}

fn found(text: &str) -> Option<Found> {
    let script = Script::parse(text.to_string()).unwrap();
    let lists = &script.program.lists;
    find(&script, lists, &script.segments(lists))
}

const KNOWN: &str = r#"_omz_compdump_has_metadata() {
  local -a lines
  [[ -r "$ZSH_COMPDUMP" ]] || return 1
  lines=("${(@f)$(<"$ZSH_COMPDUMP")}")
  (( ${lines[(Ie)$zcompdump_revision]} && ${lines[(Ie)$zcompdump_fpath]} ))
}
zcompdump_refresh=0
if ! _omz_compdump_has_metadata; then
  command rm -f "$ZSH_COMPDUMP"
  zcompdump_refresh=1
fi
if [[ "$ZSH_DISABLE_COMPFIX" != true ]]; then
  source "$ZSH/lib/compfix.zsh"
  unset _comp_secure
  compinit -i -d "$ZSH_COMPDUMP"
  [[ "$_comp_secure" == yes ]] && handle_completion_insecurities &|
else
  compinit -u -d "$ZSH_COMPDUMP"
fi
if (( zcompdump_refresh )) || ! _omz_compdump_has_metadata; then
  tee -a "$ZSH_COMPDUMP" &>/dev/null <<EOF

$zcompdump_revision
$zcompdump_fpath
EOF
fi
unset zcompdump_revision zcompdump_fpath zcompdump_refresh
unset -f _omz_compdump_has_metadata
"#;

#[test]
fn a_known_section_asks_once_and_keeps_its_own_lines_for_the_full_path() {
    let Some(Found::Section(section)) = found(KNOWN) else {
        panic!("not found");
    };
    assert_eq!(section.lines, 7..=28);
    let text = section.text(false);
    let (guard, rest) = text.split_once("fi; then\n").unwrap();
    assert_eq!(
        guard,
        "if if [[ \"$ZSH_DISABLE_COMPFIX\" != true ]]; then\n\
         _dot_zsh_dump_current \"$zcompdump_revision\"$'\\n'\"$zcompdump_fpath\" '' -i -d \"$ZSH_COMPDUMP\"\n\
         else\n\
         _dot_zsh_dump_current \"$zcompdump_revision\"$'\\n'\"$zcompdump_fpath\" '' -u -d \"$ZSH_COMPDUMP\"\n"
    );
    let (loaded, full) = rest.split_once("else\n{\nzcompdump_refresh=0\n").unwrap();
    assert!(!loaded.contains("_omz_compdump_has_metadata;"), "{loaded}");
    assert!(
        loaded.contains(
            "  compinit -C -i -d \"$ZSH_COMPDUMP\" \"${_dot_zsh_dump_code[@]}\"\n  _dot_zsh_audited\n"
        ),
        "{loaded}"
    );
    assert!(
        loaded.contains(
            "  compinit -C -u -d \"$ZSH_COMPDUMP\" \"${_dot_zsh_dump_code[@]}\"\n  _dot_zsh_audited\nfi\n"
        ),
        "{loaded}"
    );
    let own = KNOWN.split_once("zcompdump_refresh=0\n").unwrap().1;
    let (own, unsets) = own.split_once("unset zcompdump_revision").unwrap();
    let both = |args: &str| {
        format!(
            "_dot_zsh_dump_full=$(compinit{args} </dev/null >/dev/null; _dot_zsh_dump_state $?); \
             compinit -C{args} </dev/null"
        )
    };
    let copy = format!(
        "9> >(exec >/dev/null 2>&1; _dot_zsh_dump_go && {{ {{ _dot_zsh_dump_link && {{ \
         if [[ \"$ZSH_DISABLE_COMPFIX\" != true ]]; then {}; else {}; fi; \
         _dot_zsh_dump_settle }} }} & _dot_zsh_dump_follows || wait }})",
        both(" -i -d \"$ZSH_COMPDUMP\""),
        both(" -u -d \"$ZSH_COMPDUMP\"")
    );
    assert_eq!(
        full,
        format!("{own}_dot_zsh_dump_stamp\n}} {copy}\nunset zcompdump_revision{unsets}fi\n")
    );
}

#[test]
fn a_section_that_differs_anywhere_is_reported_with_its_fingerprint() {
    for (from, to) in [
        (
            "lines[(Ie)$zcompdump_fpath]",
            "lines[(Ie)$zcompdump_plugins]",
        ),
        ("command rm -f", "command rm"),
        ("compinit -u -d", "compinit -d"),
        ("tee -a", "tee"),
    ] {
        let found = found(&KNOWN.replace(from, to));
        assert!(matches!(found, Some(Found::Unrecognized(_))), "{from}");
    }
    assert!(found("zcompdump_refresh=0\n").is_none());
}
