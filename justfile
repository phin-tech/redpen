set shell := ["bash", "-euo", "pipefail", "-c"]

import 'release.just'

# Build Rust FFI + XcodeGen + Release app locally
build:
    scripts/build

# Run every lint and test, a build, and all hidden UI drives
check:
    scripts/check

# Licences, advisories and sources of every dependency (cargo-deny), and spelling (typos), each if it's installed
lint:
    if command -v cargo-deny >/dev/null; then cargo deny check; else echo "cargo-deny isn't installed: brew install cargo-deny"; fi
    if command -v typos >/dev/null; then typos; else echo "typos isn't installed: brew install typos-cli"; fi

# Rebuild Resources/AppIcon.icns from packaging/logo.png
icon:
    uv run --quiet --with pillow packaging/make_icon.py

# Test the browser extension (extensions/browser), and zip it to target/extension for the browsers' stores
extension:
    node --test extensions/browser/test/pull.test.js
    @mkdir -p "${CARGO_TARGET_DIR:-target}/extension"
    out="$(cd "${CARGO_TARGET_DIR:-target}/extension" && pwd)/open-in-redpen.zip"; rm -f "$out"; \
        cd extensions/browser && zip -qr "$out" manifest.json pull.js content.js content.css icons && echo "$out"

# Run the CI in .ci.star on this machine, against what's committed (needs starci)
ci:
    starci run . --bare

# Write .ci.star out as the GitHub workflow, for a GitHub-hosted Mac. Run it after editing .ci.star (needs starci)
ci-compile:
    starci compile --runs-on macos-latest > .github/workflows/ci.yml
