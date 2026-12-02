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
| `just ci-compile` | Write `.ci.star` out as `.github/workflows/ci.yml`; run it after editing `.ci.star` |
| `just install-local` | A release build in `/Applications`, signed only for this Mac, swapped in only once it's copied |
| `just profile` | Record a Time Profiler trace of a release build with symbols, and open it in Instruments |
| `just icon` | Rebuild `packaging/AppIcon.icns` from `packaging/logo.png`, which is also the About box's logo |

## Settings

The Settings window (⌘,) keeps its choices in `~/.config/redpen/settings.toml` (`$XDG_CONFIG_HOME/redpen` if that's
set), through `Settings` in `crates/core`, which is where a new setting goes: a field with a default, so an old file
still reads. The database, `data.sqlite`, is in the same folder. Versions up to 0.3.1 kept these in
`~/Library/Application Support/tech.phin.redpen/`, and the first launch since moves them over.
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

CI is [starci](https://github.com/phin-tech/starci): the steps are in `.ci.star`, and `just ci-compile` writes them
out as `.github/workflows/ci.yml`, a job per step on a GitHub-hosted Mac (`macos-latest`). Edit `.ci.star`, never the
workflow, and compile again. Steps run bare, because GPUI needs macOS and Metal; Cargo's caches are kept in the Actions
cache. CI doesn't run `just release-check`, since app-release is private. starci installs with
`go install ./cmd/starci` in a clone of it.

## The browser extension

`extensions/browser` is Open in Red Pen, for Chrome, Brave and Firefox (its README says what it does). CI tests and
lints it in `.ci.star`. `.github/workflows/extension.yml` publishes it to both stores when a tag
`extension-v<version>` is pushed, the version being `manifest.json`'s, which has to go up each time:

```sh
# bump "version" in extensions/browser/manifest.json, commit, then
git tag extension-v0.1.1 && git push origin extension-v0.1.1
```

The tag also makes a GitHub release with the zip. Every push to main that changes the extension builds it too, and
keeps it on the run's page (Actions › Browser extension › Artifacts) as `open-in-redpen-<version>`, to download, unzip
and try with Load unpacked before a release; `gh run download -R phin-tech/redpen -n open-in-redpen-0.1.0` fetches it.

It's a workflow of its own, not a step in `.ci.star`, so that only a tag can publish. Its keys are repository secrets
on GitHub (Settings › Secrets and variables › Actions, or `gh secret set`). A store whose secrets aren't set is
skipped.

| Secret | Where it comes from |
|---|---|
| `CWS_EXTENSION_ID` | The item's ID on the Chrome Web Store dashboard, after uploading the first zip by hand |
| `CWS_CLIENT_ID`, `CWS_CLIENT_SECRET` | An OAuth client (Desktop app) in a Google Cloud project with the Chrome Web Store API turned on |
| `CWS_REFRESH_TOKEN` | That client's refresh token, with the `https://www.googleapis.com/auth/chromewebstore` scope |
| `AMO_JWT_ISSUER`, `AMO_JWT_SECRET` | addons.mozilla.org › Tools › Manage API Keys |

The Chrome Web Store needs a developer account ($5, once), and its first version, listing and privacy answers made on
the dashboard by hand. After that the workflow uploads and publishes each new version. addons.mozilla.org takes the
first version from the workflow too, with `extensions/browser/amo-metadata.json`; it's listed, and reviewed before
anyone can install it.

## Releasing

[app-release](https://github.com/phin-tech/app-release) does it, from what's in `release.toml`:

```sh
just doctor              # everything a release needs outside the repo
just ship patch --dry-run
just ship patch          # bump, commit, push, notarize, publish
```

The version is the first `version` in `Cargo.toml`, with the build number under `[workspace.metadata.release]`. Both
change only through `just bump` or `just ship`, and `crates/core` reads both (`version()`, for About). `cargo-app` has
no TestFlight or development builds, and builds only for the Mac it runs on. Releases build with `--locked`, so
`Cargo.lock` is committed.

### Updates

The release puts Sparkle.framework in the app and points `SUFeedURL` at the appcast beside the zips
(`https://apps.phin.tech/<key>/appcast.xml`);
`crates/app/src/update.rs` loads it at launch, so `just run` and `just install-local` have no updates. Each entry is
signed with `sparkle_private_key` from the 1Password item, and the app trusts only `SUPublicEDKey` in
`packaging/Info.plist`. A beta (`just ship beta`) goes in the appcast's `beta` channel, which only copies with Get
beta versions on in Settings take; a beta starts with it on. Sparkle can't sign in, so the app can't have an `allow` list on the download
page.

app-release is pinned to a tag in `scripts/release/pyproject.toml`. Keep it on the newest one, as the other projects
are (`uv lock --upgrade-package app-release --project scripts/release` after changing it): a release
redraws the whole download page with the app-release it runs, so an old one puts an old page back for every app.

## The download page

A release puts the zip on [apps.phin.tech](https://apps.phin.tech), with `latest.zip` beside it, and redraws the page.
`[downloads]` in `release.toml` sets what it says: `description`, `category` (a shelf other than Mac apps), `allow`
(only these people, after signing in) and `pin` (Staff Pick, first on its shelf). `just release-tool page` redraws the
page without a release.

The page is drawn as a 1990s software shop, and Red Pen is also on the shelves of the
[Phin Tech Store](https://github.com/phin-tech/phin-tech-store) app, which reads the same catalog. Both show it as a
boxed package with a magazine ad; until it has an ad of its own, the box is plain and the ad is its description. To give
it one, in the phin-tech-store repo, using its key in the page's
[apps.json](https://apps.phin.tech/apps.json) (the app's name without spaces, the folder its zips are in):

1. Add its copy to `content/ads.json` under that key: a layout (`classic`, `photo`, `columns`, `product`), a box
   colour, a headline, sections, a tagline and fine print, and a `title` to show a name other than the key.
2. Add `<key>-box` (3:4) and `<key>-hero` prompts to `art/prompts.json` and run `tools/genart.py <key>-box <key>-hero`,
   or put your own JPEGs in `content/art/`.
3. `just publish-content`. The Phin Tech Store shows it the next time it opens; the page at the next release of any
   app, or now with `just release-tool page`.
