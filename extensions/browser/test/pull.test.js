const test = require("node:test");
const assert = require("node:assert/strict");
const { pullAddress, redpenLink } = require("../pull.js");

test("a pull request page names its pull request, whichever tab is showing", () => {
  const want = "https://github.com/phin-tech/redpen/pull/12";
  assert.equal(pullAddress("https://github.com/phin-tech/redpen/pull/12"), want);
  assert.equal(pullAddress("https://github.com/phin-tech/redpen/pull/12/files?w=1"), want);
  assert.equal(pullAddress("https://github.com/phin-tech/redpen/pull/12#discussion_r1"), want);
  assert.equal(pullAddress("https://github.com/phin-tech/redpen/pull/12/commits/abc123"), want);
});

test("pages that aren't a pull request get no button", () => {
  assert.equal(pullAddress("https://github.com/phin-tech/redpen"), null);
  assert.equal(pullAddress("https://github.com/phin-tech/redpen/pulls"), null);
  assert.equal(pullAddress("https://github.com/phin-tech/redpen/issues/12"), null);
  assert.equal(pullAddress("https://github.com/phin-tech/redpen/pull/0"), null);
  assert.equal(pullAddress("https://gist.github.com/phin-tech/redpen/pull/12"), null);
  assert.equal(pullAddress("not an address"), null);
});

test("the link carries the address escaped, as Red Pen reads its links", () => {
  assert.equal(
    redpenLink("https://github.com/phin-tech/redpen/pull/12"),
    "redpen:pull/https%3A%2F%2Fgithub.com%2Fphin-tech%2Fredpen%2Fpull%2F12",
  );
});
