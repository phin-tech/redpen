import 'release.just'

# Build Rust FFI + XcodeGen + Release app locally
build:
    scripts/build

# Run lints, Rust tests, build, and all hidden UI drives
check:
    scripts/check
