# Red Pen's CI, for starci (https://git.phin.tech/sam/starci).
#
#   just ci        run it here, against what is committed
#
# Every step is bare, on a Mac: GPUI needs macOS and Metal, so there's no image to run it in. A bare step gets a HOME of
# its own and none of the machine's environment, so Cargo and rustup are pointed at caches kept between runs, and
# rustup installs what rust-toolchain.toml names. The machine only has to provide rustup on its PATH.

CACHES = {
    "rustup": "RUSTUP_HOME",
    "cargo": "CARGO_HOME",
    "redpen-target": "CARGO_TARGET_DIR",
}
MAC = {"os": "darwin"}

def cargo(name, command, needs = []):
    return step(name, run = command, caches = CACHES, on = MAC, needs = needs)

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
    # needs Node on the Mac's PATH; without, it says so and passes. Publishing it is .forgejo/workflows/extension.yml,
    # since starci can't hand a step the stores' keys.
    extension = step("extension", run = " && ".join([
        "if ! command -v node >/dev/null; then echo no node here; exit 0; fi",
        "node --test extensions/browser/test/pull.test.js",
        "npx --yes web-ext@8.3.0 lint --source-dir extensions/browser --ignore-files test README.md amo-metadata.json --self-hosted=false",
    ]), on = MAC)
    return [fmt, clippy, shots, test, lint, extension]
