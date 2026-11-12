// What a GitHub page's address says about the pull request it shows, and the Red Pen link that opens it.
// Kept apart from content.js, with nothing of the page in it, so `node --test` can check it.

/** The pull request's own address, without `/files`, `?…` or `#…`, or null when the page isn't one. */
function pullAddress(href) {
  let url;
  try {
    url = new URL(href);
  } catch {
    return null;
  }
  if (url.hostname !== "github.com") return null;
  const match = url.pathname.match(/^\/([\w.-]+)\/([\w.-]+)\/pull\/([1-9]\d*)(?:\/|$)/);
  if (!match) return null;
  const [, owner, name, number] = match;
  return `https://github.com/${owner}/${name}/pull/${number}`;
}

/** The link Red Pen opens the pull request at `address` with: `redpen:pull/` and the address, escaped. */
function redpenLink(address) {
  return `redpen:pull/${encodeURIComponent(address)}`;
}

if (typeof module !== "undefined") module.exports = { pullAddress, redpenLink };
