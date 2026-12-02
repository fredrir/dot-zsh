<div align="center">

# dot-zsh

**A fast and modern zsh optimizer / bundler**

[Install](#install) -- [Quick start](#quick-start)  --  [How it works](#how-it-works)   --  [Reference](docs/reference.md)

[![MIT license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.97+](https://img.shields.io/badge/rust-1.97%2B-orange.svg)](https://rustup.rs)
[![macOS and Linux](https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey.svg)](#install)

</div>

dot-zsh is a blazingly fast Zsh optimizer written Rust, providing significantly faster startup, completions and execution with no noticeable difference in how your shell works.

dot-zsh works by compiling your zsh configuration into one optimized bundle. The bundle is then what is read and executed by your shell, while your own configuration is not read by the shell directly, and is only read by the bundler. Therefore dot-zsh provides the most significant improvements to shells that have large amount of configs and plugins.

The main goal of dot-zsh is to provide zsh optimizations in the background **without any noticeable difference** to your normal shell.

For my own shell dot-zsh gives me roughly **3.5x** faster time to the first prompt compared to without.

<div align="center">

![dot-zsh building, tracing, and verifying a zsh bundle](docs/assets/demo.gif)

<sub>42 ms → 18 ms to first prompt on the demo config (median of 35 runs,
macOS on Apple silicon). <a href="docs/assets/demo.mp4">MP4 video</a></sub>

</div>

## Install

```sh
cargo install --locked --git https://github.com/fredrir/dot-zsh
```

Optionally completions optimizations:

```sh
mkdir -p ~/.zfunc
dot-zsh --completions zsh > ~/.zfunc/_dot-zsh
```

## Quick start

### 1. Move your zshrc into the repo

```sh
mkdir -p ~/.config/zsh
mv ~/.zshrc ~/.config/zsh/zshrc.zsh
ln -s ~/.config/zsh/zshrc.zsh ~/.zshrc
```

### 2. Add a build file

`~/.config/zsh/build.toml`:

```toml
output = ".cache/zsh/build"

[[target]]
name = "zshrc"
source = "config/zsh/zshrc.zsh"
```

### 3. Load the bundle

At the top of `~/.config/zsh/zshrc.zsh`:

```zsh
# dot-zsh: omit
if [[ -z $DOT_ZSH_SKIP && -r ${DOTFILES:-$HOME/dotfiles}/.cache/zsh/build/zshrc.zsh ]]; then
  source "${DOTFILES:-$HOME/dotfiles}/.cache/zsh/build/zshrc.zsh"
  return
fi
```

### 4. Build

```sh
dot-zsh
```

Open a new terminal. After editing your config, run `dot-zsh` again;

## Tip

I recommend wrapping `exec zsh` with `dot-zsh` in your zsh config, so that you can use your shell in the way you're used to without noticing the presence of dot-zsh at all. 

## Configuration

Minimal config file example, `config/zsh/build.toml`:

```toml
output = ".cache/zsh/build"

[[target]]
name = "zshrc"
source = "config/zsh/zshrc.zsh"
```

Larger config file example, `config/zsh/build.toml`:
```toml
output = ".cache/zsh/build"
ambient = ["HOME", "USER", "HOMEBREW_PREFIX"]

[[target]]
name = "zshrc"
source = "config/zsh/zshrc.zsh"
env = ["config/zsh/env.zsh"]         
profile = "config/zsh/zprofile.zsh"  
system = true                        

[fold]
commands = [
  "brew --prefix",
  "brew shellenv zsh",
  "fzf --zsh",
  "zoxide init zsh",
]

[defer]
compinit = true
plugins = ["git", "docker", "kubectl"]
files = ["config/zsh/completions.zsh"]
```

A full schema, defaults, and runtime rules can be found in the [config reference](docs/reference.md#configuration).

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

## Verification

A build is only useful if the result behaves like the sources. `dot-zsh verify`
starts a login shell from the bundle and one from the sources, waits for
deferred work to finish, then compares options, aliases, functions, widgets, key
bindings, keymaps, zstyles, named directories, modules, traps, and parameters.

![dot-zsh where and verify output](docs/assets/tools.png)

## License

[MIT](LICENSE)