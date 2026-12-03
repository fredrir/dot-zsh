use super::*;

fn values(words: &[&str]) -> Vec<Option<String>> {
    words.iter().map(|word| Some((*word).to_string())).collect()
}

#[test]
fn setopt_and_unsetopt_switch_options_by_any_spelling() {
    let mut options = Options::default();
    assert_eq!(options.get(Opt::ExtendedGlob), Some(false));
    options.command(
        Known::Setopt,
        &values(&["EXTENDED_GLOB", "noglob", "dot_glob"]),
    );
    assert_eq!(options.get(Opt::ExtendedGlob), Some(true));
    assert_eq!(options.get(Opt::Glob), Some(false));
    assert_eq!(options.get(Opt::GlobDots), Some(true));
    options.command(Known::Unsetopt, &values(&["no_unset", "braceexpand"]));
    assert_eq!(options.get(Opt::Unset), Some(true));
    assert_eq!(options.get(Opt::IgnoreBraces), Some(true));
    options.command(Known::Set, &values(&["-o", "shwordsplit", "+o", "glob"]));
    assert_eq!(options.get(Opt::ShWordSplit), Some(true));
    assert_eq!(options.get(Opt::Glob), Some(false));
}

#[test]
fn unreadable_arguments_and_emulation_forget_every_option() {
    let mut options = Options::default();
    options.command(Known::Setopt, &[None]);
    assert_eq!(options.get(Opt::GlobSubst), None);

    let mut options = Options::default();
    options.command(Known::Emulate, &values(&["sh"]));
    assert_eq!(options.get(Opt::ShWordSplit), None);

    let mut options = Options::default();
    options.command(Known::Emulate, &values(&["sh", "-c", "true"]));
    assert_eq!(options.get(Opt::ShWordSplit), Some(false));
}

#[test]
fn local_options_restore_the_caller_options_at_function_exit() {
    let mut options = Options::default();
    options.push_frame();
    options.command(Known::Emulate, &values(&["-L", "zsh"]));
    options.command(Known::Setopt, &values(&["shwordsplit"]));
    options.pop_frame();
    assert_eq!(options.get(Opt::ShWordSplit), Some(false));

    options.push_frame();
    options.command(Known::Setopt, &values(&["shwordsplit"]));
    options.pop_frame();
    assert_eq!(options.get(Opt::ShWordSplit), Some(true));
}

#[test]
fn branches_that_disagree_leave_an_option_unknown() {
    let mut taken = Options::default();
    taken.command(Known::Setopt, &values(&["globdots"]));
    let mut skipped = Options::default();
    skipped.merge(&taken);
    assert_eq!(skipped.get(Opt::GlobDots), None);
    assert_eq!(skipped.get(Opt::Glob), Some(true));
}

#[test]
fn emulate_zsh_resets_options_except_the_ones_zsh_keeps() {
    let mut options = Options::default();
    options.command(
        Known::Setopt,
        &values(&["extendedglob", "markdirs", "allexport"]),
    );
    options.command(Known::Emulate, &values(&["zsh"]));
    assert_eq!(options.get(Opt::ExtendedGlob), Some(false));
    assert_eq!(options.get(Opt::AllExport), Some(false));
    assert_eq!(options.get(Opt::MarkDirs), Some(true));
    options.command(Known::Emulate, &values(&["-R", "zsh", "-o", "globdots"]));
    assert_eq!(options.get(Opt::MarkDirs), Some(false));
    assert_eq!(options.get(Opt::GlobDots), Some(true));
    assert!(options.known());
}

#[test]
fn set_switches_options_by_their_letters() {
    let mut options = Options::default();
    options.command(Known::Set, &values(&["-ya"]));
    assert_eq!(options.get(Opt::ShWordSplit), Some(true));
    assert_eq!(options.get(Opt::AllExport), Some(true));
    options.command(Known::Set, &values(&["+y", "-e"]));
    assert_eq!(options.get(Opt::ShWordSplit), Some(false));
    assert!(options.known());
}
