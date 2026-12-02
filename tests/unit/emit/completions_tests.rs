use super::*;
use crate::syntax::script::Script;

const CLAP: &str = r#"#compdef tool

autoload -U is-at-least

_tool() {
    _arguments '--help[Print help]' ":: :_tool_commands"
}

(( $+functions[_tool_commands] )) ||
_tool_commands() {
    local commands; commands=()
    _describe -t commands 'tool commands' commands "$@"
}

if [ "$funcstack[1]" = "_tool" ]; then
    _tool "$@"
else
    compdef _tool tool
fi
"#;

const COBRA: &str = r#"#compdef other
compdef _other other

# zsh completion for other
__other_debug()
{
    :
}

_other()
{
    __other_debug
}

# don't run the completion function when being source-ed or eval-ed
if [ "$funcstack[1]" = "_other" ]; then
    _other
fi
"#;

fn script(text: &str) -> Script {
    Script::parse(text.to_string()).unwrap()
}

fn write(completions: &Completions, dry_run: bool) -> Result<Written> {
    let changes = completions.changes();
    if !dry_run {
        changes.apply()?;
    }
    Ok(changes.written())
}

#[test]
fn writing_replaces_the_directory_contents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("zshrc.completions");
    let produce = |texts: &[&str]| {
        let mut completions = Completions::new(path.clone());
        completions.place();
        for text in texts {
            completions.take(&script(text)).unwrap();
        }
        completions
    };

    let first = produce(&[CLAP, COBRA]);
    assert_eq!(
        write(&first, true).unwrap(),
        Written {
            changed: true,
            bindings: true
        }
    );
    assert!(!path.exists());
    write(&first, false).unwrap();
    assert_eq!(fs::read_to_string(path.join("_tool")).unwrap(), CLAP);
    assert_eq!(write(&first, false).unwrap(), Written::default());

    let body = CLAP.replace("Print help", "Print the help");
    let changed = produce(&[&body, COBRA]);
    assert_eq!(
        write(&changed, false).unwrap(),
        Written {
            changed: true,
            bindings: false
        }
    );

    let rebound = CLAP
        .replace("#compdef tool", "#compdef tool t2")
        .replace("compdef _tool tool", "compdef _tool tool t2");
    let removed = produce(&[&rebound]);
    assert_eq!(
        write(&removed, true).unwrap(),
        Written {
            changed: true,
            bindings: true
        }
    );
    assert!(path.join("_other").exists());
    write(&removed, false).unwrap();
    assert!(!path.join("_other").exists());
    assert_eq!(fs::read_to_string(path.join("_tool")).unwrap(), rebound);
}
