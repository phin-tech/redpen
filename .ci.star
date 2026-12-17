# Red Pen's CI, for starci (https://github.com/phin-tech/starci).
#
#   just ci          run it here, against what is committed
#   just ci-compile  write it out as .github/workflows/ci.yml, which GitHub runs on a GitHub-hosted Mac
#
# It covers the engine (`crates/`) and the app's Rust (`ffi/`). The browser extension's checks need no Mac, so they're in
# .github/workflows/extension.yml. The app itself is checked on a Mac with `just check`: its build reads checkouts beside
# this one, and its drives a copy of real data.
#
# Every step is bare, on a Mac: the engine reads the keychain, so there's no image to run it in. A bare step gets a HOME of
# its own and none of the machine's environment, so Cargo and rustup are pointed at caches kept between runs, and
# rustup installs what rust-toolchain.toml names. The machine only has to provide rustup on its PATH. The steps name no
# machine (`on`), since a compiled step that does asks for a self-hosted runner; `just ci-compile` picks the Mac.

CACHES = {
    "rustup": "RUSTUP_HOME",
    "cargo": "CARGO_HOME",
    "redpen-target": "CARGO_TARGET_DIR",
}

def cargo(name, command, needs = []):
    return step(name, run = command, caches = CACHES, needs = needs)

def ci(ctx):
    # The Macs cost ten times Linux's minutes, so CI runs for main, pull requests and by hand, not again for a tag (an
    # extension release, which builds in its own workflow) or for a branch's pushes, which its pull request covers.
    if ctx.event == "tag" or (ctx.event == "push" and ctx.ref != "main"):
        return []
    fmt = cargo("fmt", "cargo fmt --all --check")
    clippy = cargo("clippy", "cargo clippy --workspace --all-targets --locked -- -D warnings", needs = [fmt])
    ffi = cargo("ffi", "cd ffi && cargo fmt --check && cargo clippy --all-targets --locked -- -D warnings && cargo test --locked", needs = [fmt])
    test = cargo("test", "cargo test --workspace --locked", needs = [fmt])
    # Homebrew brings the tools where they're missing, as on GitHub's Macs, so this always checks.
    lint = cargo("lint", " && ".join([
        "{ command -v cargo-deny >/dev/null || brew install --quiet cargo-deny; }",
        "{ command -v typos >/dev/null || brew install --quiet typos-cli; }",
        "cargo deny check",
        "typos",
    ]), needs = [fmt])
    return [fmt, clippy, ffi, test, lint]
