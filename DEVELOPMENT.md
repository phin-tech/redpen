# Developing Red Pen

You need Xcode, rustup (`rust-toolchain.toml` names the toolchain), `just`, `uv`, XcodeGen, and checkouts of
[dottie](https://github.com/phin-tech/dottie) and [typecase](https://github.com/phin-tech/typecase) beside this one.

| Run | For |
| --- | --- |
| `scripts/run` | Build and run on a copy of your data, in `.data/`; `--fresh` copies it again |
| `just build` | Build the app, and print where its binary is |
| `just check` | Every lint and test, a build, and every scripted run, hidden, in light and dark |
| `just lint` | Licences and advisories of every dependency (cargo-deny), and spelling (typos) |
| `just extension` | Test the browser extension and zip it |
| `just ci` | The CI in `.ci.star`, on this machine |
| `just icon` | Rebuild `Resources/AppIcon.icns` from `packaging/logo.png` |

How the code is laid out, and what Done means, are in [AGENTS.md](AGENTS.md).

## CI

CI is [starci](https://github.com/phin-tech/starci): the steps are in `.ci.star`, and `just ci-compile` writes them
out as `.github/workflows/ci.yml`, a job per step on a GitHub-hosted Mac (`macos-latest`). Edit `.ci.star`, never the
workflow, and compile again. It covers the engine, `ffi/` and the browser extension; the app's build and its scripted
runs are `just check`'s, on a Mac with the checkouts and data they need. starci installs with `go install ./cmd/starci`
in a clone of it.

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

The app's version and build number are in `project.yml`, and change only through `just bump` or `just ship`. Sparkle
offers a build only over a lower-numbered one. The tags up to `v0.11.9` (build 51) are the old app's.

app-release is pinned to a tag in `scripts/release/pyproject.toml`. Keep it on the newest one, as the other projects
are (`uv lock --upgrade-package app-release --project scripts/release` after changing it): a release redraws the whole
download page with the app-release it runs, so an old one puts an old page back for every app.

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
