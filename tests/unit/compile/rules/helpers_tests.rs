use super::*;

#[test]
fn the_shipped_file_defines_every_helper_but_omz_source() {
    let defined: Vec<Helper> = Helper::ALL
        .into_iter()
        .filter(|helper| {
            shipped()
                .get(helper.name())
                .is_some_and(|fingerprint| helper.recognizes(*fingerprint))
        })
        .collect();
    assert_eq!(
        defined,
        [
            Helper::AddPath,
            Helper::AddPluginPath,
            Helper::AddPlugins,
            Helper::AddFpath,
            Helper::HasCmd,
            Helper::CachedEval,
            Helper::Defer,
        ]
    );
    assert!(Helper::OmzSource.recognizes(OMZ_SOURCE));
}

#[test]
fn the_bundled_queue_is_the_shipped_one_under_dot_zsh_names() {
    let text = bundled_queue();
    let queue = Script::parse(text.to_string()).unwrap();
    let names: Vec<String> = definitions(&queue.program.lists).into_keys().collect();
    assert_eq!(
        names,
        [
            "_dot_zsh_defer",
            "_dot_zsh_defer_drain",
            "_dot_zsh_defer_flush",
            "_dot_zsh_defer_next",
            "_dot_zsh_defer_schedule",
            "_dot_zsh_defer_typeahead",
            "_dot_zsh_defer_unhook",
        ]
    );
    assert!(
        text.starts_with("typeset -ga _dot_zsh_defer_queue\n"),
        "{text}"
    );
    assert!(text.ends_with("zle -N _dot_zsh_defer_flush\n"), "{text}");
    assert!(!text.replace(BUNDLED_DEFER, "").contains("defer"), "{text}");
    let shipped = HELPERS.split_once("typeset -ga _defer_queue").unwrap().1;
    assert_eq!(text.lines().count(), shipped.lines().count());
}
