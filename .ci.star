# Red Pen's CI, for starci (https://git.phin.tech/sam/starci).
#
#   just ci          run it here, against what is committed
#   just ci-compile  write it out as .github/workflows/ci.yml, which GitHub runs on a GitHub-hosted Mac
#
# Every step is bare, on a Mac: GPUI needs macOS and Metal, so there's no image to run it in. A bare step gets a HOME of
# its own and none of the machine's environment, so Cargo and rustup are pointed at caches kept between runs, and
# rustup installs what rust-toolchain.toml names. The machine only has to provide rustup on its PATH. The steps name no
# machine (`on`), since a compiled step that does asks for a self-hosted runner; `just ci-compile` picks the Mac.

CACHES = {
    "rustup": "RUSTUP_HOME",
    "cargo": "CARGO_HOME",
    "redpen-target": "CARGO_TARGET_DIR",
}

# Typecase is a private repository that Cargo.toml fetches over SSH, which a bare step, with no agent or keys, can't do.
# Compiled for GitHub, `${{ … }}` is filled in with a token that can read it, and git is told to fetch it over HTTPS
# with that. Where the token is empty, as it is under `just ci`, the command leaves git alone.
FETCH_TYPECASE = {
    "TYPECASE_TOKEN": "${{ secrets.TYPECASE_TOKEN }}",
    "CARGO_NET_GIT_FETCH_WITH_CLI": "true",
}

def with_typecase(command):
    return " ".join([
        'case "$TYPECASE_TOKEN" in ""|*"{{"*) ;; *)',
        "export GIT_CONFIG_COUNT=1",
        'GIT_CONFIG_KEY_0="url.https://x-access-token:$TYPECASE_TOKEN@github.com/phin-tech/.insteadOf"',
        "GIT_CONFIG_VALUE_0=ssh://git@github.com/phin-tech/ ;;",
        "esac;",
        command,
    ])

def cargo(name, command, needs = []):
    return step(name, run = with_typecase(command), caches = CACHES, env = FETCH_TYPECASE, needs = needs)

def ci(ctx):
    fmt = cargo("fmt", "cargo fmt --all --check")
    clippy = cargo("clippy", "cargo clippy --workspace --all-targets --locked -- -D warnings", needs = [fmt])
    shots = cargo("clippy with screenshots", "cargo clippy -p redpen --all-targets --locked --features screenshot -- -D warnings", needs = [fmt])
    test = cargo("test", "cargo test --workspace --locked", needs = [fmt])
    # The Mac has to have cargo-deny and typos on its PATH for this to check anything; without, it says so and passes.
    lint = cargo("lint", " && ".join([
        "if command -v cargo-deny >/dev/null; then cargo deny check; else echo no cargo-deny here; fi",
        "if command -v typos >/dev/null; then typos; else echo no typos here; fi",
    ]), needs = [fmt])
    # The browser extension: its tests, and Mozilla's linter, which catches what addons.mozilla.org would refuse. It
    # needs Node on the Mac's PATH; without, it says so and passes. Publishing it is .github/workflows/extension.yml,
    # which only a tag starts.
    extension = step("extension", run = " && ".join([
        "if ! command -v node >/dev/null; then echo no node here; exit 0; fi",
        "node --test extensions/browser/test/pull.test.js",
        "npx --yes web-ext@8.3.0 lint --source-dir extensions/browser --ignore-files test README.md amo-metadata.json --self-hosted=false",
    ]))
    return [fmt, clippy, shots, test, lint, extension]
