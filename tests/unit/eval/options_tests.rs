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
    options.command(Known::Emulate, &[None]);
    assert_eq!(options.get(Opt::ShWordSplit), None);
    assert_eq!(options.emulation(), Some(&Emulation::Unnamed));

    let mut options = Options::default();
    options.command(Known::Emulate, &values(&["sh", "-c", "true"]));
    assert_eq!(options.get(Opt::ShWordSplit), Some(false));
    assert_eq!(options.emulation(), None);
}

fn set(words: &[&str]) -> Emulation {
    Emulation::Set(words.iter().map(|word| (*word).to_string()).collect())
}

#[test]
fn another_emulation_sets_the_options_zsh_sets_for_it() {
    let shown = |option: Option<bool>| match option {
        Some(true) => "on",
        Some(false) => "off",
        None => "unknown",
    };
    for words in [
        &["sh"][..],
        &["ksh"],
        &["csh"],
        &["zsh"],
        &["bash"],
        &["rksh"],
        &["tcsh"],
        &["-R", "sh"],
        &["-R", "csh"],
        &["sh", "-o", "extendedglob", "+o", "shwordsplit"],
    ] {
        let script = "setopt markdirs no_caseglob no_hashlistall nounset allexport\n\
            emulate \"$@\" -c 'for name in ${(s: :)NAMES}; do \
            print -r -- \"$name ${options[$name]}\"; done'";
        let names: Vec<&str> = OPTIONS.iter().map(|(name, _, _)| *name).collect();
        let ran = std::process::Command::new("zsh")
            .args(["-fc", script, "zsh"])
            .args(words)
            .env("NAMES", names.join(" "))
            .output()
            .unwrap();
        let zsh = String::from_utf8(ran.stdout).unwrap();
        let mut options = Options::default();
        let before = [
            "markdirs",
            "nocaseglob",
            "nohashlistall",
            "nounset",
            "allexport",
        ];
        options.command(Known::Setopt, &values(&before));
        options.emulate_code(
            &words
                .iter()
                .map(|word| (*word).to_string())
                .collect::<Vec<_>>(),
        );
        let build: String = OPTIONS
            .iter()
            .map(|(name, option, _)| format!("{name} {}\n", shown(options.get(*option))))
            .collect();
        assert_eq!(build, zsh, "{words:?}");
    }
}

#[test]
fn an_emulation_is_named_by_the_words_that_set_it_and_ends_as_zsh_ends_it() {
    let mut options = Options::default();
    options.command(Known::Emulate, &values(&["-L", "ksh"]));
    assert_eq!(options.emulation(), Some(&set(&["ksh"])));
    assert!(!options.known());
    options.command(Known::Emulate, &values(&["-R", "zsh"]));
    assert_eq!(options.emulation(), None);
    assert!(options.known());
    options.command(Known::Emulate, &values(&["-LR", "sh", "-o", "globdots"]));
    assert_eq!(
        options.emulation(),
        Some(&set(&["-R", "sh", "-o", "globdots"]))
    );
    options.command(Known::Emulate, &values(&["-l", "zsh"]));
    assert!(options.emulation().is_some());

    let mut options = Options::default();
    options.push_frame();
    options.command(Known::Emulate, &values(&["-L", "sh"]));
    options.pop_frame();
    assert_eq!(options.emulation(), None);
    assert_eq!(options.get(Opt::ShWordSplit), Some(false));

    options.push_frame();
    options.command(Known::Emulate, &values(&["sh"]));
    options.pop_frame();
    assert_eq!(options.emulation(), Some(&set(&["sh"])));

    let saved = Options::default();
    options.resume(&saved);
    assert_eq!(options, saved);
}

#[test]
fn paths_that_set_different_emulations_leave_one_the_build_cannot_name() {
    let own = Options::default();
    let mut sh = Options::default();
    sh.command(Known::Emulate, &values(&["sh"]));
    let mut ksh = Options::default();
    ksh.command(Known::Emulate, &values(&["ksh"]));

    let mut joined = own.clone();
    joined.merge(&sh);
    assert_eq!(joined.emulation(), Some(&set(&["sh"])));
    let mut joined = sh.clone();
    joined.merge(&own);
    assert_eq!(joined.emulation(), Some(&set(&["sh"])));
    joined.merge(&sh);
    assert_eq!(joined.emulation(), Some(&set(&["sh"])));
    joined.merge(&ksh);
    assert_eq!(joined.emulation(), Some(&Emulation::Unnamed));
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
