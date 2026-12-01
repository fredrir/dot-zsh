# dot-zsh reference

Complete reference for `dot-zsh`: the command line, `config/zsh/build.toml` schema, build output, compilation and runtime behavior, helpers, zsh-autosuggestions support, and verification. For the overview, see the [README](../README.md).

Install with `cargo install --locked --git https://github.com/fredrir/dot-zsh`.

## Contents

- [CLI](#cli)
  - [Commands](#commands)
  - [Options](#options)
  - [Output and exit status](#output-and-exit-status)
  - [JSON](#json)
- [Configuration](#configuration)
  - [Top-level keys](#top-level-keys)
  - [Targets](#targets)
  - [System](#system)
  - [Defer](#defer)
  - [Fold](#fold)
  - [Validation](#validation)
- [Build output](#build-output)
  - [Wordcode](#wordcode)
  - [Build cache](#build-cache)
  - [Completion dump](#completion-dump)
- [Compilation model](#compilation-model)
  - [Build order](#build-order)
  - [Bundle layout](#bundle-layout)
  - [Inlined code](#inlined-code)
  - [Folded commands](#folded-commands)
  - [Deferred code](#deferred-code)
  - [Native rewrites](#native-rewrites)
  - [Build-time decisions](#build-time-decisions)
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

`dot-zsh` builds every target in the root's `config/zsh/build.toml`. A command selects another operation. The default root is `$DOTFILES`, then `~/dotfiles`; `--root` overrides it.

### Commands

| Command | Arguments | Description |
| --- | --- | --- |
| `dot-zsh` | — | Compiles the zsh startup config into one bundle with fixed command output folded in. |
| `dot-zsh where` | `<NAME>...` | Prints the file and line where bundled shell functions were defined. One or more names are required. |
| `dot-zsh verify` | — | Compares the state a login shell reaches from the bundle and from the sources. |

### Options

`--root` and `--help` are global. The other options belong to the command named in the Scope column.

| Option | Scope | Description |
| --- | --- | --- |
| `--root <ROOT>` | all commands | Sets the root holding `config/zsh/build.toml`; defaults to `$DOTFILES`, then `~/dotfiles`. |
| `-h`, `--help` | all commands | Shows help for the selected command and exits. |
| `-n`, `--dry-run` | `dot-zsh` | Shows whether the bundle would change without writing it. |
| `--json` | `dot-zsh` | Prints the targets as JSON. |
| `--json` | `verify` | Prints the differences as JSON; conflicts with `--verbose`. |
| `-v`, `--verbose` | `verify` | Shows differing values in full; multi-line ones as a diff. |
| `-d`, `--direct` | `verify` | Sources the bundle in place of `~/.zshrc`, for one built under `--root`. |
| `--completions <SHELL>` | `dot-zsh` only | Prints a shell completion script for the named shell and exits. Values: `bash`, `elvish`, `fish`, `powershell`, `zsh`. Cannot be combined with other arguments. |
| `-V`, `--version` | `dot-zsh` only | Prints the version and exits. |

### Output and exit status

Building prints one line per target:

```text
<name>  <path>  <status>  <N> inlined  <N> folded  <N> deferred
```

`<status>` is `current`, `would update` (with `--dry-run`), or `updated`. When the target sets `system = true`, `  system compiled` or `  system left to zsh` is appended. Each refreshed completion dump adds a line `<path>  completion dump refreshed`. Warnings and skipped notes go to stderr as `dot-zsh: <note>`.

Errors are printed as `dot-zsh: <message>` on stderr and exit 1. A successful build exits 0.

`dot-zsh where` prints `<name>  <file:line>` for each name. A name that is not a bundled function prints `dot-zsh: <name>: not a bundled function` on stderr; the remaining names are still checked, and the command exits 1 if any name was missing.

`dot-zsh verify` prints `bundle matches sources` and exits 0 when there are no differences. Otherwise it prints the differing table, then each name with short bundle and sources excerpts, and exits 1; `--verbose` prints full values instead, with multi-line values as a unified diff. Stale bundles are reported on stderr as `dot-zsh: <bundle>: stale`, but do not by themselves change the exit status. A bundle that is not built, whose `.zwc` is not current, or that `~/.zshrc` does not load is a fatal error and exits 1.

### JSON

`dot-zsh --json` prints a JSON array of target objects with the fields `name`, `path`, `changed`, `inlined`, `folded`, `deferred`, `warnings`, `skipped`, `system`, and `refreshed`. `system` is `null` when the target does not set `system`, and otherwise reports whether the global startup files were compiled (`true`) or left to zsh (`false`).

`dot-zsh verify --json` prints an object with `stale` (bundle paths) and `differences`. Each difference has `table`, `name`, `bundle`, `sources`, and an `excerpt` object with `bundle` and `sources` strings cut to 60 characters. The exit status remains 0 or 1 as for the text output.

## Configuration

The build reads `<root>/config/zsh/build.toml`. Unknown keys are rejected at every level.

### Top-level keys

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `output` | path (string) | required | Build directory under the root; holds `<name>.zsh`, its sidecars, and `commands.json`. |
| `ambient` | array of strings | `[]` | Variable names the build reads from its own environment and treats as known while compiling a target's code. A name absent from the environment is known unset. |
| `target` | array of tables | `[]` | `[[target]]` entries; each produces a bundle. |
| `fold` | table | defaults | Commands folded at build time; see [Fold](#fold). |
| `system` | table | defaults | Global startup file settings; see [System](#system). |
| `defer` | table | defaults | Code run after the first prompt; see [Defer](#defer). |

### Targets

Each `[[target]]` describes one bundle and its sidecars.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | string | required | Bundle basename: `<name>.zsh`, `<name>.zsh.zwc`, `<name>.origins`, `<name>.completions/`, `<name>.rcs.zsh`. |
| `source` | path (string) | required | Startup file to compile, relative to the root. |
| `env` | array of paths | `[]` | Files relative to the root analyzed for their effect on build state; not emitted. Their aliases are known while the global startup files are analyzed, and their state is known when the target's `source` compiles. |
| `profile` | path (string) | none | Repo file linked as `~/.zprofile` and compiled into the login block. Requires `system = true`. |
| `system` | boolean | `false` | `true`: compiles the global `zprofile` and `zshrc` into this target. At most one target may set it. |

### System

The `[system]` table is used by a target with `system = true`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `dir` | path (string) | `/etc` on macOS, `/etc/zsh` elsewhere | Directory zsh was built to read the global `zprofile` and `zshrc` from. |
| `ambient` | array of strings | `[]` | Variables known while the global files run. `PATH` is never known there. |
| `path_helper_root` | string | `""` | Prefix for `/etc/paths` and `/etc/manpaths`, used as `PATH_HELPER_ROOT`. |

### Defer

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `compinit` | boolean | `false` | Defer oh-my-zsh's statements from the dump path to `_omz_source`. |
| `plugins` | array of strings | `[]` | oh-my-zsh plugin names; glob patterns. |
| `evals` | array of strings | `[]` | `cached_eval` names; glob patterns. |
| `files` | array of strings | `[]` | Sourced files relative to the root; glob patterns. |

### Fold

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `commands` | array of strings | `[]` | Commands whose output is folded at build time. Each entry is split on whitespace into a program and arguments and matched exactly; the program is matched by file name. |
| `timeout_ms` | integer | `5000` | Timeout for each command run for folding, in milliseconds. |

### Validation

- `output` is required.
- A target with `profile` must also set `system = true`.
- At most one target may set `system = true`.
- Every `[fold].commands` entry must have a non-whitespace program.
- Every `[defer].plugins`, `[defer].evals`, and `[defer].files` entry must be a valid glob pattern.

## Build output

Paths below are relative to the root unless absolute. The `output` key in the config sets the build directory; the paths here use `.cache/zsh/build` and the target name `zshrc` as examples.

| Path | What it is |
| --- | --- |
| `config/zsh/build.toml` | Input: targets, ambient variables, commands folded at build time, deferred code. |
| `.cache/zsh/build/zshrc.zsh` | Bundle. |
| `.cache/zsh/build/zshrc.zsh.zwc` | Wordcode for the bundle; see [Wordcode](#wordcode). |
| `.cache/zsh/build/zshrc.origins` | Function name to defining `file:line`; read by `dot-zsh where` and the bundle's `type`/`whence`. |
| `.cache/zsh/build/zshrc.completions/` | `cached_eval` output that is an autoloadable `#compdef` script; first in `fpath` at a deferred `compinit`, loaded on the first Tab. |
| `.cache/zsh/build/commands.json` | Build cache; see [Build cache](#build-cache). |
| `.cache/zsh/build/zshrc.rcs.zsh` | Guard sourced by `~/.zshenv`; written only when every global startup file compiled. |
| `$ZSH_CACHE_DIR/completions/_NAME` | Completion file an oh-my-zsh plugin's background job rewrites on each start; written by the build. |
| `~/.zcompdump-*.fpath` | `fpath` the completion dump was built for; see [Completion dump](#completion-dump). |
| Target `profile` | `~/.zprofile` (macOS); the target's `profile` file is linked there. |

### Wordcode

The build compiles the wordcode file (`.zwc`) with `$SHELL` if that is zsh, else `zsh` on `PATH`. A shell that read the bundle as text (`$ZSH_EVAL_CONTEXT` does not end in `filecode`) recompiles it in the background; zsh does this when the wordcode is older or from another zsh version. Otherwise no process starts.

### Build cache

`commands.json` keeps `[fold].commands` output and `cached_eval` output between builds, along with other build results. An entry is reused until its key changes:

- the program: its resolved path, mtime, size, or the build `PATH`;
- a `#!` script: also until its git checkout's commit changes; outside a git checkout it is not kept;
- zsh's check of respelled generated code: until zsh changes;
- completion files plugin jobs write: until the command changes;
- zsh-autosuggestions' recorded binding: until the bundle changes.

### Completion dump

`~/.zcompdump-*.fpath` records the `fpath` the completion dump was built for. While the recorded `fpath` matches and the dump is not newer than that stamp, the bundle runs `compinit -C`. A build removes a dump whose completion functions changed, and removes `compdump` staging files (`<dump>.$HOST.<pid>`) older than a minute.

## Compilation model

The compiler walks each target's startup code in execution order and tracks the shell state it can know at build time. It replaces what that state decides and keeps the rest. Each target is independent.

### Build order

1. Read the config, ambient variables, hostname, `PATH`, and the build cache; find the zsh used for wordcode.
2. Compute the login block when `system = true`; the `env` files are analyzed so their aliases are known while the global files are analyzed. Then compile the target's `source`.
3. Place completion scripts, record the zsh-autosuggestions binding, and emit the bundle.
4. Unless `--dry-run`, write the bundle, completion files, wordcode, origins, and guard; refresh completion dumps; save the cache.

### Bundle layout

- A header comment, `# dot-zsh: <id> generated from <source>`.
- A prelude that starts a background `zcompile` when zsh read the bundle as text instead of wordcode (see [Wordcode](#wordcode)).
- Folded values as `typeset -g __dzN=...`, then the helpers the rewrites need and the `type`/`whence` wrappers.
- The compiled startup code in one `{ ... }` block, which zsh parses before it runs any of it.

### Inlined code

Files sourced by absolute path, `cached_eval` output, and `_omz_source` files are compiled into the bundle instead of being read at startup. Relative `source` paths and files that do not compile stay as written. `eval "$(cmd)"` output is inlined when `cmd` is in `[fold].commands`; inside a function it becomes a `{ } always` block when it parses and reads no call frames or line numbers. Code that would mean something else after inlining is kept in place or left to runtime; see [Runtime semantics](#runtime-semantics).

### Folded commands

`[fold].commands` lists the commands whose output is run once at build time. A command substitution of a listed command is folded to a `${__dzN}` constant when the build can evaluate it; `eval "$(cmd)"` output is inlined as code. `cached_eval` output is also run at build time: it is inlined, written to `zshrc.completions/` when it is an autoloadable `#compdef` script and `compinit` is deferred, or deferred when `[defer].evals` matches. See [Build cache](#build-cache) for reuse rules and [Fold](#fold) for the configuration.

### Deferred code

`[defer]` selects oh-my-zsh plugin files, `cached_eval` names, sourced files, and oh-my-zsh's compinit section. Selected code is wrapped in a function and queued through the dotfiles' `defer` at its original place. See [Defer](#defer) for configuration and [Deferred code at runtime](#deferred-code-at-runtime) for when the queue runs.

### Native rewrites

| Rewrite | Behavior |
| --- | --- |
| `eval` of `path_helper -s` | Native zsh; runs `path_helper` when `PATH`/`MANPATH` hold `$`, `` ` ``, `\`, `"`, tabs, newlines, or double spaces. |
| `eval "$(cmd)"` | Output inlined when `cmd` is in `[fold].commands`. |
| `eval "$(cmd)"` in a function | Output inlined as a `{ } always` block when it parses and reads no call frames or line numbers. |
| `((( a )) && b)` in output | Respelled `( (( a )) && b)` when zsh reads both alike. |
| `$(atuin uuid)` | Native UUIDv7; runs `atuin uuid` when `/dev/urandom` or `epochtime` fails; kept when its output changes form. |
| `$(locale LC_CTYPE)` | `${langinfo[CODESET]}`; runs `locale` when `zsh/langinfo` fails; kept when `locale` prints more than the codeset. |
| `$(emulate)` | `zsh` at top level; kept once compiled code may change the emulation. |
| `$(command -v name)` | Path on the build search path; kept for functions, aliases, builtins, function bodies, and loops. |
| `command rm -f FILE...` | Runs `rm` only when a file is there; `FILE` is plain, or double-quoted with only `$`, `{`, `}` expansions. |
| Background job writing `"$ZSH_CACHE_DIR/completions/_NAME"` | Run once by the build against a scratch cache, with `NAME` on the search path; its file is written by the build; the bundle runs the job only when the file is missing. Kept when it reads a zstyle set before it. |

### Build-time decisions

| Decision | Result |
| --- | --- |
| `if` chain | Only the arm that runs; `:` when none does. |
| `test && cmd`, `test \|\| cmd` | `cmd`; `:` or `! :` (same status) when it never runs. |
| Tests | `has_cmd name`, `(( $+commands[name] ))`, `true`, `false`, `[[ ]]` on constants; with `!`, `&&`, `\|\|`. |
| Function run once | Tests in its body are decided when only definitions lie between its definition, the statement that starts with its call, and its `unset -f` or `unfunction`, and its file names it nowhere else. |
| Kept | Variable and file tests, loop bodies, and arms that share lines or read `$?` first. |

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
| `emulate` | Not modeled. |
| Unrewritable `return`, parse error | Same as inlined files. |
| `~/.zprofile` | Not linked to `profile`. |
| `zlogin`, `zlogout` | Always read by zsh. |

Aliases set by the global files:

| File(s) | Behavior |
| --- | --- |
| `zshenv`, `zprofile`, `~/.zprofile`, `zshrc` | Expanded in the code after them, compiled or left to zsh; `system = true` target only. |
| `zprofile`, `~/.zprofile` | Login shells only, so their aliases are not known on every path. |
| A file that does not parse | Any alias may be set. |

### Deferred code at runtime

`[defer]` code is wrapped in a function and queued by `defer` at its original position. When the queue runs depends on the shell:

| Runtime | Behavior |
| --- | --- |
| Prompt follows | Queued through `defer` at its original place; runs after the first prompt. |
| `zsh -i -c`, `zsh -i script`, no zle | Runs in place. |
| Line typed before the queue empties | The queue runs first. |
| `compdef` before a deferred `compinit` | Queued in order with the deferred code. |
| `defer source FILE` | `FILE` is compiled with the state startup leaves, as a function `defer` queues in its place; left as written when it does not compile. Top level only. |
| Deferred `compinit` | Sees `fpath` as of its original place, `zshrc.completions/` first. |
| `cached_eval` of a `#compdef` script | File in `zshrc.completions/`; inlined without a deferred `compinit`. |

A unit selected for deferral stays in place when:

| Case | Reason |
| --- | --- |
| Top level | Uses `typeset`, `local`, `trap`, `emulate -L`, local options, `return`, or loop control. |
| compinit section | Uses `$0`, sets `fpath`, or shares lines. |
| Later startup code | Changes or calls an alias, function, widget, zstyle, option, variable, completion, or key binding it sets; or changes a key binding or zstyle it reads. |
| Any unit | Adds a precmd hook; or `defer` is unrecognized. If `defer` is unrecognized, no `[defer]` code is deferred. |

### Aliases

Aliases are expanded as zsh would parse the sources, and the result is checked with zsh.

| Expanded | Behavior |
| --- | --- |
| Where | As zsh parses the sources: a sourced file one statement at a time, `eval` output at once, a function body with its definition; not in `$(...)`. |
| Which | Regular in command position, and the next word after a value ending in a space; global anywhere; suffix on a command word; never quoted or escaped words, nor the alias being expanded. |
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

`add_path`, `add_plugin_path`, `add_plugins`, `add_fpath`, `has_cmd`, `cached_eval`, `_omz_source`, and `defer` are compiled when their definitions match [tests/fixtures/utils.zsh](../tests/fixtures/utils.zsh) and oh-my-zsh's; any other definition runs as written.

The build recognizes a definition by a fingerprint of its body. A call to an unrecognized definition produces a warning such as `<name>: unrecognized definition <hash>; left to runtime`; for `defer`, `[defer]` code then runs in place.

## zsh-autosuggestions

| Key | Behavior |
| --- | --- |
| Recorded | First run of `_zsh_autosuggest_bind_widgets`, in a login shell on a pty started from the bundle, after `defer source` compiled the plugin; once per bundle text. |
| Emitted | After the plugin: the functions and widgets that run made, and `_ZSH_AUTOSUGGEST_BIND_COUNTS`, as code; no `eval`. |
| Runs when | Widgets and their values, and `ZSH_AUTOSUGGEST_*` parameters, are as recorded; otherwise the plugin binds them. |
| After | The plugin's `_zsh_autosuggest_bind_widgets` is back; the build's helpers are gone. |

Left to the plugin when:

| Condition | Detail |
| --- | --- |
| The run changes other parameters, removes a function, widget, or parameter, or makes a widget other than `user:` or `completion:` | The plugin binds the widgets at runtime. |
| The run names a function that is not plain | The plugin binds the widgets at runtime. |
| Code names an alias set before the bundle | The plugin binds the widgets at runtime. |
| Dry run without a record | The plugin binds the widgets at runtime. |

## Verify

`dot-zsh verify` runs two login shells on a pty and compares what each reaches. It never rebuilds.

| Run | Behavior |
| --- | --- |
| Shells | `-zsh` on a pty, bundle then sources (`DOT_ZSH_SKIP=1`). |
| `--direct` | The bundle shell sources the first target's bundle under `--root` in place of `~/.zshrc`. |
| `ZDOTDIR`, cwd | Scratch dir: links to `~/.zshenv`, `~/.zprofile`, `~/.zlogin`, `~/.zlogout`; `.zshrc` sources `~/.zshrc`, then the dump hook. |
| Environment | Caller's terminal variables (`TERM`, `LANG`, `LC_*`, `WEZTERM_*`, ...) and `ambient`; `PATH=/usr/bin:/bin:/usr/sbin:/sbin`; no `WEZTERM_GO_TO`, `ZSH_COMPDUMP`. |
| Dump | At the first prompt once `_defer_queue` is empty; then `kill -KILL`. |
| Compared | Options, aliases (all kinds), functions, widgets, key bindings per keymap, keymaps, zstyles, named dirs, modules, disabled names, math functions, traps, global parameters and their types. |
| Not written | History (`HISTFILE` scratch after `~/.zshrc`), bundle, wordcode, `~/.zcompdump*`, zoxide data (`_ZO_DATA_DIR` scratch); startup's own cache refreshes still run. |

Stops and warnings:

| Case | Behavior |
| --- | --- |
| `.zwc` not current | The bundle would recompile it, so verification stops. |
| Bundle not built | Stops. |
| `~/.zshrc` does not load the bundle | Stops. |
| Bundle loaded with `DOT_ZSH_SKIP=1` | Stops. |
| A bundle a build would rewrite | Warns with `<bundle>: stale` on stderr and compares it as built. |

Tolerated differences:

| Case | Detail |
| --- | --- |
| dot-zsh's own | `_dot_zsh_*`, `__dz<N>`, `__dz0_<N>`, `__dz_head`, `__dzv_*`; the bundle's `type` and `whence`, which run the builtins when copied without `_dot_zsh_whence`. |
| `DOT_ZSH_SKIP` | Sources only. |
| `fpath` | The bundle's `<target>.completions` directory is dropped. |
| `<target>.completions/` scripts | Sourced in the bundle shell before the dump, aliases off, as the first Tab loads them. |
| Function bodies | As zsh lists them; `${__dzN}` for a `$(cmd)`, a `{ } always` block for `eval "$(cmd)"`, native expansions for their command; a backslash before a word, which the build adds against a second alias expansion. |
| `add-zle-hook-widget` indices | Order only. |
| Queue residue, bundle only | `add-zle-hook-widget`, `azhw:*`, `_defer_drain`, `_defer_typeahead`, `zle-*` dispatchers, `zle-hook types`. |
| `menu-select` | Completion widget in the bundle, complist's builtin in the sources: deferred `compinit` runs after `zmodload zsh/complist`; with zsh-autosuggestions' copy. |
| Session values | `ATUIN_SESSION`; `$$`, `RANDOM`, `SECONDS`, `TTY`, `COLUMNS`, ... not dumped. |

## Switches

| Switch | Effect |
| --- | --- |
| `DOT_ZSH_SKIP=1` | Loads the sources and lets zsh read the global startup files. |
| `# dot-zsh: omit` | Drops the statement that follows from a bundle. The comment must be on the line immediately before the statement. |