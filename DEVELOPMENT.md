# Developing Red Pen

You need rustup (`rust-toolchain.toml` names the toolchain), `just`, `uv`, and Xcode's command line tools.

| Recipe | Use |
| --- | --- |
| `just run` | Build a debug `Red Pen.app` and run it |
| `just run-as dark` | The same in a forced appearance |
| `just test` | Every test, with cargo-nextest if it's installed |
| `just inspect` | The app with the element inspector (⌥⌘I) |
| `just lint` | Licences and advisories of every dependency (cargo-deny), and spelling (typos) |
| `just review` | Accept or reject changed snapshots (cargo-insta) |
| `just check` | Formatting, clippy and every test |
| `just shot` | Save a frame without showing a window |
| `just ci` | The CI in `.ci.star`, on this machine |
| `just install-local` | A release build in `/Applications`, signed only for this Mac, swapped in only once it's copied |
| `just profile` | Record a Time Profiler trace of a release build with symbols, and open it in Instruments |
| `just icon` | Rebuild `packaging/AppIcon.icns` from `packaging/logo.png`, which is also the About box's logo |

## Settings

The Settings window (⌘,) keeps its choices in `~/Library/Application Support/tech.phin.redpen/settings.toml`, through
`Settings` in `crates/core`, which is where a new setting goes: a field with a default, so an old file still reads.
A file this version doesn't understand gives the defaults, and saving keeps keys it doesn't know. Captures use none.
The main window's place is kept beside them, in `state.toml`, and put back unless its display has gone.

## Languages

Text the app shows is written in English, through `t!("…")`, and that English is the key in
`crates/app/locales/app.toml`. To add a language, give each entry a translation (`fr = "Réglages"`); tests fail if an
entry is missing one the others have, or translates text the app no longer shows. The app picks the closest
language it has to the system's, and the kit's own buttons and dialogs follow it.

## The database

`crates/core/src/database.rs` keeps the app's data in SQLite, in `data.sqlite` beside the settings, and in memory for
captures. A change to the tables is a new step at the end of `MIGRATIONS`, never an edit to a released one: each
step runs once, recorded in SQLite's `user_version`, and an older app refuses a file a newer one has upgraded.

## Login and the menu bar

Open at login, in Settings, registers the app with SMAppService, which only works for a signed copy in Applications:
`just install-local` or a release, not `just run`. macOS may ask for approval in System Settings > Login Items.

The menu bar extra (`menu_bar.rs`) shows `packaging/menubar.png`, black on clear at 36 px, which macOS tints. Its
shortcut, `ctrl+alt+super+Space` unless `hotkey` in the settings file says otherwise, brings the app forward from
any app.

## Logs and crashes

The app logs with `tracing` to stderr and to `~/Library/Logs/tech.phin.redpen/`, a file a day for a week; Help > Show
Logs in Finder opens the folder. `REDPEN_LOG` says how much (`debug`, `redpen=trace`), as
`RUST_LOG` does. A panic writes `crash-<time>.log` there with the backtrace, and the next launch offers to show it.
`REDPEN_LOGS` puts both somewhere else.

`packaging/app.entitlements` holds what the app may do under the hardened runtime, for `just run` and a release alike;
it starts empty. Add a key there, and its usage string to `packaging/Info.plist`, when the app needs one.
## Links

`redpen://new` opens a window and `redpen://settings` the Settings, from a browser or
`open redpen://new`. `opened.rs` decides what each does. A web page can send these, so a link should only
ask for something harmless.

## CI

CI is [starci](https://git.phin.tech/sam/starci): the steps are in `.ci.star`, and `.forgejo/workflows/ci.yml` only
starts `starci run .` on the Mac registered with the `macos` label, which needs rustup and starci on its `PATH`. Steps
run bare, because GPUI needs macOS and Metal. Cargo's caches are kept on that Mac between runs. CI doesn't run
`just release-check`, since app-release is private and bare steps have no credentials.

## Releasing

[app-release](https://git.phin.tech/sam/app-release) does it, from what's in `release.toml`:

```sh
just doctor              # everything a release needs outside the repo
just ship patch --dry-run
just ship patch          # bump, commit, push, notarize, publish
```

The version is the first `version` in `Cargo.toml`, with the build number under `[workspace.metadata.release]`. Both
change only through `just bump` or `just ship`, and `crates/core` reads both (`version()`, for About). `cargo-app` has
no TestFlight or development builds, and builds only for the Mac it runs on. Releases build with `--locked`, so
`Cargo.lock` is committed.

app-release is pinned to a tag in `scripts/release/pyproject.toml`. Keep it on the newest one, as the other projects
are (`uv lock --upgrade-package app-release --project scripts/release` after changing it).
