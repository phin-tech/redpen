set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

# Run the app from a bundle, which is what gives it its Dock icon
[positional-arguments]
run *args:
    "$(scripts/bundle-macos.sh debug)" "$@"

# Run the app in a forced appearance: `just run-as dark`
run-as appearance:
    REDPEN_APPEARANCE={{appearance}} "$(scripts/bundle-macos.sh debug)"

# Run the app with the element inspector (⌥⌘I): layout, styles and the source of whatever you pick
inspect:
    CARGO_FEATURES=devtools "$(scripts/bundle-macos.sh debug)"

# Run all tests, with cargo-nextest if it's installed (each test in a process of its own, and faster)
test:
    if command -v cargo-nextest >/dev/null; then cargo nextest run --workspace; else cargo test --workspace; fi

# Accept or reject changed snapshots (`insta::assert_snapshot!`), with cargo-insta
review:
    cargo insta review

# Licences, advisories and sources of every dependency (cargo-deny), and spelling (typos), each if it's installed
lint:
    if command -v cargo-deny >/dev/null; then cargo deny check; else echo "cargo-deny isn't installed: brew install cargo-deny"; fi
    if command -v typos >/dev/null; then typos; else echo "typos isn't installed: brew install typos-cli"; fi

# Save a rendered frame to target/shots/<name>.png, without showing a window: `REDPEN_KEYS="j j d" just shot`.
# The settings are left alone; `REDPEN_SETTINGS=<file>` tries some, `REDPEN_WIDTH=600` a narrower window
shot name="app" appearance="light":
    @mkdir -p "${CARGO_TARGET_DIR:-target}/shots"
    REDPEN_APPEARANCE={{appearance}} REDPEN_SHOT="$(cd "${CARGO_TARGET_DIR:-target}/shots" && pwd)/{{name}}.png" \
        cargo run -p redpen --features screenshot

# Record a clip without showing a window: every step of `REDPEN_KEYS` is saved as frames in target/recordings/<name>
# (30 a second, with an events.json of what was done on which frame), for a video editor to draw a pointer over
record name="clip" appearance="dark":
    @mkdir -p "${CARGO_TARGET_DIR:-target}/recordings"
    rm -rf "${CARGO_TARGET_DIR:-target}/recordings/{{name}}"
    REDPEN_APPEARANCE={{appearance}} REDPEN_RECORD="$(cd "${CARGO_TARGET_DIR:-target}/recordings" && pwd)/{{name}}" \
        cargo run -p redpen --features screenshot

# Run with made-up pull requests and a database in memory, never fetching or touching your own
sample:
    REDPEN_SAMPLE=1 cargo run -p redpen

# Build Red Pen.app and put it in /Applications, signed only for this Mac
install-local:
    scripts/install-local.sh

# Remove the copy in /Applications
uninstall-local:
    rm -rf "/Applications/Red Pen.app"

# Record a Time Profiler trace of a release build with symbols, to target/profile.trace, and open it in Instruments
profile:
    rm -rf "${CARGO_TARGET_DIR:-target}/profile.trace"
    xcrun xctrace record --template 'Time Profiler' --output "${CARGO_TARGET_DIR:-target}/profile.trace" \
        --launch -- "$(scripts/bundle-macos.sh profiling)"
    open "${CARGO_TARGET_DIR:-target}/profile.trace"

# Rebuild packaging/AppIcon.icns from packaging/logo.png
icon:
    uv run --quiet --with pillow packaging/make_icon.py

fmt:
    cargo fmt --all

# Formatting, clippy (with the screenshot feature too, which nothing else compiles) and every test
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy -p redpen --all-targets --features screenshot -- -D warnings
    cargo test --workspace

# Test the browser extension (extensions/browser), and zip it to target/extension for the browsers' stores
extension:
    node --test extensions/browser/test/pull.test.js
    @mkdir -p "${CARGO_TARGET_DIR:-target}/extension"
    out="$(cd "${CARGO_TARGET_DIR:-target}/extension" && pwd)/open-in-redpen.zip"; rm -f "$out"; \
        cd extensions/browser && zip -qr "$out" manifest.json pull.js content.js content.css icons && echo "$out"

# Run the CI in .ci.star on this machine, against what's committed (needs starci)
ci:
    starci run . --bare

# Remove build output. The installed copy stays
clean:
    cargo clean

# The release recipes: app-release, in release.just, which gpui-template keeps up to date
import 'release.just'
