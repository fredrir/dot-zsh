use super::*;

#[test]
fn a_target_and_fold_commands_parse() {
    let config = Config::parse(
        r#"
output = ".cache/zsh/build"
ambient = ["HOME"]

[[target]]
name = "zshrc"
source = "shared/zsh/01-init.zsh"
env = ["shared/zsh/00-global.zsh"]

[fold]
commands = ["brew --prefix", "git  version"]
"#,
    )
    .unwrap();
    assert_eq!(config.targets[0].name, "zshrc");
    assert_eq!(config.fold.timeout_ms, 5000);
    assert_eq!(
        config.fold_commands(),
        vec![
            vec!["brew".to_string(), "--prefix".into()],
            vec!["git".into(), "version".into()]
        ]
    );
}

#[test]
fn unknown_keys_and_empty_commands_are_rejected() {
    assert!(Config::parse("output = \"x\"\nextra = 1\n").is_err());
    assert!(Config::parse("output = \"x\"\n[fold]\ncommands = [\" \"]\n").is_err());
}

#[test]
fn system_settings_parse_with_defaults() {
    let config = Config::parse(
        r#"
output = "x"

[[target]]
name = "zshrc"
source = "rc.zsh"
profile = "profile.zsh"
system = true

[system]
ambient = ["HOME"]
"#,
    )
    .unwrap();
    assert!(config.targets[0].system);
    assert_eq!(config.system.ambient, vec!["HOME".to_string()]);
    assert_eq!(config.system.path_helper_root, "");
    assert_eq!(config.system.dir, default_global_dir());
}

#[test]
fn the_global_dir_is_etc_zsh_where_a_distribution_has_it() {
    assert_eq!(global_dir(true, true), PathBuf::from("/etc"));
    assert_eq!(global_dir(false, true), PathBuf::from("/etc/zsh"));
    assert_eq!(global_dir(false, false), PathBuf::from("/etc"));
}

#[test]
fn a_profile_needs_its_target_to_compile_the_system_files() {
    let profile = "output = \"x\"\n[[target]]\nname = \"a\"\nsource = \"a\"\nprofile = \"p\"\n";
    assert!(Config::parse(profile).is_err());
    let twice = "output = \"x\"\n[[target]]\nname = \"a\"\nsource = \"a\"\nsystem = true\n[[target]]\nname = \"b\"\nsource = \"b\"\nsystem = true\n";
    assert!(Config::parse(twice).is_err());
}

#[test]
fn nothing_is_deferred_by_default() {
    let config = Config::parse("output = \"x\"\n").unwrap();
    assert!(!config.defer.compinit);
    assert!(config.defer.plugins.is_empty() && config.defer.files.is_empty());
    let config = Config::parse(
        r#"
output = "x"

[defer]
compinit = true
plugins = ["git"]
evals = ["*-completion"]
files = ["zsh/70-*.zsh"]
"#,
    )
    .unwrap();
    assert!(config.defer.compinit);
    assert_eq!(config.defer.evals, vec!["*-completion".to_string()]);
}

#[test]
fn bad_defer_patterns_and_unknown_keys_are_rejected() {
    assert!(Config::parse("output = \"x\"\n[defer]\nplugins = [\"[\"]\n").is_err());
    assert!(Config::parse("output = \"x\"\n[defer]\nlibs = [\"x\"]\n").is_err());
}

#[test]
fn a_missing_fold_table_keeps_the_default_timeout() {
    let config = Config::parse("output = \"x\"\n").unwrap();
    assert_eq!(config.fold.timeout_ms, 5000);
}

#[test]
fn an_empty_config_is_one_default_target() {
    let config = Config::parse("").unwrap();
    assert_eq!(config.output, None);
    assert_eq!(config.ambient, vec!["HOME".to_string(), "USER".into()]);
    assert_eq!(config.targets.len(), 1);
    let target = &config.targets[0];
    assert_eq!(target.name, "zshrc");
    assert!(target.source.is_none() && target.env.is_none() && target.profile.is_none());
    assert!(!target.system);
    assert!(config.verify.ignore.is_empty() && config.verify.env.is_empty());
}

#[test]
fn set_keys_replace_the_defaults() {
    let config = Config::parse("ambient = []\n[[target]]\nenv = []\n").unwrap();
    assert!(config.ambient.is_empty());
    assert_eq!(config.targets[0].name, "zshrc");
    assert_eq!(config.targets[0].env, Some(Vec::new()));
}

#[test]
fn two_targets_with_one_name_are_rejected() {
    assert!(Config::parse("[[target]]\n[[target]]\nname = \"zshrc\"\n").is_err());
    assert!(Config::parse("[[target]]\n[[target]]\nname = \"other\"\n").is_ok());
}

#[test]
fn a_target_name_is_one_plain_file_name() {
    for (written, name) in [
        ("", ""),
        (".", "."),
        ("..", ".."),
        ("a/b", "a/b"),
        ("/abs", "/abs"),
        ("dir/", "dir/"),
        ("a\\u0000b", "a\0b"),
    ] {
        let error = Config::parse(&format!("[[target]]\nname = \"{written}\"\n")).unwrap_err();
        assert!(
            matches!(&error, ConfigError::TargetName(rejected) if rejected == name),
            "{written}: {error}"
        );
    }
    assert_eq!(
        Config::parse("[[target]]\nname = \"a/b\"\n")
            .unwrap_err()
            .to_string(),
        "target \"a/b\": not a file name"
    );
    for name in ["zshrc", ".zshrc", "..rc", "a.b", "a b"] {
        assert!(
            Config::parse(&format!("[[target]]\nname = \"{name}\"\n")).is_ok(),
            "{name}"
        );
    }
}

#[test]
fn verify_patterns_parse_and_bad_ones_are_rejected() {
    let config =
        Config::parse("[verify]\nignore = [\"ATUIN_SESSION\"]\nenv = [\"WEZTERM_*\"]\n").unwrap();
    assert!(config.verify.ignored()[0].matches("ATUIN_SESSION"));
    assert!(config.verify.passed()[0].matches("WEZTERM_PANE"));
    assert!(Config::parse("[verify]\nenv = [\"[\"]\n").is_err());
    assert!(Config::parse("[verify]\nkeep = []\n").is_err());
}

#[test]
fn paths_are_absolute_from_home_or_from_the_config_directory() {
    let paths = Paths::new(Some(PathBuf::from("/cfg")), Some(PathBuf::from("/home/u")));
    let path = |path: &str| paths.path(Path::new(path)).unwrap();
    assert_eq!(path("/abs/rc.zsh"), PathBuf::from("/abs/rc.zsh"));
    assert_eq!(path("~/rc.zsh"), PathBuf::from("/home/u/rc.zsh"));
    assert_eq!(path("zsh/rc.zsh"), PathBuf::from("/cfg/zsh/rc.zsh"));
    assert_eq!(path("~x/rc.zsh"), PathBuf::from("/cfg/~x/rc.zsh"));
    assert_eq!(paths.pattern("~/zsh/7*.zsh").unwrap(), "/home/u/zsh/7*.zsh");
    assert_eq!(paths.pattern("/abs/*.zsh").unwrap(), "/abs/*.zsh");
    let odd = Paths::new(Some(PathBuf::from("/c[1]")), None);
    assert_eq!(odd.pattern("*.zsh").unwrap(), "/c[[]1[]]/*.zsh");
    assert!(odd.path(Path::new("~/rc.zsh")).is_err());
}
