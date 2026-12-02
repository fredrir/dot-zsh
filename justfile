set shell := ["bash", "-uc"]
set default-list

# Formatting, clippy, tests, zsh syntax, shell and toml lint, unused deps, docs
[group('verify')]
check:
    cargo fmt --check
    cargo clippy --all-targets --locked -- -D warnings
    cargo nextest run --locked
    for file in assets/*.zsh tests/fixtures/*.zsh; do zsh -n "$file" || exit 1; done
    shucked check --no-cache assets tests/fixtures
    RUST_LOG=warn taplo lint *.toml .config/*.toml
    cargo shear --deny-warnings --locked
    dotfmt --lang toml --check *.toml .config/*.toml
    dotfmt --lang md --check README.md docs/reference.md

# Rust, toml and markdown formatting
[group('verify')]
fmt:
    cargo fmt
    dotfmt --lang toml --fix *.toml .config/*.toml
    dotfmt --lang md --fix README.md docs/reference.md

# Clippy on all targets (--fix --allow-dirty)
[group('verify')]
lint *args="":
    cargo clippy --all-targets {{ args }} -- -D warnings

# Test suite (FILTER, nextest options)
[group('verify')]
test *args="":
    cargo nextest run {{ args }}

# Known vulnerabilities in dependencies
[group('verify')]
audit:
    cargo audit

# Login shell startup with the bundle vs DOT_ZSH_SKIP=1 (hyperfine options)
[group('perf')]
bench runs="35" *args="":
    hyperfine --warmup 3 --runs {{ runs }} {{ args }} -n bundle 'zsh -lic "exit 0"' -n sources 'env DOT_ZSH_SKIP=1 zsh -lic "exit 0"'
