# Open in Red Pen

A browser extension that puts an **Open in Red Pen** button on GitHub pull requests, beside Edit and Code in the
header. It's a link, `redpen:pull/` followed by the pull request's address, escaped:

    redpen:pull/https%3A%2F%2Fgithub.com%2Fphin-tech%2Fredpen%2Fpull%2F12

Red Pen registers the `redpen:` scheme (`packaging/Info.plist`) and opens the link in `crates/app/src/opened.rs`. The
first click makes the browser ask whether to open Red Pen. Tick "always" there and it won't ask again.

One Manifest V3 extension works in Chrome, Brave and other Chromium browsers, and Firefox 128 or later. Chrome warns
about `browser_specific_settings`, which only Firefox reads; the warning is harmless.

## Trying it

- **Chrome or Brave:** open `chrome://extensions` (`brave://extensions`), turn on Developer mode, choose Load
  unpacked and pick this folder.
- **Firefox:** open `about:debugging#/runtime/this-firefox`, choose Load Temporary Add-on… and pick `manifest.json`.
  It lasts until Firefox quits; to keep it, it has to be signed through addons.mozilla.org.

`just extension` runs the tests and zips the extension to `target/extension/open-in-redpen.zip`, which both the
Chrome Web Store and addons.mozilla.org take.

## Safari

Safari runs web extensions only from inside a signed Mac app. `xcrun safari-web-extension-converter extensions/browser`
makes the Xcode project for one from these same files. It isn't done yet, since it would have to ship inside Red
Pen.app, and the release tool bundles the one binary.

## How it works

`pull.js` reads the page's address and makes the link. `content.js` adds the button and puts it back whenever it goes
missing, since GitHub moves between pages without loading them and redraws its header. If none of the header's known
names is on the page, the button floats in the bottom-right corner instead.
