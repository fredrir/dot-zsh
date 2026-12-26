# dot-zsh reference

Complete reference for `dot-zsh`: the command line, config file schema, build output, compilation and runtime behavior, helpers, zsh-autosuggestions support, and verification. For the overview, see the [README](../README.md).

Install with `cargo install --locked --git https://github.com/fredrir/dot-zsh`.

## Contents

- [CLI](#cli)
  - [Commands](#commands)
  - [Options](#options)
  - [Output and exit status](#output-and-exit-status)
  - [JSON](#json)
- [Configuration](#configuration)
  - [Paths](#paths)
  - [Top-level keys](#top-level-keys)
  - [Targets](#targets)
  - [System](#system)
  - [Defer](#defer)
  - [Fold](#fold)
  - [Validation](#validation)
- [Build output](#build-output)
  - [Wordcode](#wordcode)
  - [Build cache](#build-cache)
  - [Unchanged inputs](#unchanged-inputs)
  - [Completion dump](#completion-dump)
  - [Wordcode of the dump](#wordcode-of-the-dump)
- [Compilation model](#compilation-model)
  - [Build order](#build-order)
  - [Bundle layout](#bundle-layout)
  - [Inlined code](#inlined-code)
  - [Folded commands](#folded-commands)
  - [Deferred code](#deferred-code)
  - [Native rewrites](#native-rewrites)
  - [Listings](#listings)
  - [Build-time decisions](#build-time-decisions)
  - [What a build fixes](#what-a-build-fixes)
  - [Build state](#build-state)
  - [Emulation](#emulation)
  - [Code the build cannot read](#code-the-build-cannot-read)
- [Runtime semantics](#runtime-semantics)
  - [Global startup files](#global-startup-files)
  - [Deferred code at runtime](#deferred-code-at-runtime)
  - [Aliases](#aliases)
  - [Errors](#errors)
- [Helpers](#helpers)
- [zsh-autosuggestions](#zsh-autosuggestions)
- [Verify](#verify)
- [Switches](#switches)

## CLI

`dot-zsh` builds every target in the config file. A command selects another operation. The config file is `--config`, else `${XDG_CONFIG_HOME:-$HOME/.config}/dot-zsh/config.toml` when it exists; without one, every key takes its default.

### Commands

| Command | Arguments | Description |
| --- | --- | --- |
| `dot-zsh` | none | Compiles the zsh startup config into one bundle with fixed command output folded in. |
| `dot-zsh where` | `<NAME>...` | Prints the file and line where bundled shell functions were defined. One or more names are required. |
| `dot-zsh verify` | none | Compares the state a login shell reaches from the bundle and from the sources. |

### Options

`--config` and `--help` are global. The other options belong to the command named in the Scope column.

| Option | Scope | Description |
| --- | --- | --- |
| `--config <FILE>` | all commands | Reads the config from `FILE`; an unreadable `FILE` is an error. Defaults to `${XDG_CONFIG_HOME:-$HOME/.config}/dot-zsh/config.toml` when it exists. |
| `-h`, `--help` | all commands | Shows help for the selected command and exits. |
| `-n`, `--dry-run` | `dot-zsh` | Shows whether the bundle would change without writing it. |
| `--json` | `dot-zsh` | Prints the targets as JSON. |
| `--json` | `verify` | Prints the differences as JSON; conflicts with `--verbose`. |
| `-v`, `--verbose` | `verify` | Shows differing values in full; multi-line ones as a diff. |
| `-d`, `--direct` | `verify` | Sources the first target's bundle in place of `.zshrc`, for one `.zshrc` does not load. |
| `--completions <SHELL>` | `dot-zsh` only | Prints a shell completion script for the named shell and exits. Values: `bash`, `elvish`, `fish`, `powershell`, `zsh`. Cannot be combined with other arguments. |
| `-V`, `--version` | `dot-zsh` only | Prints the version and exits. |

### Output and exit status

Building prints one line per target:

```text
<name>  <path>  <status>  <N> inlined  <N> folded  <N> deferred
```

`<status>` is `current`, `would update` (with `--dry-run`), or `updated`. When the target sets `system = true`, `  system compiled` or `  system left to zsh` is appended. Each refreshed completion dump adds a line `<path>  completion dump refreshed`. Warnings and skipped notes go to stderr as `dot-zsh: <note>`.

With `--dry-run` the status, notes, and refreshed dumps are what the build would report, except what only writing finds: a failed write or `zcompile`. A dry run still runs every build command whose output is not in the [build cache](#build-cache), side effects included: folded and `cached_eval` commands, completion jobs, and the zsh-autosuggestions recording shell. When [nothing the last build read has changed](#unchanged-inputs), a build, a dry run and `--json` print what that build recorded, and run nothing.

A note about the user's own file is a warning; any other is a skipped note. A file in a git checkout is own when a target's `source`, `env`, or `profile` file, symlinks resolved, is in the same checkout. A `.git` file with a `gitdir:` line, as in a submodule or a linked worktree, makes its directory a checkout of its own. A file in no checkout is own when it is under the config file's directory or a target file's directory.

Errors are printed as `dot-zsh: <message>` on stderr and exit 1. A successful build exits 0. A note or error that spans lines carries the prefix on every line. A file error reads `<path>: <action>: <reason>`, such as `<path>: read: Permission denied`.

`dot-zsh where` prints `<name>  <file:line>` for each name. A name that is not a bundled function prints `dot-zsh: <name>: not a bundled function` on stderr; the remaining names are still checked, and the command exits 1 if any name was missing.

`dot-zsh verify` prints `bundle matches sources` and exits 0 when there are no differences. Otherwise it prints the differing table, then each name with short bundle and sources excerpts, and exits 1; `--verbose` prints full values instead, with multi-line values as a unified diff. Stale bundles are reported on stderr as `dot-zsh: <bundle>: stale`, but do not by themselves change the exit status. A bundle that is not built, whose `.zwc` is not current, or that `.zshrc` does not load is a fatal error and exits 1.

### JSON

`dot-zsh --json` prints a JSON array of target objects with the fields `name`, `path`, `changed`, `inlined`, `folded`, `deferred`, `warnings`, `skipped`, `system`, and `refreshed`. `system` is `null` when the target does not set `system`, and otherwise reports whether the global startup files were compiled (`true`) or left to zsh (`false`).

`dot-zsh verify --json` prints an object with `stale` (bundle paths) and `differences`. Each difference has `table`, `name`, `bundle`, `sources`, and an `excerpt` object with `bundle` and `sources` strings cut to 60 characters. The exit status remains 0 or 1 as for the text output.

## Configuration

The build reads the file `--config` names, else `${XDG_CONFIG_HOME:-$HOME/.config}/dot-zsh/config.toml` when it exists. The file is optional and so is every key in it; without it, every key takes its default. Unknown keys are rejected at every level.

### Paths

Every path value (`output`, `source`, `env`, `profile`, `[system].dir`, `[defer].files`) is read the same way: an absolute path stays as written, a leading `~/` is the home directory, and anything else is relative to the directory of the config file as named or found. `[defer].files` patterns are matched against a sourced file's path under the same rule.

### Top-level keys

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `output` | path (string) | `${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh` | Build directory; holds `<name>.zsh`, its sidecars, and `commands.json`. |
| `ambient` | array of strings | `["HOME", "USER"]` | Variable names the build reads from its own environment and treats as known while compiling a target's code. A name absent from the environment is known unset. A set list replaces the default. `ZDOTDIR` is always read this way. Commands the build runs see only these, the caller's `HOME`, `USER`, `LOGNAME`, `SHELL`, `TMPDIR`, `TERM`, `TERMINFO`, `TERMINFO_DIRS`, `COLORTERM`, `LANG`, `LC_*` but `LC_TERMINAL` and `LC_TERMINAL_VERSION`, `TZ`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`, and `XDG_STATE_HOME`, the variables compiled code has exported with a known value (one whose value the build does not know is left out), and `PATH` as compiled. |
| `target` | array of tables | one target with every default | `[[target]]` entries; each produces a bundle. |
| `fold` | table | defaults | Commands folded at build time; see [Fold](#fold). |
| `system` | table | defaults | Global startup file settings; see [System](#system). |
| `defer` | table | defaults | Code run after the first prompt; see [Defer](#defer). |
| `verify` | table | defaults | `dot-zsh verify` settings; see [Verify](#verify). |

### Targets

Each `[[target]]` describes one bundle and its sidecars.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | string | `zshrc` | Bundle basename, one file name: `<name>.zsh`, `<name>.zsh.zwc`, `<name>.origins`, `<name>.completions/`, `<name>.rcs.zsh`. |
| `source` | path (string) | `${ZDOTDIR:-$HOME}/.zshrc` | Startup file to compile. |
| `env` | array of paths | `$HOME/.zshenv` if it exists, else `$ZDOTDIR/.zshenv` if it exists, else `[]` | Files analyzed for their effect on build state; not emitted. Their aliases are known while the global startup files are analyzed, and their state is known when the target's `source` compiles. `[]` means none. |
| `profile` | path (string) | none | File linked as `~/.zprofile` and compiled into the login block. Requires `system = true`. |
| `system` | boolean | `false` | `true`: compiles the global `zprofile` and `zshrc` into this target. At most one target may set it. |

`ZDOTDIR` is the build's environment variable; when it is not set, it is the value `~/.zshenv` assigns, read by the build or, when the build cannot tell, by zsh. `verify` and the completion dumps use the same directory.

### System

The `[system]` table is used by a target with `system = true`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `dir` | path (string) | `/etc` on macOS; elsewhere `/etc/zsh` if it is a directory, else `/etc` | Directory zsh was built to read the global `zprofile` and `zshrc` from. |
| `ambient` | array of strings | `[]` | Variables known while the global files run, with `ZDOTDIR`. `PATH` is never known there. |
| `path_helper_root` | string | `""` | Prefix for `/etc/paths` and `/etc/manpaths`, used as `PATH_HELPER_ROOT`. |

### Defer

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `compinit` | boolean | `false` | Defer oh-my-zsh's statements from the dump path to `_omz_source`. |
| `plugins` | array of strings | `[]` | oh-my-zsh plugin names; glob patterns. |
| `evals` | array of strings | `[]` | `cached_eval` names; glob patterns. |
| `files` | array of strings | `[]` | Sourced files, a file oh-my-zsh sources among them; glob patterns, read as [paths](#paths). |

### Fold

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `commands` | array of strings | `[]` | Commands whose output is folded at build time. Each entry is split on whitespace into a program and arguments and matched exactly; the program is matched by file name. |
| `timeout_ms` | integer | `5000` | Timeout for each command run for folding, in milliseconds. |

### Validation

- No two targets may share a `name`.
- A target `name` is one file name: not empty, `.`, `..`, or containing `/`.
- A target with `profile` must also set `system = true`.
- At most one target may set `system = true`.
- Every `[fold].commands` entry must have a non-whitespace program.
- Every `[defer].plugins`, `[defer].evals`, `[defer].files`, `[verify].ignore`, and `[verify].env` entry must be a valid glob pattern.

## Build output

The `output` key in the config sets the build directory; the paths here use the default `~/.cache/dot-zsh` and the target name `zshrc` as examples.

| Path | What it is |
| --- | --- |
| `~/.config/dot-zsh/config.toml` | Input, optional: targets, ambient variables, commands folded at build time, deferred code. |
| `~/.cache/dot-zsh/zshrc.zsh` | Bundle. |
| `~/.cache/dot-zsh/zshrc.zsh.zwc` | Wordcode for the bundle; see [Wordcode](#wordcode). |
| `~/.cache/dot-zsh/zshrc.origins` | Function name to defining `file:line`; read by `dot-zsh where` and the bundle's `type`/`whence`. |
| `~/.cache/dot-zsh/zshrc.completions/` | `cached_eval` output that is an autoloadable `#compdef` script; first in `fpath` at a deferred `compinit`, loaded on the first Tab. |
| `~/.cache/dot-zsh/commands.json` | Build cache; see [Build cache](#build-cache). |
| `~/.cache/dot-zsh/inputs.json` | What the last build read and what it printed; see [Unchanged inputs](#unchanged-inputs). |
| `~/.cache/dot-zsh/zshrc.rcs.zsh` | Guard sourced by `~/.zshenv`; written only when every global startup file compiled. |
| `~/.local/share/dot-zsh/helpers.zsh` | The [helpers](#helpers); written when missing or different. Its directory is `${XDG_DATA_HOME:-$HOME/.local/share}/dot-zsh`, not `output`. |
| `$ZSH_CACHE_DIR/completions/_NAME` | Completion file an oh-my-zsh plugin's background job rewrites on each start; written by the build. |
| `<dump>.fpath` | Stamp beside a completion dump, written after a shell ran a full `compinit` on it; see [Completion dump](#completion-dump). |
| `<dump>.fpath.<id>` | A second name (hard link) for the dump's file, which ties the stamp to that file; see [Completion dump](#completion-dump). |
| `<dump>.fpath.<id>.go` | Empty; there while a stamp is being written. |
| `<dump>.fpath.<id>.zwc` | Wordcode compiled from it, for a dump with no `.zwc` beside it; see [Wordcode of the dump](#wordcode-of-the-dump). |
| Target `profile` | `~/.zprofile` (macOS); the target's `profile` file is linked there. |

### Wordcode

The build compiles the wordcode file (`.zwc`) with `$SHELL` if that is zsh, else `zsh` on `PATH`. A shell that read the bundle as text (`$ZSH_EVAL_CONTEXT` does not end in `filecode`) recompiles it in the background; zsh does this when the wordcode is older or from another zsh version. It runs `sync` on its staging file before it moves it over the `.zwc` (where `sync` takes no file, as on macOS, it syncs every file system), since zsh runs a `.zwc` whose header is intact even when the rest is not. Otherwise no process starts.

A build that changes the bundle compiles the new text first, beside the bundle under a hidden name as long as the bundle's. A bundle zsh cannot parse is an error of the build: it prints `<bundle>:<line>: zsh cannot parse the bundle near ...` with the line, exits 1, leaves the bundle, its wordcode and the other outputs as they were, and leaves no record. Otherwise the build removes the old `.zwc`, writes the bundle and then puts the wordcode in place with the bundle's name where the hidden one was, which makes it the file zsh compiles from the bundle itself; the old `.zwc` goes first since zsh also loads a `.zwc` from the same second as its source. Where the text cannot be put aside, or zsh makes no wordcode there for another reason, the bundle is compiled in place after it is written. A dry run does not compile and so does not find a bundle zsh cannot parse.

### Build cache

`commands.json` keeps `[fold].commands` output and `cached_eval` output between builds, along with other build results. An entry is reused until its key changes:

- the program: its resolved path, mtime, size, or the environment it runs with;
- a `#!` script: also until its git checkout's commit changes; outside a git checkout it is not kept;
- zsh's check of respelled generated code: until zsh changes;
- whether zsh reads a text under an emulation as under its own (see [Emulation](#emulation)): until zsh changes;
- the words of a pattern that names files: until zsh, a name the pattern could match, or the locales it was asked under change;
- the locales the system lists (`locale -a`): until `locale` changes, or `/usr/share/locale`, `/usr/lib/locale` or its `locale-archive` does;
- that `atuin uuid` or `locale LC_CTYPE` prints the form its native rewrite needs: kept when it does, until the program changes; when it does not, every build runs the command again;
- completion files plugin jobs write: until the command changes;
- zsh-autosuggestions' recorded binding: until the bundle or the environment of the shell that records it changes.

A command that exits with an error is kept as a failure, like output. A command that could not start or finish is not kept; `cached_eval` of it is left to run. One a signal ended, or that exits with 128 or above, did not finish. Output of more than 1 MiB or that is not UTF-8 is kept as output the build cannot hold: the command is not run again, a `cached_eval` of it is left to run with a note, and a substitution of it stays as written. A command run only to read `ZDOTDIR` from `~/.zshenv` is kept like the rest.

Two kinds of entry the cache does not hold yet are not waited for while a target compiles. zsh's checks of alias expansions are asked together once the target is compiled: a few zsh processes, each running its checks in turn, every check in a subshell of its own whose output is read apart from the others', so none sees what another did or adds to what another printed. A check zsh did not answer this way is asked again on its own. Completion-file jobs run beside the compile. The compile goes on as if zsh read each expansion as the build does and each job wrote its file. When all of that held, each answer is kept as it would be had the build waited for it. When any did not, the build drops that compile, with every question it asked, and compiles the target again, waiting for each answer. Nothing the dropped compile ran is run again, except a job that failed: it runs a second time, on its own, before it is left to runtime, since the failure is kept only when the job fails with nothing running beside it.

### Unchanged inputs

`inputs.json` holds every question the last build asked outside itself, each with a 64-bit digest of the answer, and the line and notes that build printed for each target. The questions are:

- the content of each file read: the config, the startup files, each inlined or analyzed file, the build cache, a completion dump and its stamp, and each output as the build left it;
- each test of a path: whether it exists, what it is, whether it can be read, written or run, its size and timestamp where the build reads them, and what a link resolves to;
- each directory listing, as the names that match what the build looked for; for a pattern that names files, every directory it could read, with a wildcard read as any text;
- each environment variable read, the variables build commands are run with, and the hostname;
- the working directory, when `--config` names a relative path.

A build first asks each question again. When every answer is the same, `--config` is as given before, and `dot-zsh` is the same file (resolved path, size, timestamps), it prints what the record holds and stops: no startup file is parsed, no command runs, and nothing is written. Otherwise it builds in full, and unless it is a dry run it removes the record first. `verify` asks the record the same way before it works out whether a bundle is stale.

File content is compared and timestamps are not, so a file saved without a change is unchanged, and a file changed within the same second is changed. A timestamp is an answer only where the build reads it: for the program in a [build cache](#build-cache) key and for the [wordcode](#wordcode).

A build writes the record after its last write, from a check that reads every output again and finds nothing left to change. What that check read is in the record, so a bundle, `.zwc`, origins file, guard, completion file, helpers file or `commands.json` that is later edited or removed is a changed answer. No record is written by:

- a dry run;
- a build that ran a command the build cache does not keep, such as a `#!` script outside a git checkout or a command that failed;
- a build that read the clock, as for a `compdump` staging file;
- a build that got two answers to one question, as when a file changed while it ran;
- a build whose check noted something other than its writes did, as when a shell compiled the `.zwc` the build had just failed to.

What a build command read is not in the record; the [build cache](#build-cache) decides when it runs again, as before. Removing `inputs.json` makes the next build read everything. A record that cannot be written or removed is not an error.

### Completion dump

A `compinit` call whose options are only `-i`, `-u` and `-d FILE` is guarded: the bundle asks whether the dump is still the one a full `compinit` would accept, runs `compinit -C` with the same options when it is, and runs the call as written when it is not. `FILE` is plain, or holds only `$`, `{`, `}` expansions, quoted or not. The call is a statement of its own, one of several on a line, as in `autoload -Uz compinit; compinit`, or the second of two commands joined by `&&` or `||`, as in `autoload -Uz compinit && compinit`. A call with `-C`, `-D`, `-w`, a redirection or an assignment, one behind `noglob` or another word, one in a longer chain or in a chain that shares its line, and one in a function body stay as written. So does a call in a chain or on a shared line whose text is more than its words joined by single spaces, as with a continuation inside it, or with `<<` anywhere in front of it on its statement's lines: the guard is several lines, and the text of a here-document starts at the next line.

`<dump>.fpath` is the stamp the full path writes after `compinit` returns. `compinit -C` runs only while all of this holds:

| Checked at each start | Why |
| --- | --- |
| The dump and the second name the stamp gave its file, `<dump>.fpath.<id>`, are one file, and that file is not newer than the stamp; or they are two files with the same text. | The stamp is for one dump. A dump another shell moved into place is another file, and a write in place makes the file newer. Two files with the same text are what a copy leaves; reading both costs about a millisecond. |
| The dump's first line names this zsh's version and as many completion files as the stamp counted. | This is the test a full `compinit` makes of a dump; a dump put in place for another search path fails it. |
| zsh's version, `UID`, `EUID`, `EGID`, `LOGNAME`, `HOST`, the audit the call asks for (`-i`, `-u`, or neither), and `fpath` are the ones recorded; in a target whose code shows zsh's table of commands (see [What a build fixes](#what-a-build-fixes)), `PATH` as well. | The dump and the audit were for another shell, user, host or search path. |
| Every `fpath` directory was last changed, by mtime and ctime, more than a second before the full `compinit` began, or holds as many completion files as the stamp counted in it; no entry that was not a directory is one now. | A completion file was added or removed. A file written again under its name, as a plugin's job or a shell that reads the sources does at each start, changes the directory and not the count, and a full `compinit` accepts the dump then too. |
| With `-i` or neither: a directory that changed holds no completion file owned by someone other than root and the user. | `compaudit` would name the file. |
| Every `fpath` directory reached through a symlink still resolves to the same directory, and the entries that are symlinks themselves are the ones that were. | A link moved, or a directory was replaced by a link, to a directory that is itself old. |
| With `-i` or neither: no `fpath` entry or parent of one became writable by group or others, or owned by someone other than root and the user; one that already was is unchanged, and `/etc/group` is not newer than the stamp. | `compaudit` would answer differently. |
| The clock is not before the recorded time and moved on by at most a second during the check. | The time comparison would not mean what it says; it allows for one tick. |
| `compinit` and `compaudit` are autoload stubs. | The config defines its own. |

A completion file is one `compinit` counts: a name that starts with `_` and does not end in `~` or `.zwc`.

The bundle does not know what the audit leaves in the shell: zsh 5.9's `compaudit` defines a `getent` function where `getent` is no command and loads `zstat` where `/proc` names the shell's program, and zsh 5.9.3's defines `_compaudit_get_group`. It is found from the zsh in use, where the call runs as written. That call and the stamp's own step stand in a block, and a copy of the shell (a process substitution on the block's descriptor 9, forked before the call) waits to be told the call has returned. The copy then runs the call once more, on the dump as the call left it, and keeps what the shell holds after it; runs the call's `compinit -C` form in itself; takes what the first left that the second did not; gives itself that; and writes the stamp only when it then holds what the full call left. The stamp carries the difference, and a start that takes `compinit -C` gives itself the same afterwards.

| The full call left | A start that takes `compinit -C` |
| --- | --- |
| A function, or another text for one | Defines it with that text. |
| A function marked for autoload | Marks it, with the same options. |
| A global parameter, or another value or other attributes for one | Declares it as zsh's own `typeset -p` writes it: type, attributes and value. |
| A module, or other features of one enabled | Loads it with those features. |
| In a target whose code shows the table of commands: a table every directory of `path` was read into | Reads them (`hash -f`). |
| Anything else: an alias, an option, a zstyle, a key binding, a widget, a trap, a named directory, another `fpath`, a parameter that hides its value (`typeset -H`), a traced function, a disabled name, a module's autoload; or less than `compinit -C` leaves | No stamp is written, and every start runs the call as written. |

What the copy compares is what [`verify`](#verify) compares, as zsh lists it: options, aliases of each kind (`alias -L`), functions with their text and attributes (`functions`), modules and their features, builtins, reserved words, disabled names, widgets, keymaps and their bindings, zstyles, traps, math functions, named directories, and every global parameter with its type, attributes and value (`typeset -p`, and for a parameter that hides its value, the value). Left out are the parameters that say where and when a shell is (`$?`, `$_`, `$0`, `LINENO`, `RANDOM`, `SECONDS`, `ERRNO`, `HISTCMD`, `PPID`, `TTYIDLE`, `COLUMNS`, `LINES`, `OPTIND`, `OPTARG`, `ZSH_SUBSHELL`, `ZSH_EVAL_CONTEXT`, the `TRY_BLOCK_` pair, the positional ones, `MATCH`, `MBEGIN`, `MEND`), the special parameters that hide their value, as those of `zsh/parameter` and `zsh/datetime`, and the bundle's own. The table of commands is compared only in a target whose code shows it.

The stamp is written only after a `compinit` that returned 0 and left `_comp_secure` unset, twice: in the shell and in its copy. Both used the dump path the guard read and found every `fpath` entry absolute and free of pattern characters, and the shell that forked the copy is still there when it is done. The copy first gives the dump's file its second name, a hard link, and reads everything else through that name, so what the stamp says is said of that file whatever is moved into place meanwhile: the file is still the dump and was not written to since the call returned, its first line names this zsh's version and the number of completion files the stamp counts, and it holds each line the call's guard asks for. Where no hard link can be made there is no stamp. The names of an earlier stamp are removed.

A shell a prompt follows (`zle` on, no `-c` string, no script) does not wait for its copy, and the stamp is there a moment after the first prompt: the copy takes two more `compinit` runs and three listings of the shell's state, a tenth to a quarter of a second of another core. A shell that is gone by then, or is killed, leaves no stamp; `zsh -ic` and a script wait for the copy instead, since they would be gone, and that start is longer by as much. The copy runs with no output and with `compinit` reading `/dev/null`.

With `_dot_zsh_dump_root` set, a stamp is written only for a dump under that directory. `verify` sets it to its scratch dir, where it also has `compdump` write.

What a start that takes `compinit -C` is given differs from what the call leaves in one way: a function it defines has the audit's text and no file, so `$functions_source[name]` is empty and `whence -v name` names none, where the call leaves the audit's file there. And it does not ask zsh's table of commands what the audit asked, so a start that takes `compinit -C` does not make zsh read every directory of `path`, unless the target's code shows that table.

What the guard does not see: an `fpath` entry that names another directory because a directory above it was renamed or a filesystem was mounted there, when the new directory was itself last changed before the full `compinit`; a completion file whose owner root changed without touching its directory; a group whose members changed outside `/etc/group`; what the audit would leave in another shell than the one whose copy wrote the stamp, where that depends on more than the stamp records, as on whether `getent` is a command in zsh 5.9, or on the shell not being a subshell; a write to the dump in place that leaves it no newer than the stamp, as after the clock was set back; and a file edited in place or written again under its name, which a full `compinit` does not see either. A dump another shell moves into place between this shell's reading its first line and `compinit` reading the file is loaded once, as a full `compinit` would load it. Each lasts until the next change the guard does see. After a change in the number of completion files, the next start runs the full `compinit` once.

In oh-my-zsh's section the same guard also stands for `_omz_compdump_has_metadata`: the guard is given `$zcompdump_revision` and `$zcompdump_fpath`, the stamp records them and is written only for a dump that holds both lines, so a start that takes `compinit -C` does not read the dump twice more. This needs the section as oh-my-zsh has it now or had it before ohmyzsh/ohmyzsh#14328. For any other text the build prints `<file>: oh-my-zsh completion section: unrecognized definition <hash>; the dump is read for its metadata at every start`, and only the `compinit` calls in it are guarded; after a dump is rebuilt, that costs one more full `compinit`, because oh-my-zsh appends to the dump after the stamp is written.

A build removes a dump whose completion functions changed, with its stamp and wordcode, and removes `compdump` staging files (`<dump>.$HOST.<pid>`) older than a minute. A dump is one only with its stamp beside it. The build looks for it where each `compinit` call it compiles keeps it:

| The call's dump | Where the build looks |
| --- | --- |
| No `-d FILE` | `${ZDOTDIR:-$HOME}/.zcompdump`. |
| `-d FILE`, the build knows the path | That file. |
| `-d FILE`, the build knows the directory and some of the name | Every name in that directory that fits, as `.zcompdump-*-*` in `$ZSH_CACHE_DIR` for oh-my-zsh's `$ZSH_CACHE_DIR/.zcompdump-$SHORT_HOST-$ZSH_VERSION`. |
| `-d FILE`, the build does not know the directory, or knows none of the name | Every name that starts with `.zcompdump` in `${ZDOTDIR:-$HOME}`. |

The build knows a variable the config sets to a value it can read. It does not know one the environment may set first, as `ZSH_COMPDUMP` and `ZSH_CACHE_DIR` are in oh-my-zsh, unless the variable is in `ambient`.

### Wordcode of the dump

`compinit` reads the dump as text unless a `.zwc` stands beside it. oh-my-zsh compiles one; a plain `compinit` call has none, and reading the text is most of what `compinit -C` then costs. The bundle does not write `<dump>.zwc`: zsh loads a `.zwc` from the same second as its source, the dump is rewritten by `compdump` in any shell, and a build cannot remove the old `.zwc` first as it does for the bundle, so a shell that reads the sources could run wordcode of a dump that is gone.

Instead, the shell that writes a stamp compiles `<dump>.fpath.<id>.zwc` from the second name it gave the dump's file, in the background: staged, synced, then renamed, like the bundle's own. zsh never looks for these names by itself. A later start that takes `compinit -C` passes `-d <dump>.fpath.<id>` after the call's own options and sets `_comp_dumpfile` back to the call's dump, while all of this holds as well:

| Checked at each start | Why |
| --- | --- |
| No `<dump>.zwc` exists. | zsh's own rule decides then, as it does for the sources. |
| The file under the second name is older than the wordcode. | Something wrote to the dump in place. |
| No global alias is named like a word of the dump (`_name`, an option, a widget name), and none of `zle`, `bindkey`, `autoload`, `typeset`, `zmodload` is an alias. | The wordcode is compiled without aliases; the text would expand them. |

The wordcode is compiled only from a dump that holds what `compdump` writes: array assignments of quoted words, and `zle`, `bindkey`, `autoload`, `typeset` and `zmodload` commands whose words are names, options and widget names. It is published only when the file was not written to between the moment before it was read and the moment after it was compiled. Not compiled: a dump with a `.zwc` beside it when the stamp is written, a dump in oh-my-zsh's section, and a dump on a file system with timestamps too coarse to place the dump before the compile.

What this does not see: a clock set back between two writes to the dump in place. The shell that writes the next stamp removes the names of an earlier one, and a build that removes a stale dump removes them with it.

## Compilation model

The compiler walks each target's startup code in execution order and tracks the shell state it can know at build time. It replaces what that state decides and keeps the rest. Each target is independent.

### Build order

1. When [nothing the last build read has changed](#unchanged-inputs), print what it printed and stop.
2. Read the config, ambient variables, hostname, `PATH`, and the build cache; find the zsh used for wordcode.
3. Compute the login block when `system = true`; the `env` files are analyzed so their aliases are known while the global files are analyzed. Then compile the target's `source`; alias checks and completion-file jobs the cache does not hold are settled once it is compiled (see [Build cache](#build-cache)). The target is compiled again, global files included, each time a pass finds a `[defer]` unit to keep in place, a compinit section to cut short, a completion file to read anew, or, once, code that shows the command table. A pass is run again only for a reason it was the first to record, so there is at most one more pass than there are such reasons; a pass that asks for another and recorded none ends the build with an error.
4. Place completion scripts, record the zsh-autosuggestions binding, and emit the bundle.
5. Unless `--dry-run`, write the bundle, completion files, wordcode, origins, and guard; refresh completion dumps; write the helpers file; save the cache. A file is written only when its text changes, to a hidden staging file in its directory that is synced to disk and then renamed over it.
6. Unless `--dry-run`, read each output again and, when nothing is left to change, write `inputs.json`.

### Bundle layout

- A header comment, `# dot-zsh: <id> generated from <source>`.
- A prelude that starts a background `zcompile` when zsh read the bundle as text instead of wordcode (see [Wordcode](#wordcode)).
- Folded values as `typeset -g __dzN=...`, then the helpers the rewrites need and the `type`/`whence` wrappers.
- The compiled startup code in one `{ ... }` block, which zsh parses before it runs any of it.

### Inlined code

Files sourced by absolute path, `cached_eval` output, and `_omz_source` files are compiled into the bundle instead of being read at startup. Relative `source` paths and files that do not compile stay as written. A `source` of a file that is still being compiled stays as written; it is read for what it sets up to eight files deep. So does a `source` while an emulation other than zsh's own is in effect, which zsh parses under that emulation; see [Emulation](#emulation). `eval "$(cmd)"` output is inlined when `cmd` is in `[fold].commands`; inside a function it becomes a `{ } always` block when it parses and reads no call frames or line numbers. Code that would mean something else after inlining is kept in place or left to runtime; see [Runtime semantics](#runtime-semantics).

### Folded commands

`[fold].commands` lists the commands whose output is run once at build time. A command substitution of a listed command is folded to a `${__dzN}` constant when the build can evaluate it; `eval "$(cmd)"` output is inlined as code. `cached_eval` output is also run at build time: it is inlined, written to `zshrc.completions/` when it is an autoloadable `#compdef` script and `compinit` is deferred, or deferred when `[defer].evals` matches. See [Build cache](#build-cache) for reuse rules and [Fold](#fold) for the configuration.

A `cached_eval` call is compiled when the build knows its words, the search path, and every exported parameter name, and its command is the program on the search path: a name that is or may be a function, or that zsh has a builtin for, is left to the shell, which runs that. The same holds for a `[fold].commands` command, which an alias can stand in for as well:

| `CMD` | In the bundle |
| --- | --- |
| Prints code zsh parses | The code, or `:` when it went to `zshrc.completions/`. |
| Not a command on the search path, or not an executable file | `:` |
| Fails | `:` |
| Could not start or finish, or prints what does not parse, more than 1 MiB, or what is not UTF-8 | The call, with a warning. |

A call the build cannot compile stays as written and is [code the build cannot read](#code-the-build-cannot-read): its output can set anything.

### Deferred code

`[defer]` selects oh-my-zsh plugin files, `cached_eval` names, sourced files, and oh-my-zsh's compinit section. Selected code is wrapped in a function and queued through `defer`, one of the [helpers](#helpers), at its original place; when the compiled code does not define `defer`, the bundle carries the same queue as `_dot_zsh_defer`. See [Defer](#defer) for configuration and [Deferred code at runtime](#deferred-code-at-runtime) for when the queue runs.

### Native rewrites

| Rewrite | Behavior |
| --- | --- |
| `eval` of `path_helper -s` | Native zsh; runs `path_helper` when `PATH`/`MANPATH` hold `$`, `` ` ``, `\`, `"`, tabs, newlines, or double spaces. Kept when its data cannot be used; data that is there but cannot be read is a warning. |
| `eval "$(cmd)"` | Output inlined when `cmd` is in `[fold].commands`. |
| `eval "$(cmd)"` in a function | Output inlined as a `{ } always` block when it parses and reads no call frames or line numbers. |
| `((( a )) && b)` in output | Respelled `( (( a )) && b)` when zsh reads both alike. |
| `$(atuin uuid)` | Native UUIDv7; runs `atuin uuid` when `/dev/urandom` or `epochtime` fails; kept when its output changes form. |
| `$(locale LC_CTYPE)` | `${langinfo[CODESET]}`; runs `locale` when `zsh/langinfo` fails; kept when `locale` prints more than the codeset. |
| `$(emulate)` | `zsh` at top level; kept once compiled code may change the emulation. |
| `$(command -v name)` | Path on the build search path; kept for functions, aliases, builtins, function bodies, and loops. Inside `${...}`, where bare text would be read as a parameter's name, this and `$(emulate)` become `${:-"text"}`. |
| `$(alias ...)`, `$(bindkey ...)`, `$(zle -l ...)` that only list | The builtin runs in the shell that asks, not in a fork of it; see [Listings](#listings). |
| `compinit [-i] [-u] [-d FILE]` | `compinit -C` while the dump's stamp holds; see [Completion dump](#completion-dump). |
| `command rm -f FILE...` | Runs `rm` only when a file is there; `FILE` is plain, or double-quoted with only `$`, `{`, `}` expansions. |
| Background job writing `"$ZSH_CACHE_DIR/completions/_NAME"` | Run once by the build against a scratch cache, with `NAME` on the search path, beside the rest of the compile and any other such job; its file is written by the build, and a `source` of it compiles the text written; the bundle runs the job only when the file is missing. The job's shell has read no startup file. A command of the job that such a shell lacks is given to it when it is a function zsh ships, as `is-at-least`, or a builtin of `zsh/files`, as `zf_mv`; the bundle then also runs the job when the shell does not hold the same, the function loaded from the file zsh ships and the builtin defined, so a config that never loaded them fails as its sources do. Left to runtime: a job that calls a function of the config, and one that prints anything when the build runs it, which the sources would print at every start. A job that fails is run a second time on its own before it is left to runtime (see [Build cache](#build-cache)). Kept when it reads a zstyle set before it. |

### Listings

zsh forks a copy of the shell for every `$(...)`, also when the command is a builtin that only prints what the shell holds. For these the bundle runs the builtin in the shell itself, with its output in a temporary file that zsh makes and removes, and reads the file as zsh reads a substitution's output. The build decides nothing about the shell's state: the same text is right whatever the aliases and bindings are.

| Part | Rule |
| --- | --- |
| Commands | `alias` with any of `-L -m -g -r -s` and names without `=` (any name after `-m`); `bindkey` with no key or one, with `-M keymap` or `-a`, `-L`, `-p prefix`, and `bindkey -l [-L] [keymap ...]`; `zle -l`, `-la`, `-lL` and widget names. Each with or without `builtin` in front. Not `bindkey -e` or `-v`, which also link the main keymap. |
| Spelling | Words one space apart, each bare (letters, digits, `_ . , : / @ % + -`) or in single quotes (those and `* ^ = [ ]`, brackets in pairs). A parameter, a double-quoted word, a redirection or a second command leaves the substitution as written. |
| Place | In a word of a command or an assignment, inside double quotes or as the value of a scalar assignment. The command has no redirection and reads none of `$?`, `$status`, `pipestatus`; an assignment that is a command of its own holds no other substitution. Not in `[[ ]]`, a `for` list, a `case` word, or inside another substitution. A statement zsh has to read when it runs, for an alias known on some paths only, is not edited. |
| Status | An assignment that is a command of its own ends with the builtin's status, 0 or 1, as with the fork. |

At startup the helper `_dot_zsh_listed` runs the substitution as written, fork and all, when it cannot be sure the words are the builtin or cannot capture its output: `zsh/parameter` is not loaded; a word is a global alias; the command word is an alias or a function, or is not a builtin that is enabled and loaded (so `bindkey` before `zsh/zle` is loaded still loads it in the fork only); zsh cannot make a temporary file under `$TMPPREFIX`. The check for that last case makes and removes a here-document's file first, because a zsh that cannot make the file of `=(...)` aborts; each listing therefore makes two files.

What differs from the sources: the two files appear and disappear under `$TMPPREFIX`; `_dot_zsh_listing` keeps the last listing and `_dot_zsh_listed_failed` its status; the helper's commands show under `xtrace`. A listing costs about a third of the fork it replaces, more for a long one, since printing and reading it back cost the same either way.

### Build-time decisions

| Decision | Result |
| --- | --- |
| `if` chain | Only the arm that runs; `:` when none does. |
| `test && cmd`, `test \|\| cmd` | `cmd`; `:` or `! :` (same status) when it never runs. |
| `test && test && cmd` and longer | The tests in front are decided one after another, each leaving what follows it. A test that stops the chain leaves `:` or `! :` when every later operator is the same; with another operator later the chain is kept from that test on. |
| Tests | `has_cmd name`, `(( $+commands[name] ))`, `true`, `false`, `[[ ]]` on constants; with `!`, `&&`, `\|\|`. Arithmetic with `,`, `? :`, `^^` or an assignment outside its brackets is kept: zsh applies those after `&&` and `\|\|`. |
| `$commands[name]` | The path as `${:-"/path/name"}` when a directory compiled code put ahead of the starting search path holds the command (see [What a build fixes](#what-a-build-fixes)), or `${:-}` for a name that is no command, in the first command a statement runs or the first behind tests the build decides. Read this way: `$commands[name]`, `${commands[name]}`, `$+commands[name]`, `${commands[name]:-word}`, `${commands[name]:+word}`, and `${commands[name]:A}` with any of `:A :a :P :h :t :r :e :l :u`. Only the lookup is answered; the modifier stays and runs at startup. Kept as written: other forms, a name that is not plain text, later commands of a statement, command substitutions, function bodies, loops, a command that also assigns `path`, `PATH` or `commands`, `ksh_arrays` on or unknown, and under `no_unset` a read that would stop with an error. |
| Words | Expanded with the options set before them; kept when an option, value, or file name order they depend on is not known. |
| `for name in words` | One `name=value` and the body for each word, `:` for no words. Only for a loop on lines of its own with one name, when the build expands the words and the body is simple commands none of which may leave the loop: no `break` or `continue`, none reached through a function the body calls or a word it computes, and no code the build did not read (a file read by `source`, or by a helper the build recognizes, cannot leave it: zsh takes a `break` there as outside every loop; after such a file has run code the build did not read, the helper's name may be another function's, and the loop is kept), one of them a `source` or a helper the build evaluates. A glob among the words is the files it names at build time; see [What a build fixes](#what-a-build-fixes). |
| `() { ... }` | Its lines are compiled one statement at a time, where it stands, when it is a statement of its own or the first command of a `&&` or `\|\|` chain. It is compiled as one statement when it asks the prompt for its file (`%x`), or in front of a chain for any name (`%N`). `%N` in its body names the function and stays; `%N` in its arguments names the file, so a file that uses `%N` in or beside an anonymous function with `%` in an argument is left to runtime. Its arguments are its `$1`, `$2`, ... for the build when it can read them, until `shift`, `set` or an assignment to `argv` in it. |
| Function run once | Tests in its body are decided when only definitions lie between its definition, the statement that starts with its call, and its `unset -f` or `unfunction`, and its file names it nowhere else. |
| Kept | Variable and file tests, loop bodies, and arms that share lines or read `$?` first. |

### What a build fixes

The bundle is the startup code for the machine as the build saw it. What the build reads stays as it was until the next build:

| Read at build time | By |
| --- | --- |
| Whether a name is a command on the search path, and where | `has_cmd`, `$+commands[name]`, `$commands[name]`, `add_plugins`, `cached_eval`. |
| Whether a file or directory is there | `add_path`, `add_fpath`, `add_plugin_path`, `add_plugins`, and file tests on absolute paths. |
| The files a glob names | The words zsh makes of an absolute pattern of text, `*`, `?` and `[...]`, with or without `(N)`: the build asks its zsh and keeps the answer, so names that begin with a dot, a slash at the end and a doubled slash come out as zsh spells them. The order is the locale's. The words are taken when there is at most one, when `LC_ALL`, `LC_COLLATE`, `LC_CTYPE` and `LANG` are known as far as zsh reads them (name them in `ambient`, or set them in compiled code), or when every locale `locale -a` lists gives the same words in the same order; otherwise the word is left to zsh, with the note `<pattern>: the order of these files is the locale's; left to zsh unless LANG, LC_ALL, LC_COLLATE and LC_CTYPE are in ambient`. A locale that gives the words no order at all is not counted: under it zsh leaves them as the file system lists them (`kk_KZ.PT154` on macOS, for ASCII letters and digits). A name that is not ASCII needs a known locale. `for bin in "$dir"/*(N); do cached_eval "${bin:t}-completion" "$bin" --completions zsh; done` compiles the output of the files that were in `$dir` when the build ran. |
| The text of a file | Inlined files. |
| What a command prints | `[fold].commands` and `cached_eval`; see [Build cache](#build-cache). |

The build does not know what `path` holds when a shell starts: it runs with a `PATH` of its own, and a fresh shell has another. It follows its own for where a command is, with the directories compiled code puts on `path` in their places around it. It takes nothing from its own for what `$path` and `$PATH` expand to: they are known only once compiled code has assigned the path whole, so `(( ${path[(I)$dir]} ))`, `[[ :$PATH: == *:$dir:* ]]` and other tests of what the path holds stay in the bundle until then.

So a command test (`has_cmd`, `$+commands[name]`), the program a `cached_eval` or folded command runs, and a `$commands[name]` of a name that is no command are decided as in a shell that starts with the `PATH` the build ran with. They are right for a shell that starts with another one as long as the two agree on the name: both find it first in the same directory, or neither finds it. The path of a command is written into the bundle, as for `$commands[name]`, only when a directory compiled code put ahead of the starting path holds the command; that is the file whatever a shell starts with.

The build does not know a variable the environment may hold when a shell starts, unless the name is in `ambient`. It takes one kind of name as not in the environment: a name in lower case that compiled code has not set is unset when a shell starts. The names of zsh's own parameters are not read this way, nor are `http_proxy`, `https_proxy`, `ftp_proxy`, `all_proxy` and `no_proxy`, which the build does not know. A shell that starts with another lower-case name in its environment runs what the build decided for a shell without it.

An assignment that names the path it replaces is followed for its places: `path=($dir $path)`, `export PATH="$dir:$PATH"`, `path+=($dir)`, `add_path`. Anything else done to it there (a subscript, a filter, a modifier) leaves the search path unknown. Where two paths through the code leave different search paths, as after `(( ${path[(I)$dir]} )) || path=($dir $path)`, the build keeps the directories of both in order and marks each that only one has. A command is then found when it is the same file with and without every marked directory, and a test of a command is decided when it comes out the same. Past eight marked directories the search path is unknown.

A name is a command on the search path when the first directory of `path` that lists it holds it as a program zsh can run: a regular file the user who builds may execute, which is what zsh asks the system, not a file with an execute bit that is someone else's. That is what `$commands[name]` gives in a shell that has run nothing by that name, and what zsh runs. Where the two would differ the lookup is left to zsh: the entry is a directory, a file without an execute bit, or a name spelled in another case; the directory's name is not absolute or has a `.` or `..` part; `unhash`, `hash name=value` or an assignment to `commands` came before; or `hash_list_all` is not known to be on.

A lookup the build answers does not reach zsh's command table. zsh fills that table by reading every directory of `path` the first time it is asked for a name it does not hold, so a start where the build answered every lookup leaves it empty: `hash` with no arguments lists nothing, and `unhash name` finds nothing, until `$commands`, completion, or a command that runs fills it. `$commands[name]`, `whence` and what a command name runs are the same either way while `hash_list_all` is on, as zsh starts with it.

Code can tell the emptier table from the filled one: `unhash name` and `hash` on commands, and anything that asks after `hash_list_all` is turned off, when zsh 5.9 looks no further than the table (zsh 5.9.3 looks along `path` for the one name and keeps it). A target whose compiled code does one of these is compiled with every lookup left to zsh: no `$commands[name]` is answered, no command test is cut out, and a compiled `cached_eval` or `add_plugins` asks the table once where the helper would have. Code the build cannot read, and a line typed at the prompt, that does one of these still meets the emptier table.

A command installed, a directory made, or a file added to a globbed directory after the build is not in the bundle. Run `dot-zsh` again; `dot-zsh verify` warns `<bundle>: stale` for a bundle a build would rewrite.

### Build state

What the build knows after code runs, for the decisions above:

| Code | After it |
| --- | --- |
| Assignments, declarations, and builtins that set parameters (`read`, `print -v`, `getopts`, `zparseopts`, `zstyle -s`, ...) | Values the build computes; others unknown. A value that is all one `$(cmd)` or `"$(cmd)"` with `cmd` in `[fold].commands` is that command's output; in a declaration, only the quoted form. Attributes count: `-U` arrays drop repeats, `-i`, `-l`, `-r` and the like leave later values unknown. |
| `${name[(i)word]}`, `${name[(I)word]}`, also with `e` | The index of the array element that is `word`, where `word` is text and scalar parameters. Left to zsh when `word` has quotes or other expansions, or anything zsh would match as a pattern. |
| `(( ${...} ))` on one expansion; with `!`, `&&`, `\|\|` | Kept in the bundle. Only the arm that runs is followed when the expansion's value is a decimal number the build computes; both arms when it is not. |
| Expansions that assign (`${name::=word}`, arithmetic, `=~` and `(#b)` matches) | What they assign is unknown. |
| A parameter arithmetic reads (`(( $v ))`, `(( v ))`, `[[ $v -eq 1 ]]`) | When the build knows a value that assigns, what it assigns is unknown. A value it does not know is taken as a number. |
| Pipelines, `&` jobs, coprocs, `( )` and `$( )` | Only the last stage of a pipeline changes the shell. |
| A call of a function whose body the build read | What the body does with those arguments. |
| A command name, a precommand modifier, an option of a builtin | The word zsh passes, whatever its quoting: `'builtin' 'local' '-a' 'name'` is `builtin local -a name`, and `$flag` is its value when the build knows it. Options are the words before the first that is not one, or before `-` or `--`. An option word the build cannot expand leaves the builtin's options unknown, and with them what it changes; a word that begins with text other than `-` or `+` is never an option. |
| A declaration of a name with no value (`typeset -a name`) | An unset name is set empty, and a scalar declared an array is emptied. The builtin form (`'typeset'`, `builtin typeset`, `$cmd`) splits, globs and brace-expands its words as zsh does for any command. |
| A loop | What a pass may change is unknown at its start, unless its words are known: then each pass is followed. `break` and `continue` end the pass where they are in every loop, also with a count of loops. One in a function or file that leaves a loop of its caller, one that leaves a `{ } always { }` block, or one whose count the build cannot read, is code the build cannot read. |
| `trap CODE SIGNAL`, `TRAPSIGNAL() { ... }` | The trap's code may have run from there on: what it assigns is unknown where the trap is set. A signal that comes after startup code has assigned the same name again is not followed. `trap CODE EXIT` in a function runs where the function ends; `DEBUG`, `ZERR` and `ERR`, as `trap` or as `TRAPDEBUG` and the like, are [code the build cannot read](#code-the-build-cannot-read). |
| `name() { ... }`, `function name { ... }` | A function under the name as zsh reads the word: without its quotes, and with the value of a parameter in it when the build knows that. A name the build cannot read leaves every name a possible function. A function named `source`, `.`, `eval`, `return`, `exit`, `break`, `continue` or `emulate` is what a command of that name runs from there on. |
| `return` | Ends its file or function there, also behind `noglob` or `time`; statements after it on the same line do not run. Behind a test the build cannot decide it ends it on one path only, so what runs after the file or function starts from the `return` or from the end, and the build knows there what both leave the same. The second part of `{ } always { }` starts from every place that leaves the first. A `return` in the text of an `eval` ends the file or function the `eval` is in. |
| Paths that join: the arms of an `if` or `case`, or a `&&` or `\|\|`, on a test the build cannot decide, and a file or function that may end early | What every path leaves the same. A function one path defines, loads or removes may be one, and `$+functions[name]` is left to zsh. It keeps the body it has where it is one, and one that two paths define otherwise keeps both. A call of such a name runs once for each body it may have and once for what the name is with no function (a builtin, a program, or nothing but a message), and what those leave the same is known after it; the call itself stays as written. A function one of the paths loaded without the build reading it (`autoload`), or more than four bodies under one name, is a function the build has not read, and a call of it is code the build cannot read. A name one path makes `local` is unknown once its function ends. An alias the paths set otherwise may have any of their texts. A name one path exports makes exported names unknown while it has a value the build would pass to a command. An attribute one path gives (`-U`, `-l`, ...) leaves later values unknown. |
| A statement zsh may refuse | zsh stops at a pattern that names no file or is badly formed, at a `~name` or `=name` it does not find, at a division by zero, and at an assignment to a read-only name. The error ends every function being run and the file being read, and startup goes on after the `source` of that file; in the text of an `eval` it ends the text, and what follows the `eval` runs. A statement that may meet one of these is a place its file, function or `eval` text may stop at, so what runs afterwards starts from there or from the end, as for a `return` behind a test; what the statement assigned in front of the refused word, as in `a=1 b=(pattern*)`, is assigned at that place. Patterns are counted in a word of a command, an element of `name=(...)`, a word of `for`, and the target of a redirection, when the build could not expand the word itself. Names are counted there and wherever zsh still looks them up: at the start of a value assigned or declared (`dir=~name`, `export EDITOR==name`) and after a `:` in it, in the words of `[[ ]]`, after `noglob`, and where `${name:-~word}` falls back to one. A division or remainder in `$(( ))` or `(( ))` is counted unless it is by a number written out that is not zero. Not counted: a pattern whose qualifiers have `N` first or among qualifiers that take no argument, as in `*(N)` and `*(.N)`; patterns after `noglob`, in `name=value`, and while `nomatch` is known off or `null_glob` on, with `csh_null_glob` off; other arithmetic errors, such as a parameter whose value is no expression; a `break` or `continue` outside a loop. A pattern the build expanded named files when the build ran; see [What a build fixes](#what-a-build-fixes). |
| `cd`, `chdir`, `pushd`, `popd` without `-q` | The directory may change or not; the build does not follow where to. Where it changes, zsh calls `chpwd` and then each function `chpwd_functions` names, and passes over a name that is no function. The build follows them in that order when it knows the array. Where paths that gave the array other values have joined, it keeps every word the array may hold (through `chpwd_functions+=(name)`, `chpwd_functions=(name $chpwd_functions)`, an element assigned by subscript, and `add-zsh-hook chpwd name`), and each function among them may run, in any order. What the hooks leave the same whether they ran or not is known after the command. The words are lost, and the `cd` is code the build cannot read, where another kind of statement assigns the array while its value is unknown, where a hook is a function the build has not read, and where the hooks keep changing what they started from. Besides these and `zsh_directory_name`, nothing zsh calls by name runs during startup: `precmd`, `preexec`, `periodic` and `zshaddhistory` wait for the prompt, `auto_cd` does not apply to a word of a file or function, and `command_not_found_handler` runs in the process forked for the command. |
| `zsh_directory_name() { ... }`, a word in `zsh_directory_name_functions` | zsh asks these functions wherever it shortens a directory to a name or meets `~[name]`: in the `%~` of a prompt expansion, in `${(D)name}`, `print -D` and `dirs`. The build does not look for those places, so once such a function may be there it runs code at points the build does not know, and nothing is known after the statement that defines or names it. |
| `disable -f name`, `enable -f name` | The function is gone, and back with a body the build has not read. |
| A chain of `&&` and `\|\|` | Each path, with the status the build knows on it. |
| `a && b &`, `a \|\| b &!` | `a` runs in the shell and is followed like any command; zsh sends only the last command of the chain to the background. |
| `typeset name` in a function | Local to the function unless `-g` is on: `typeset +g name` and `local name` are local, `typeset -g name` and `export name` are not. Outside every function there is nothing to be local to, and `local name` leaves a set name its value. |
| A parameter built only from the option table (`${(kv)options}`, `${(k)options[(R)on]}`) | `eval` of it, or `setopt` or `unsetopt` of its names, restores those options and changes nothing else. |
| A `source` path with unknown parts | Each file on disk it can name, read for what it sets. |
| `eval` of text, a `source` of a path or file, or a call of a function the build cannot read | Nothing; see [Code the build cannot read](#code-the-build-cannot-read). |
| `zmodload` of a module, and `$+name` of a parameter zsh/parameter provides | Decided by whether the build's zsh loads it. The `zmodload` itself stays in the bundle wherever it stands, in front of whatever the build made of the command it guards. |
| `-n` and `-z` of `$ZSH_VERSION`, in `[[ ]]` or `[ ]`, also as `"$ZSH_VERSION"`, `${ZSH_VERSION:-}` and `${ZSH_VERSION-}` | zsh starts with its version there, so the value is taken as not empty until code the build follows assigns, declares or unsets `ZSH_VERSION`, or code it cannot read runs. |
| `[[ "$(emulate)" = zsh ]]` and other comparisons of `$(emulate)` | `zsh` outside every function, until compiled code may change the emulation or a function or alias may be named `emulate`. |
| `[ -n word ]`, `[ -z word ]`, `test -n word`, `test -z word` | Decided when `word` expands to exactly one word; `[` drops a word that expands to nothing and tests the operator instead. |
| `[ word ]`, `test word` | Whether the one word is not empty; false when `word` expands to nothing. Left to zsh when the word begins with `-`, `!`, `(` or `=`, which `test` may read as an operator, and when a function or an alias has the name of the test. |
| `typeset`, `export`, `local` and the other declarations as the first word of a command | The reserved word, whatever function has its name: zsh runs the function only for a spelling it does not reserve, as `\export`. |
| An option that changes how words expand (`sh_word_split`, `glob_dots`, `ksh_arrays`, ...), set or not known | Words are left to runtime. |
| `setopt all_export` | Parameters assigned while it is on are exported to build commands; while it is not known, no build command runs. |
| `emulate` | The options of the emulation, and the text zsh reads under it; see [Emulation](#emulation). |
| Functions zsh ships | `compinit`, `add-zsh-hook`, `add-zle-hook-widget`, `bashcompinit`, `colors`, `is-at-least`, `regexp-replace`, `select-word-style` and `zrecompile` as zsh ships them. |

### Emulation

`emulate` sets the options of another shell. The build takes `MODE` as zsh does, by its first letter after an `r`: `s` or `b` is `sh`, `k` is `ksh`, `c` is `csh`, anything else zsh's own. It knows the options each sets, of those it [evaluates words by](#build-state), as zsh 5.9 sets them; `emulate` without `-R` leaves `case_glob`, `hash_list_all` and `mark_dirs` as they are.

| Form | After it |
| --- | --- |
| `emulate [-R] MODE [-o NAME]... -c CODE` | zsh runs `CODE` as `eval` runs its text, under the emulation, and puts every option back when the code has run, however it ends: at its last statement, at an error, at a `return`. The build does the same: the options are what they were, and what the code sets otherwise stays set. The statement stays as written. `CODE` the build cannot compute is [code the build cannot read](#code-the-build-cannot-read), and the options are still what they were. A `return` in `CODE` ends the file the statement stands in, as in the text of an `eval`. |
| `emulate -L MODE` in a function | Holds until the function returns. So does `emulate ksh` there, which sets `local_options`. |
| `emulate MODE` elsewhere | Holds for what zsh reads next, the rest of its file included, until `emulate zsh`. The bundle is parsed once, under zsh's own emulation, so a file whose text zsh reads otherwise under `MODE` stays a `source`, and a global startup file is left to zsh (see [Global startup files](#global-startup-files)). The build asks about the file as a whole. In the target's `source` file itself the statements after it are compiled as written, whatever zsh makes of them under `MODE`. |
| Any other spelling, as `-L` with `-c`, or words the build cannot read | Code the build cannot read; without `-c`, an emulation the build cannot name. |

Text zsh reads while an emulation other than its own is in effect is the code of a `-c`, the rest of a function after `emulate -L`, and every file sourced there. zsh reads it by other rules than the build's, so the build reads it for the names it may set:

| Part | Under another emulation |
| --- | --- |
| Statements | Stay as written: no test is cut, no command folded, no file compiled into the bundle. |
| Parsing | A text is followed only when zsh makes the same function of it under the emulation and under its own. The build asks zsh once for each text and keeps the answer in the [build cache](#build-cache); zsh reads the text first with `no_exec`, so none of it runs. Text zsh reads otherwise, as `{ cmd }` without a `;` under `sh`, is code the build cannot read: `<file>: zsh reads it otherwise under the emulation in effect; left to runtime`. So is any text when zsh is not found, and text of more than 96 KiB. |
| Parameters | One the text assigns is unknown, whatever it is assigned. An assignment in front of a command is unknown after the command: `sh` and `ksh` keep it after a function or a special builtin. |
| Words and tests | Read by the options the emulation sets, from parameters the text has not assigned, as `[ -z "$LANG" ]` with `LANG` in `[system].ambient`. |
| Functions | One the text defines is followed where it is called under the same emulation. Anywhere else it is a function the build has not read: zsh runs a function that `-c` code defined under that code's emulation, wherever it is called. A function defined under zsh's own emulation and called under another is not read either. |
| Aliases | As everywhere. A statement that uses an alias while an alias named as a reserved word is set is code the build cannot read: `sh` and `ksh` expand no such alias. |
| Options | `setopt`, `unsetopt`, `set` with options, an assignment to `options`, and `emulate` of another mode without `-c` are code the build cannot read: zsh reads what follows by options the build asked nothing about. `emulate zsh`, with `-L` or `-R` or neither, ends the emulation. |
| Errors | Under `sh` and `ksh` an error ends the file being read where it does under zsh's own, and also where `.` or `source` finds no file, and where a special builtin or `exec` cannot make a redirection. Under `csh`, where reading an unset parameter is an error, under `sh` or `ksh` with a `-o` or `+o`, and under an emulation the build cannot name, any statement may be the last its text runs. |
| `trap CODE EXIT` in a function | May run at any time: `sh` and `ksh` run it when the shell exits. |
| `for name in /dir/*.sh` | The files in the locale's order when the build knows the order (see [What a build fixes](#what-a-build-fixes)), each pass followed in turn. Otherwise one pass for each file there is and one for the pattern itself, which the loop is given where it names no file, in no order: a pass starts from where the loop started, with every name the other passes set unknown. The pattern is plain text and known parameters, with `*` or `?` in its last part. |
| `$0` | `-c` code, and a file it sources under `sh` or `ksh`, has the `$0` of the file the statement stands in. A global startup file and an inlined file are given that `$0` around their code. In the target's `source` file the code sees the bundle's path. |

What the build reads of such a file is its text when the build ran, as for an inlined file; see [What a build fixes](#what-a-build-fixes). A unit that `[defer]` selects stays in place when a statement of it runs `emulate -c`.

### Code the build cannot read

Code the build cannot read: `eval` of text it cannot compute, a `source` of a path it cannot name or a file it cannot read, a call of a function whose body it has not read, a command whose name it cannot compute, a trap that fires at points it does not know, glob qualifiers and `(e)` that run code, and quotes `rc_quotes` reads otherwise. After it every parameter, function, alias and option is unknown, on that path and where paths join.

| Step | After it |
| --- | --- |
| Inlining | A `source` or `eval` whose path or text depends on what is unknown stays as written. |
| Folding | Commands run only while every exported parameter name is known. |
| `[defer]` | Units that run before it stay in place, and so does a unit that contains it: it may read or change anything they set, and later code may read anything it set. |

The build warns once for each such statement: `<file>:<line>: <command>: <reason>; nothing known after it`. The reason names the parameters set outside the build that the unknown values come from, on every path that reaches the statement. `may be a function since <command> at <file>:<line>` is a command name the build would know as a builtin or a program, after the statement it names left every name a possible function: an `autoload` or `typeset -f` of names the build cannot read, for one. `cached_eval: PATH unknown` is a `cached_eval` whose command the build cannot look up, because code before it left the search path unknown, as `path=(${path:#$dir})` does, or left the command in one file on some paths through the code and in another on others. Notes that follow only from it are not printed: units it keeps in place, and words after it that are not aliases the build knows.

A `return` in a sourced file ends that file; compiled into the bundle it would end the bundle, so the build rewrites every `return` it reads at the top level of a file. A file stays a `source` when its top level may return without the word standing in the text, when it asks how it is being run, and when zsh reads one of its words on past where the line ends:

| At the top level of a file | Note |
| --- | --- |
| A command word that is `return` once expanded (`$k`), an `eval` of text that returns, a statement whose alias expands to a `return` | `<file>: top-level return not rewritable; left to runtime` |
| A command word the build cannot compute, an `eval` of text it cannot compute, a statement left for zsh to parse that names an alias which may return | `<file>: a command or eval the build cannot read may return; left to runtime` |
| `ZSH_EVAL_CONTEXT`, `zsh_eval_context`, `funcstack`, `functrace`, `funcfiletrace`, `funcsourcetrace` or `LINENO` outside every function body. Read from a file these say so; compiled into the bundle they would not. What they say of the file itself is then right: that it is a file, its name, its lines. The bundle is one more file being read around it, so a count of the files being read, or the name of the one that reads this one, is the bundle's. A completion script's `[ "$funcstack[1]" = "_name" ]` is not counted: no function by that name is running either way. The prompt escapes `%N`, `%x`, `%i`, `%I`, `%e`, `%_` and `%^` ask the same, and count where code outside every function expands a prompt (`${(%)...}`, `print -P`) and one of them is written there, in the word expanded or in another a parameter may carry to it. `${(%):-%N}` and `${(%):-%x}` do not count: the build writes the file's name for them. An escape in text the file does not hold, as in `${(%)PS4}`, is not seen. | `<file>: asks how it is being run; left to runtime` |
| A word with a `(` it does not close, as in `print dir/*(`. zsh reads such a word on over blanks and line ends to the `)` that closes it, which in the bundle would be text of the bundle; nothing in the file is known. | `<file>: a word with an open ( that zsh reads on past its line; left to runtime` |
| `else`, `then`, `do` or another reserved word straight before `() { ... }`, as in `else () { ... }; cmd` on one line. zsh reads the reserved word and then a function without a name; dot-zsh's parser reads a function named by the word, so nothing it read of the file is used. | `<file>: a reserved word before () that the build reads as a function's name; left to runtime` |

A command word is not counted when the text around its expansions has a character `return` lacks, as in `$dir/tool`. Code in a function body is not counted: a `return` there ends the function in the bundle too. An alias may return when its text has the word `return` or `eval`, computes a command word, names such an alias, or is not known to the build; an alias set by code the build cannot read is not counted.

## Runtime semantics

Once the bundle runs, code that was kept or queued behaves as it did in the sources. These sections describe the cases that need care.

### Global startup files

With `system = true`, the build compiles the global startup files zsh reads before `~/.zshrc`. The guard sourced by `~/.zshenv` decides whether zsh reads them or the bundle runs them.

| Shell | Global rcs |
| --- | --- |
| Interactive, guard current | Off; the bundle runs `zprofile` (login), `~/.zprofile` (login), and `zshrc`. |
| Non-interactive, `DOT_ZSH_SKIP=1`, guard stale | On; zsh reads them. |

The guard is stale when:

| Condition | Detail |
| --- | --- |
| Newer than the guard | The global dir, compiled files, `~/.zprofile` target, or `path_helper` data. |
| `~/.zprofile` | It is not the linked `profile`. |

Some things remain zsh's responsibility:

| Left to zsh | Behavior |
| --- | --- |
| `emulate MODE` that outlasts its statement | `<file>: emulate sets another emulation for what zsh reads next; global startup files left to zsh`: outside a function, or in one without `-L` for a `MODE` other than `ksh`. `emulate MODE -c CODE` and `emulate -L MODE` in a function are compiled; see [Emulation](#emulation). |
| Unrewritable `return`, parse error | Same as inlined files. A `return` in the code of `emulate -c`, or code there the build cannot compute, is one. |
| `~/.zprofile` | Not linked to `profile`. |
| `zlogin`, `zlogout` | Always read by zsh. |

Aliases set by the global files:

| File(s) | Behavior |
| --- | --- |
| `zshenv`, `zprofile`, `~/.zprofile`, `zshrc` | Expanded in the code after them, compiled or left to zsh; `system = true` target only. |
| `zprofile`, `~/.zprofile` | Login shells only, so their aliases are not known on every path. |
| A file that does not parse | Any alias may be set. |
| Code the build cannot read | Any alias may be set, and the `aliases` option is not known. |

Aliases and the `aliases` option are all the target's `source` takes from the global files: it is compiled from the state a shell starts with, as when `system` is off. A global `zprofile` of `emulate sh -c 'source /etc/profile'`, as Arch Linux ships it, is compiled as written and `/etc/profile` is read, with every file it sources, for the aliases it may set. Where that reading stops, the build says at which file and line: `/etc/profile.d/locale.sh:8: .: XDG_CONFIG_HOME unknown; nothing known after it` is a `. "$XDG_CONFIG_HOME/locale.conf"` behind `[ -z "$LANG" ]`, and `LANG` in `[system].ambient` tells the build the test is false in a shell that starts with `LANG` set.

### Deferred code at runtime

`[defer]` code is wrapped in a function and queued by `defer` at its original position. When the queue runs depends on the shell:

| Runtime | Behavior |
| --- | --- |
| Prompt follows | Queued through `defer` at its original place; runs after the first prompt. |
| `zsh -i -c`, `zsh -i script`, no zle | Runs in place. |
| Line typed before the queue empties | The queue runs first. |
| `compdef` before a deferred `compinit` | Queued at the end, behind the `compinit`, in order with the deferred code. The `compdef` that queues is gone once the `compinit` unit has run, however it ended. |
| An entry of the queue that fails or returns | Leaves the queue like any other: each step takes one entry off. |
| A statement some paths reach, that deferred code has to run before | That deferred code runs first, in the order it was queued, where the statement is reached. |
| `defer source FILE` | `FILE` is compiled with the state startup leaves, as a function `defer` queues in its place. Left as written, for the queue to source, when it does not compile, or when a statement in it uses an alias whose value the build does not know on every path, as every statement does after code the build cannot read: zsh reads a sourced file with the aliases there are then, and a function with those there were when it was defined. Top level only. |
| Deferred `compinit` | Sees `fpath` as of its original place, `zshrc.completions/` first. |
| `cached_eval` of a `#compdef` script | File in `zshrc.completions/`, bound and autoloaded where the deferred `compinit` runs. Inlined without a deferred `compinit`, and when code between the `compinit` section and the `cached_eval` sets, calls, or reads a function the script defines or the completion of a command it names. |

A unit selected for deferral stays in place when:

| Case | Reason |
| --- | --- |
| Top level | Uses `typeset`, `local`, `trap`, `emulate -L`, `emulate -c`, local options, `return`, `exit`, `exec`, or loop control. |
| compinit section | Uses `$0`, sets `fpath`, or shares lines; code queued with `defer` before it binds a completion or asks for `compdef`. |
| Before a `compinit` | Its text names `compdef`, it binds a completion, or it sets `fpath`: `compinit` defines the one and reads the other. |
| Later startup code | Changes, calls, or reads an alias, function, widget, zstyle, option, variable, completion, key binding or module it sets, or code the build cannot read runs, or the shell may end; or changes a variable, function, alias, key binding or zstyle it reads. |
| What all code goes by | It sets `IFS`, `LANG` or an `LC_` variable, `TZ`, the directory, `umask`, a limit, an option code runs by, or runs a builtin the build keeps no account of; or later startup code does. |
| The queue | Its code can tell that it runs later, in a function, from a zle handler: see below. |
| Commands | It starts a command and later code changes `path` or an exported variable; or it exports a variable and later code starts a command. |
| Status | The next statement reads `$?`, `$status` or `$pipestatus`, calls a function that reads it before running anything, or is a bare `return` or `exit`. The statements of a `for` loop the build writes out follow one another as those of a list. |
| Earlier `defer` | Code queued with `defer` before its place changes, calls, or reads what it sets, changes what it reads, or cannot be read by the build. |
| Aliases | A statement in it uses an alias whose value the build does not know on every path. |
| Any unit | Adds a precmd hook; or `defer` is unrecognized. If `defer` is unrecognized, no `[defer]` code is deferred. |

The compinit section is cut short before it is kept in place. When what keeps it there is in its first statements, the ones before its `compinit`, those statements stay in place and the section is queued from the first statement after them: `<file>: <reason>; deferred from line <n>`. The shorter section is a unit like any other, and stays in place whole when later code still keeps it there. It does not begin inside the statements a [dump guard](#completion-dump) is written around, which are compiled as one.

A unit that stays in place is compiled as code `[defer]` never selected: the bundle is the one a config without that entry builds. What a script in `zshrc.completions/` sets counts as set by the `compinit` section, so startup code that uses one of its functions after the `cached_eval` keeps the section in place, and the script is inlined.

A statement that only some paths reach does not keep a unit in place for what it changes, calls or reads, or because the shell may end there. Where it is reached the bundle first runs the units it would have kept in place, in the order they were queued, and then the statement: the order the sources have on that path. On every other path the units stay queued. The build notes each such place: `<file>:<line>: runs what is deferred before it when reached`. When the path is taken, that code runs before the prompt.

What runs there is deferred code only, and no more of it than the order needs: the units the statement would have kept in place, and each unit queued before one of them that sets, calls or reads a name the two share. The other units stay queued. When a deferred `compinit` runs there, each `compdef` queued behind it runs with it, and so does a unit that binds a completion a later `compdef` binds again. Code queued with `defer` stays queued and runs after the first prompt, as in the sources, and a `defer` a unit calls lands where it would have. A unit runs as it does from the queue, in its own function, and the statement sees the `$?` of the code before it. In `zsh -i -c`, `zsh -i script` and without zle, units have already run in place and nothing runs there.

A unit run there meets the options of its place, as in the sources: an option that changes how code runs and is set between the unit and the statement keeps the unit in place like any later change of one.

Such a statement is one of a list, or a link of an `&&` or `||` chain: in the arm of an `if` or `case` the build cannot decide, after a link it cannot decide, or after a `return` some paths take in the same file. It stands in text the bundle runs once as written: the top level of a file, an anonymous function, or a file sourced inside a function. A unit stays in place as before when the statement is in the body of a named function, in a loop, in a subshell, a pipeline, a background list or under a redirection; when its text reads `$_` or `$pipestatus`; when a function around it makes local a parameter that a queued unit reads or sets, runs code the build cannot read, or may put options back as it returns; and when the build decides the test around it and removes the test from the bundle.

Deferred code runs after the first prompt, inside a function of the bundle, called from a zle handler. A unit stays in place when its code can tell: it reads `funcstack`, `functrace`, `funcfiletrace`, `funcsourcetrace`, `ZSH_EVAL_CONTEXT`, `zsh_eval_context`, `LINENO`, `$-`, the `monitor` option, `$?` in its first statement, or zle's `BUFFER`, `WIDGET`, `CONTEXT`, `ZLE_STATE`, `PENDING` and `KEYS_QUEUED_COUNT`; it calls `zle` with no arguments; it uses the terminal (`tty`, `stty`, a `-t` test), which a zle handler does not have as its input; it sets the positional parameters (`set --`, `shift`, `argv=`), which are the function's; it defines `TRAPEXIT`, which would fire as the function returns; it runs `print -z` or `print -s`; it expands as a prompt (`${(%)...}`, `print -P`) text with `%i`, `%I`, `%N`, `%e`, `%_` or `%^`, or text not written where it is expanded; or `warn_create_global` may be on where it stands, under which each of its assignments would warn. A completion script's `[ "$funcstack[1]" = "_name" ]` is not such a read: no file names the function a unit runs in. One thing does tell and is left so: a message zsh prints for an error in a unit begins with the function and its line there (`__dz_defer_1:2:`), where code in place begins it with the bundle and its line.

Every unit goes by `IFS`, the locale, `TZ`, the directory, `umask`, the limits and the options that change how code runs, whether it names them or not. Later startup code that sets one keeps the units before it in place, and a unit that sets one stays in place for the code after it. The options that do not count are those of the line editor, history, completion listing, the prompt and `cd` (`auto_cd`, `hist_verify`, `prompt_subst`, `interactive_comments` and the like) and `aliases`, which the build expands by. Setting an option to the state it has is no change: the state is the last one startup code set by name, else zsh's default. An assignment in front of a command (`IFS= read`, `LC_ALL=C sort`) holds for that command and counts for no other code.

A builtin or a function zsh ships that the build has no account of counts as setting something every unit goes by: a unit that runs one stays in place, and so do the units before a later one. The build has an account of the builtins of `zsh/main`, `zmodload` and what each module of zsh 5.9 brings (a module it does not know brings names it does not know), `compinit`, `bashcompinit`, `compaudit`, `add-zsh-hook`, `add-zle-hook-widget`, `colors`, `is-at-least`, `regexp-replace`, `select-word-style` and `zrecompile`. `compinit` reads `fpath`, the `completer` style and Tab's binding, defines the completion widgets, and binds the keys of the functions zsh ships with a key (`^Xa`, `^Xc`, `^Xd`, `^Xe`, `^Xh`, `^Xm`, `^Xn`, `^Xt`, `^X?`, `^XC`, `^X~`, `^X^R`, `^[,`, `^[/`, `^[~`): later code that binds one of them, switches the keymap or sets the style keeps a deferred `compinit` in place.

What counts as later code reading a name:

| Read | Counts as |
| --- | --- |
| An expansion, an arithmetic expression, `[[ -v NAME ]]`, `integer x=NAME` | The variable. `$0` inside a sourced file or a function is that file's own while `function_argzero` is on. |
| `$functions[NAME]`, `$aliases[NAME]`, `$widgets[NAME]`, `$parameters[NAME]`, `$options[NAME]`, `[[ -o NAME ]]` | The function, alias, widget, variable or option; every one of them when the subscript is not known. |
| `$_comps[NAME]` | The completion of the command, and `_comps`; every completion when the subscript is not known. |
| `whence`, `type`, `which`, `where`, `command -v`, `functions`, `alias`, `typeset -p`, `typeset -f` with names | What they name; without names, everything of that kind. `set`, `setopt` and `unsetopt` without arguments read every variable or option. |
| `$commands[NAME]`, a command zsh has to start | `path`, and for a started command every exported variable. `cat`, `chmod`, `cp`, `ln`, `mkdir`, `mv`, `rm`, `rmdir`, `tee` and `touch` are taken to do the same wherever they are found and whatever is exported. |
| A subshell, a pipeline stage, a background list, a command or process substitution | What its code reads; what it sets stays in it. A substitution also reads the aliases its plain words may name, and those their texts name in turn: zsh reads its text when it runs it. `=(LIST)` is such a substitution. |
| A global alias where the build does not expand it: an element of an array, the word a redirection names | The alias. |
| An array subscript, an offset or length in `${NAME:OFFSET:LENGTH}`, the words of `let` and of `printf` after the format, a bare name assigned to a parameter | The parameters the names in it may be: zsh reads them as arithmetic. `${NAME:\|OTHER}`, `${NAME:*OTHER}` and `${NAME:^OTHER}` read `OTHER`. |
| `~NAME`, `${(D)...}`, `${(%)...}` | The named directories, and the parameter `NAME`. `=NAME` reads `path`. |
| A call of a function zsh ships, `functions -c OLD NEW`, `zle -A OLD NEW`, `autoload +X NAME` | The function, the function or widget copied, and `fpath`. |
| `$modules[NAME]`, `$builtins[NAME]`, `zmodload -e`, a builtin or a test a module brings (`zstat`, `strftime`, `-regex-match`) | The module. |
| `trap CODE SIGNAL` | What `CODE` reads and sets, and the function `TRAPSIGNAL`. `kill` and `trap` alone read every `TRAP` function. |
| `add_path`, `add_fpath`, `has_cmd`, `cached_eval` | The list they add to, which they read first; `path` for the command they look up. |
| A test the build decides and removes from the bundle | Nothing: the bundle no longer runs it. A test it decides and leaves as written reads what it names. |
| `(( $+functions[compdef] ))` after a deferred `compinit` | Nothing: a `compdef` that queues is defined in its place. |

What does not count as later code changing a name: an option a function sets under `local_options`, or that a saved `$options` restores; `unset -m`, `unfunction -m` and `unalias -m` with a pattern that matches none of the unit's names.

Code that runs for the first prompt is not startup code: precmd hooks, the substitutions in the prompt, and `zle-line-init` run before deferred code, and the build does not read them. Neither does it check a later startup file of the shell, such as `.zlogin`, against the units of this target. A unit whose names they use is yours to keep out of `[defer]`. A deferred unit that runs after a script in `zshrc.completions/` finds its function waiting to be autoloaded: the function's text and the other functions the script defines are there after the first completion, not before. A signal that arrives before the queue has run finds its trap's code ahead of the units, where the sources have run them.

### Aliases

Aliases are expanded as zsh would parse the sources, and the result is checked with zsh.

| Expanded | Behavior |
| --- | --- |
| Where | As zsh parses the sources: a sourced file one statement at a time, `eval` output at once, a function body with its definition; not in `$(...)`. |
| Which | Regular in command position, and the next word after a value ending in a space; global anywhere but in parentheses of a case pattern; suffix on a command word; never quoted or escaped words, nor the alias being expanded. |
| Aliases | Set before in source order on every path, deferred code's included; a `return` from a file or function is a path; the `aliases` option is honored. |
| Bundle | Code in one block, which zsh parses in one piece, as text and as wordcode, before it sets any alias. |
| Spelled | A word an alias set before the bundle (in `.zshenv` or a global startup file) could expand again is quoted, as `\grep --color=auto`. |
| Checked | zsh reads the statement with its aliases as the expansion without them, and the quoted text the same either way; the parser reads the same shape. |

| Parsed when it runs | Behavior |
| --- | --- |
| Statement | Uses an alias not known on every path, the `aliases` option likewise, or such an alias names a function. |
| Emitted | `\builtin eval '{ ... } always { ... }'` of its text, then `_dot_zsh_raise`: zsh expands with the aliases in effect, on whichever path ran. |
| Only when | It is its own statement in a sourced file, outside deferred code and loops, with no other rewrite, `$0`, or file-level `return`; and it is a function definition or code that reads no `funcstack`, `zsh_eval_context`, `LINENO`, `%N`, and the like. |
| Deferred code | Setting or removing an alias named by a word of it is kept in place, with `alias NAME changed later`. |
| `type`, `whence`, `where` | Report the original `file:line`. |

Left as written, with a warning:

| Reason | Condition |
| --- | --- |
| `not known on every path` | The statement uses an alias not known on every path and cannot be parsed when it runs. |
| `value is not one command of plain words` | Operators, redirections, assignments, or reserved words in the value. |
| `names a function` | `name()` where `name` may be an alias; as above, when it cannot be parsed when it runs. |
| `set by code the build does not follow` | Any alias may be set. |
| `aliases option not known on every path` | `setopt aliases` or `no_aliases` on some paths only; as above. |
| `statement not read by the build` | Syntax the word reader does not follow, and zsh's check fails. |
| `zsh reads the expansion otherwise` | The check fails. |
| `zsh not found` | Nothing to check with. |

### Errors

An error in compiled code stops the same unit the sources would stop.

| Error in | Behavior |
| --- | --- |
| Inlined file, `cached_eval`, `_omz_source` | Stops that file, as `source` does; in a `{ } always` block that records it for `_dot_zsh_status` after it. |
| Global startup file | Stops that file, as zsh does; in a `{ } always { TRY_BLOCK_ERROR=0 }` block. |
| `eval "$(cmd)"` output, in a function too | Stops that output, as `eval` does; same block. |
| `$?` after | 126 for a file, 1 for `eval` output, as zsh gives. |
| `$0` | Restored in the `always` block. |
| Statement parsed when it runs | Stops its file, as in the sources: `_dot_zsh_raise` raises the error `eval` cleared. |

## Helpers

dot-zsh ships zsh helpers that the build evaluates or compiles. Every build writes them to `${XDG_DATA_HOME:-$HOME/.local/share}/dot-zsh/helpers.zsh` when the file is missing or differs; `--dry-run` writes nothing. Load them in `~/.zshrc` after the loader:

```zsh
source ~/.local/share/dot-zsh/helpers.zsh
```

A `source` of the helpers file compiles the text built into dot-zsh, whether or not the file exists; the bundle never reads the file. A file test on it, such as `[[ -r ... ]]`, is true for `-e`, `-a`, `-f`, `-r`, `-w` and false for `-d`, `-x`. A variable the compiled code does not know takes the build's value here, so `${XDG_DATA_HOME:-$HOME/.local/share}/dot-zsh/helpers.zsh` names the file whether or not `XDG_DATA_HOME` is in `ambient`.

The spellings above and in the README are right while `XDG_CACHE_HOME` and `XDG_DATA_HOME` are unset. These are right either way:

```zsh
# dot-zsh: omit
if [[ -z $DOT_ZSH_SKIP && -r ${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/zshrc.zsh ]]; then
  source ${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/zshrc.zsh
  return
fi
source ${XDG_DATA_HOME:-$HOME/.local/share}/dot-zsh/helpers.zsh
```

| Helper | Behavior |
| --- | --- |
| `add_path DIR...` | Prepends the directories that exist to `path`; evaluated at build time. |
| `add_fpath DIR...` | Prepends each directory that exists to `fpath` in turn; evaluated at build time. |
| `add_plugin_path DIR...` | Appends the directories that exist to `zsh_plugin_path`; evaluated at build time. |
| `add_plugins [CMD:]NAME...` | When `CMD` (else `NAME`) is a command: appends `NAME/NAME.zsh` or `NAME.zsh` from `zsh_plugin_path` to `zsh_plugin_sources`, else `NAME` to `plugins` when `$ZSH/plugins/NAME` exists; evaluated at build time. |
| `has_cmd NAME` | Whether `NAME` is a command on `PATH`; decided at build time. |
| `cached_eval NAME CMD [ARG...]` | Sources the output of `CMD`, cached in `${XDG_CACHE_HOME:-$HOME/.cache}/dot-zsh/eval/NAME.zsh` until `CMD` is newer. `CMD` runs as the shell would run that word, so a function of that name runs. A `CMD` without a `/` that is no command on the search path, or one that names no executable file, sources nothing and starts no process. A failing `CMD`, one a signal ends among them, caches and sources nothing, removes nothing, and runs again at the next start. The build runs `CMD` and compiles the output; see [Folded commands](#folded-commands). |
| `defer CODE` | Queues `CODE` to run after the first prompt; see [Deferred code at runtime](#deferred-code-at-runtime). |

The file also makes `path`, `fpath`, `plugins`, `zsh_plugin_path`, and `zsh_plugin_sources` unique, and defines the `_defer_*` functions and `_defer_queue` that `defer` uses. Functions in `cached_eval` output are reported at its cache file; when the compiled code does not know `XDG_CACHE_HOME`, at the one the build's environment names.

The build recognizes a helper by a fingerprint of its function body: the shipped definitions, a definition elsewhere with the same body, and oh-my-zsh's `_omz_source`. A call to any other definition runs as written and produces a warning such as `<name>: unrecognized definition <hash>; left to runtime`; for `defer`, `[defer]` code then runs in place.

## zsh-autosuggestions

| Key | Behavior |
| --- | --- |
| Recorded | First run of `_zsh_autosuggest_bind_widgets`, in a login shell on a pty started from a scratch copy of the bundle with what build commands see (see `ambient`), after `defer source` compiled the plugin; once per bundle text. |
| Emitted | After the plugin: the functions and widgets that run made, and `_ZSH_AUTOSUGGEST_BIND_COUNTS`, as code; no `eval`. |
| Runs when | Widgets and their values, and `ZSH_AUTOSUGGEST_*` parameters, are as recorded; otherwise the plugin binds them. |
| After | The plugin's `_zsh_autosuggest_bind_widgets` is back; the build's helpers are gone. |

Left to the plugin when:

| Condition | Detail |
| --- | --- |
| The run changes other parameters, removes a function, widget, or parameter, or makes a widget other than `user:` or `completion:` | The plugin binds the widgets at runtime. |
| The run names a function that is not plain | The plugin binds the widgets at runtime. |
| Code names an alias set before the bundle | The plugin binds the widgets at runtime. |

## Verify

`dot-zsh verify` runs two login shells on a pty and compares what each reaches. It never rebuilds.

| Run | Behavior |
| --- | --- |
| Shells | `-zsh` on a pty, bundle then sources (`DOT_ZSH_SKIP=1`); when they differ, sources then bundle again, and a difference is reported only when both runs show it. Each side keeps the files its shells write to the scratch `ZDOTDIR`, such as completion dumps, for the whole `verify`; a side whose shell changed them starts once more, so each side is compared as a second start of that side finds them. While the bundle's first shell runs, a sources shell whose first start will write those files starts beside it from a scratch dir of its own; it is not compared. That is a sources side with nothing kept yet, and one that starts from a copy of a dump written with a `<target>.completions` directory in its search path. |
| `--direct` | The bundle shell sources the first target's bundle in place of `.zshrc`. |
| `ZDOTDIR`, cwd | Scratch dir whose startup files source `~/.zshenv` if it exists, else `${ZDOTDIR:-$HOME}/.zshenv`, then the global `zprofile`, `zshrc`, `zlogin` from `[system].dir` and `.zprofile`, `.zshrc`, `.zlogin` from `${ZDOTDIR:-$HOME}`, as zsh reads them; the dump hook after `.zshrc`. |
| `$ZDOTDIR` | What a login shell has while each of those files runs and after: unset at first, unless `ZDOTDIR` names a directory other than `$HOME` and `~/.zshenv` does not exist; then what the files set. The scratch dir only while `/etc/zshenv` runs. |
| Environment | What build commands see of the caller (see `ambient`), its `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`, `LC_TERMINAL`, `LC_TERMINAL_VERSION`, session variables (`DISPLAY`, `SSH_*`, ...), and `[verify].env`; `PATH=/usr/bin:/bin:/usr/sbin:/sbin`; `ZSH_COMPDUMP` in the scratch dir. |
| Dump | At the first prompt once `_defer_queue` and `_dot_zsh_defer_queue` are empty and no stamp is being written in the scratch dir; then `kill -KILL` for the shell, every process left in its session, and every process that carries its `__dzv_session` variable. A process that leaves the session without that variable in an environment dot-zsh can read, as for Apple's own programs on macOS, outlives the shell. |
| Compared | Options, aliases (all kinds), functions, widgets, key bindings per keymap, keymaps, zstyles, named dirs, modules, disabled names, math functions, traps, global parameters and their types. |
| Not written | History (`HISTFILE` scratch after `.zshrc`), bundle, wordcode, the completion dump and its stamp (`compinit` dumps to the scratch dir whatever `-d` names, `_comp_dumpfile` as given, and a stamp is written only for a dump in the scratch dir; `ZSH_COMPDUMP` is in the scratch dir, where each side starts from a copy of the user's dump, the one stamped last among those a build looks for (see [Completion dump](#completion-dump)), and is compared as that dump's path), zoxide data (`_ZO_DATA_DIR` scratch); startup's own cache refreshes still run, and code that writes a dump itself at a path other than `$ZSH_COMPDUMP` writes there. |

Stops and warnings:

| Case | Behavior |
| --- | --- |
| `.zwc` not current | The bundle would recompile it, so verification stops. |
| Bundle not built | Stops. |
| `.zshrc` does not load the bundle | Stops. |
| Bundle loaded with `DOT_ZSH_SKIP=1` | Stops. |
| A bundle a build would rewrite | Warns with `<bundle>: stale` on stderr and compares it as built. Answered from [`inputs.json`](#unchanged-inputs) when nothing the last build read has changed. |

Tolerated differences:

| Case | Detail |
| --- | --- |
| dot-zsh's own | `_dot_zsh_*`, `__dz<N>`, `__dz0_<N>`, `__dz_head`, `__dzv_*`; the bundle's `type` and `whence`, which run the builtins when copied without `_dot_zsh_whence`. |
| `DOT_ZSH_SKIP` | Sources only. |
| `fpath` | The bundle's `<target>.completions` directory is dropped. |
| `<target>.completions/` scripts | Sourced in the bundle shell before the dump, aliases off, as the first Tab loads them. |
| Function bodies | As zsh lists them; `${__dzN}` for a `$(cmd)`, a `{ } always` block for `eval "$(cmd)"`, native expansions for their command; a backslash before a word, which the build adds against a second alias expansion. |
| `zle-*` hooks | Equal when they run the same widgets in the same order, directly or through `add-zle-hook-widget`; its indices count for order only. |
| Queue residue, bundle only | `add-zle-hook-widget`, `azhw:*`, `_defer_drain`, `_defer_typeahead`, `zle-hook types`. |
| `menu-select` | Completion widget in the bundle, complist's builtin in the sources: deferred `compinit` runs after `zmodload zsh/complist`; with zsh-autosuggestions' copy. |
| Session values | Parameters matching `[verify].ignore`; `$$`, `RANDOM`, `SECONDS`, `TTY`, `COLUMNS`, ... not dumped. |

The `[verify]` table:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `ignore` | array of strings | `[]` | Parameters allowed to differ between the two shells; glob patterns. |
| `env` | array of strings | `[]` | Extra variables passed from the caller to both shells; glob patterns. |

## Switches

| Switch | Effect |
| --- | --- |
| `DOT_ZSH_SKIP=1` | Loads the sources and lets zsh read the global startup files. |
| `# dot-zsh: omit` | Drops the statement that follows from a bundle. The comment must be on the line immediately before the statement. |