<div align="center">

# dot-zsh

**Your zsh startup, compiled.**

dot-zsh compiles your zsh startup files into one optimized bundle: build-time
decisions are made once, fixed command output is folded in, and `[defer]` work
runs after your first prompt.

[Install](#install) · [Quick start](#quick-start) · [How it works](#how-it-works) ·
[Commands](#commands) · [Reference](docs/reference.md)

[![MIT license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.97+](https://img.shields.io/badge/rust-1.97%2B-orange.svg)](https://rustup.rs)
[![macOS and Linux](https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey.svg)](#install)

![dot-zsh building, tracing, and verifying a zsh bundle](docs/assets/demo.gif)

<sub>42 ms → 18 ms to first prompt on the demo config (median of 35 runs,
macOS on Apple silicon). <a href="docs/assets/demo.mp4">MP4 video</a></sub>

</div>

## Why dot-zsh?

A zsh startup file is a program that runs on every shell, and most of it does
the same work every time: sourcing files, testing for commands, running
`brew shellenv`, initializing `fzf` and `zoxide`, setting up completion.
dot-zsh compiles that program once, at build time, and emits one bundle that
zsh loads as wordcode.

- **Keep your config.** No new shell, framework, or plugin manager. The input is
  ordinary zsh; the output is ordinary zsh.
- **Do fixed work once.** Sourced files are inlined, branches are resolved, and
  commands in `[fold].commands` are run at build time. `brew shellenv`,
  `fzf --zsh`, and `zoxide init` become constants.
- **Move slow work after the prompt.** Completion setup, oh-my-zsh plugins,
  `cached_eval` output, and `defer source` files are queued and run after the
  first prompt in interactive shells.
- **Check the result.** `dot-zsh verify` starts one shell from the bundle and
  one from the sources, lets both settle, and diffs the state they reached.
- **Stay traceable.** `type`, `whence`, and `dot-zsh where` report the original
  `file:line`, not the line in the bundle.

## Install

Requires [Rust](https://rustup.rs) 1.97 or newer and zsh.

```sh
cargo install --locked --git https://github.com/fredrir/dot-zsh
```

From a checkout:

```sh
git clone https://github.com/fredrir/dot-zsh
cd dot-zsh
cargo install --locked --path .
```

Upgrade with the same command plus `--force`. Optional zsh completions:

```sh
mkdir -p ~/.zfunc
dot-zsh --completions zsh > ~/.zfunc/_dot-zsh
```

Add `~/.zfunc` to `fpath` before `compinit`:

```zsh
fpath=(~/.zfunc $fpath)
```

## Quick start

dot-zsh reads `config/zsh/build.toml` from `$DOTFILES` (or `~/dotfiles`), or
from the checkout passed with `--root`.

### 1. Move your zshrc into the repo

```sh
mkdir -p ~/dotfiles/config/zsh
mv ~/.zshrc ~/dotfiles/config/zsh/zshrc.zsh
ln -s ~/dotfiles/config/zsh/zshrc.zsh ~/.zshrc
```

### 2. Add a build file

`~/dotfiles/config/zsh/build.toml`:

```toml
output = ".cache/zsh/build"

[[target]]
name = "zshrc"
source = "config/zsh/zshrc.zsh"
```

### 3. Load the bundle

At the top of `~/dotfiles/config/zsh/zshrc.zsh`:

```zsh
# dot-zsh: omit
if [[ -z $DOT_ZSH_SKIP && -r ${DOTFILES:-$HOME/dotfiles}/.cache/zsh/build/zshrc.zsh ]]; then
  source "${DOTFILES:-$HOME/dotfiles}/.cache/zsh/build/zshrc.zsh"
  return
fi
```

The rest of the file is your normal zshrc. `# dot-zsh: omit` keeps the guard
out of the bundle; `DOT_ZSH_SKIP=1` makes zsh read the sources instead.

### 4. Build

```sh
dot-zsh
```

Open a new terminal. After editing your config, run `dot-zsh` again;
`dot-zsh -n` shows whether the bundle would change without writing it.

If you use a `$DOTFILES` other than `~/dotfiles`, adjust the guard and pass
`--root` (or export `$DOTFILES`) when building.

## Commands

| Command | What it does |
| --- | --- |
| `dot-zsh` | Build every target. |
| `dot-zsh -n` | Show whether the bundle would change, without writing. |
| `dot-zsh where NAME...` | Print the original `file:line` for bundled functions. |
| `dot-zsh verify` | Compare a shell started from the bundle with one from the sources. |
| `dot-zsh --completions zsh` | Print a completion script (zsh, bash, fish, elvish, PowerShell). |

`--root DIR` points at another dotfiles checkout; `--json` prints
machine-readable output. Every flag and exit status is in the
[CLI reference](docs/reference.md#cli).

## Configuration

A minimal `config/zsh/build.toml` needs one target:

```toml
output = ".cache/zsh/build"

[[target]]
name = "zshrc"
source = "config/zsh/zshrc.zsh"
```

Add the pieces you need:

```toml
output = ".cache/zsh/build"
ambient = ["HOME", "USER", "HOMEBREW_PREFIX"]

[[target]]
name = "zshrc"
source = "config/zsh/zshrc.zsh"
env = ["config/zsh/env.zsh"]         # read for build state; not emitted
profile = "config/zsh/zprofile.zsh"  # linked as ~/.zprofile
system = true                        # compile global startup files too

[fold]
commands = [
  "brew --prefix",
  "brew shellenv zsh",
  "fzf --zsh",
  "zoxide init zsh",
]

[defer]
compinit = true                          # oh-my-zsh's compinit section
plugins = ["git", "docker", "kubectl"]  # oh-my-zsh plugin names
files = ["config/zsh/completions.zsh"]  # queued by defer source
```

| Key | Default | What it does |
| --- | --- | --- |
| `output` | required | Directory for the bundle and sidecars, under the root. |
| `ambient` | `[]` | Variable names the build may read from its environment. |
| `[[target]].name` | required | Bundle basename. |
| `[[target]].source` | required | Startup file to compile. |
| `[[target]].env` | `[]` | Files read for build state; not emitted. |
| `[[target]].profile` | none | File linked as `~/.zprofile`; requires `system = true`. |
| `[[target]].system` | `false` | Compile the global startup files into this target. |
| `[fold].commands` | `[]` | Commands run once at build time; their output is folded in. |
| `[defer]` | off | `compinit`, `plugins`, `evals`, and `files` to run after the prompt. |
| `[system]` | platform defaults | `dir`, `ambient`, and `path_helper_root` for global files. |

`env` files are read by the build but not copied into the bundle. They should
be files zsh already reads before `~/.zshrc` (often through a symlinked
`~/.zshenv`), so the runtime environment matches the build. `[defer]` needs the
dotfiles' `defer` helper; dot-zsh recognizes the definition in
[tests/fixtures/utils.zsh](tests/fixtures/utils.zsh), and without it deferred
code runs in place.

The full schema, defaults, and runtime rules are in the
[configuration reference](docs/reference.md#configuration).

## How it works

dot-zsh parses your startup files with a zsh parser and tracks what it can know
at build time: aliases, functions, options, variables, and the commands on
`PATH`. It rewrites only what that state decides.

```text
config/zsh/build.toml
        │
        ▼
   resolve ── inline sourced files, expand aliases, choose branches
        │
        ▼
   fold ───── run fixed commands once; emit their output as constants
        │
        ▼
   defer ──── queue compinit, plugins, cached_eval, and defer source files
        │
        ▼
   emit ───── zshrc.zsh + zshrc.zsh.zwc + zshrc.origins
        │
        ▼
   ~/.zshrc sources the bundle
```

The startup code in the bundle is one `{ ... }` block with a wordcode sidecar.
If zsh reads the text instead of the wordcode, it recompiles it in the
background. When a statement cannot be shown equivalent, dot-zsh leaves it as
written and reports a warning instead of guessing.

## Verify, don't trust

A build is only useful if the result behaves like the sources. `dot-zsh verify`
starts a login shell from the bundle and one from the sources, waits for
deferred work to finish, then compares options, aliases, functions, widgets, key
bindings, keymaps, zstyles, named directories, modules, traps, and parameters.

![dot-zsh where and verify output](docs/assets/tools.png)

A difference exits non-zero and shows both values; `-v` prints full values and
diffs multi-line ones, and `--json` is machine-readable. Verification never
rebuilds or writes history, the bundle, or completion dumps.

## Documentation

The [reference](docs/reference.md) covers the CLI, the full `build.toml` schema,
build output and caches, compilation rules, runtime semantics, helpers,
zsh-autosuggestions support, verification, and escape hatches.

## Development

```sh
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

The test suite drives real zsh shells on a pty, so `zsh` must be on `PATH`.

## License

[MIT](LICENSE)