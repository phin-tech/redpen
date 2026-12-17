import { test } from "node:test";
import assert from "node:assert/strict";
import { listener, label, url, update, age, SAME_WAIT_MS } from "./model.js";

const file = (subject, expires) => JSON.stringify({ subject, agent: "Agent", pid: 1, started_at: 0, expires_at: expires });

test("an expired or broken listener is nobody waiting", () => {
  assert.equal(listener(file("plan:a", 1), 5000), null);
  assert.equal(listener("{", 0), null);
  assert.equal(listener(file("plan:a", 9), 5000).subject, "plan:a");
});

test("subjects are named and linked", () => {
  assert.equal(label("local:/src/app#feat/x"), "app · feat/x");
  assert.equal(url("local:/src/my app#main"), "redpen:local/%2Fsrc%2Fmy%20app");
  assert.equal(url("plan:big-plan"), "redpen:plan/big-plan");
  assert.equal(age(0, 61000), "1m");
});

test("a wait is announced once, across the gap between two calls", () => {
  const l = [{ subject: "plan:a", agent: "Agent" }];
  const first = update({}, l, 0);
  assert.equal(first.fresh.length, 1);
  const gap = update(first.seen, [], 100000);
  const back = update(gap.seen, l, 101000);
  assert.equal(back.fresh.length, 0);
  assert.equal(back.waiting[0].since, 0);
  const later = update(back.seen, l, 101000 + SAME_WAIT_MS);
  assert.equal(later.fresh.length, 1);
});

test("a patch gives each row its numbers, and notes find their row", async () => {
  const { parse, notesAt, folderOf } = await import("./model.js");
  const [a, b] = parse("diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,3 @@\n a\n-b\n+c\n+d\ndiff --git a/y b/y\nBinary files differ\n");
  assert.deepEqual(a.rows.map((r) => [r.kind, r.old, r.now]), [["hunk", null, null], ["ctx", 1, 1], ["del", 2, null], ["add", null, 2], ["add", null, 3]]);
  assert.equal(b.path, "y");
  assert.equal(notesAt([{ path: "x.rs", line: 2, oldSide: true }], "x.rs", a.rows[2]).length, 1);
  assert.equal(notesAt([{ path: "x.rs", line: 2, oldSide: true }], "x.rs", a.rows[3]).length, 0);
  assert.equal(folderOf("local:/a/b#c"), "/a/b");
});
