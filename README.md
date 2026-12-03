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

### 1. Load the bundle

At the top of `~/.zshrc`:

```zsh
# dot-zsh: omit
if [[ -z $DOT_ZSH_SKIP && -r ~/.cache/dot-zsh/zshrc.zsh ]]; then
  source ~/.cache/dot-zsh/zshrc.zsh
  return
fi
```

Optional: to use the [helpers](docs/reference.md#helpers) dot-zsh ships, source them right after:

```zsh
source ~/.local/share/dot-zsh/helpers.zsh
```

### 2. Build

```sh
dot-zsh
```

Open a new terminal. After editing your config, run `dot-zsh` again;

### 3. Configure

Optional: dot-zsh reads `~/.config/dot-zsh/config.toml` when it exists; see [Configuration](#configuration).

## Tip

I recommend wrapping `exec zsh` with `dot-zsh` in your zsh config, so that you can use your shell in the way you're used to without noticing the presence of dot-zsh at all. 

## Configuration

A config file is optional, and can be configured in `~/.config/dot-zsh/config.toml`. E.g like:

```toml
output = "~/.cache/dot-zsh"
ambient = ["HOME", "USER", "HOMEBREW_PREFIX"]

[[target]]
name = "zshrc"
source = "~/.config/zsh/zshrc.zsh"
env = ["~/.config/zsh/env.zsh"]
profile = "~/.config/zsh/zprofile.zsh"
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
files = ["~/.config/zsh/completions.zsh"]

[verify]
ignore = ["ATUIN_SESSION"]
env = ["WEZTERM_*"]
```

A full schema, defaults, and runtime rules can be found in the [config reference](docs/reference.md#configuration).

## License

[MIT](LICENSE)