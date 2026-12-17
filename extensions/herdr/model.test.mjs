import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { listener, label, url, update, age, agentAt, chosen, clonesOf, fixing, fixTab, fixTask, following, localAgents, pullLink, pullReviewScript, pullReviewTab, pulls, queueScript, reviewingPull, supported, supportTab, SAME_WAIT_MS } from "./model.js";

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

test("an agent that reports no status is listed, once, and only on this computer", () => {
  const program = (name, agent, key = name) => ({ name, agent, key });
  const known = [{ key: "claude" }];
  const spaces = [
    { id: "s1", name: "app", machine: null, tabs: [{ id: "t1" }] },
    { id: "mini/s1", name: "far", machine: "mini", tabs: [{ id: "mini/t1" }] },
  ];
  const agents = [
    { address: "a1", pane: "p1", space: "s1", space_name: "app", program: program("Codex", true), status: "idle" },
    { address: "mini/a", pane: "mini/p1", space: "mini/s1", space_name: "far", program: program("Pi", true), status: "done" },
  ];
  const panes = [
    { pane: "p1", terminal: "a1", tab: "t1", program: program("Codex", true) },
    { pane: "p2", terminal: "a2", tab: "t1", program: program("Claude Code", false, "claude") },
    { pane: "p3", terminal: "a3", tab: "t1", program: program("fish", false) },
    { pane: "p4", terminal: null, mod: "redpen", tab: "t1" },
    { pane: "mini/p2", terminal: "mini/b", tab: "mini/t1", program: program("Claude Code", true) },
  ];
  assert.deepEqual(localAgents(agents, panes, spaces, known).map((a) => [a.name, a.status]), [
    ["app · Codex", "idle"], ["app · Claude Code", null]]);
});

test("a review is supported by an agent waiting on it, or at work in its tab", () => {
  const spaces = [{ tabs: [{ id: "t1", name: supportTab("/src/app") }, { id: "t2", name: "2" }] }];
  const pane = (tab, cwd, agent) => ({ tab, cwd, program: { agent: false, key: agent ? "claude" : "fish" } });
  const has = (waiting, panes) => supported("/src/app", waiting, spaces, panes, [{ key: "claude" }]);
  assert.equal(has([{ subject: "local:/src/app#main" }], []), true);
  assert.equal(has([{ subject: "local:/src/other#main" }, { subject: "plan:app" }], []), false);
  assert.equal(has([], [pane("t1", "/src/app", true)]), true);
  assert.equal(has([], [pane("t1", "/src/app", false)]), false, "its agent has ended");
  assert.equal(has([], [pane("t2", "/src/app", true)]), false, "an agent doing something else there");
});

test("reviews run with the agent chosen while it's installed, else the one started most", () => {
  const known = [{ key: "a", installed: false }, { key: "b", installed: true }, { key: "c", installed: true }];
  assert.equal(chosen(known, null).key, "b");
  assert.equal(chosen(known, "c").key, "c");
  assert.equal(chosen(known, "a").key, "b");
  assert.equal(following(known, "b").key, "c");
  assert.equal(following(known, "c").key, "b");
  assert.equal(chosen([], null), null);
});

test("pull requests are read from what redpen prints, whatever their titles hold", () => {
  const read = pulls(`## Picked (0)

## Review Queue (2)
- a/b#2 Fix — the (odd) title — from ana (https://github.com/a/b/pull/2)
- c/d#3 Plain — from bo · 2 of 2 in a stack, on #1 (https://git.example.com/c/d/pulls/3) [needs review] — since last looked: new
`);
  assert.deepEqual(read.map((s) => [s.title, s.pulls.length]), [["Review Queue", 2]]);
  assert.deepEqual(read[0].pulls[0],
    { name: "a/b#2", title: "Fix — the (odd) title", reason: "from ana", url: "https://github.com/a/b/pull/2", changed: false });
  assert.equal(read[0].pulls[1].reason, "from bo · 2 of 2 in a stack, on #1");
  assert.equal(read[0].pulls[1].changed, true);
  assert.equal(pullLink("https://github.com/a/b/pull/2"), "redpen:pull/https%3A%2F%2Fgithub.com%2Fa%2Fb%2Fpull%2F2");
});

test("a repository's clones are found by their remotes, however the address is written", () => {
  const clones = clonesOf(["/s/app.copy/.git/config\t\turl = git@github.com:Acme/App.git",
    "/s/app/.git/config\t\turl = https://github.com/acme/app", "/s/up/.git/config\t\turl = ssh://git@host:22/acme/api.git/", ""].join("\n"));
  assert.deepEqual(clones, { "acme/app": ["/s/app", "/s/app.copy"], "acme/api": ["/s/up"] });
});

test("the agent on a pull request is found again, and told where to work", () => {
  const spaces = [{ tabs: [{ id: "t1", name: fixTab("a/b#1") }] }];
  const panes = [{ pane: "p1", tab: "t1", program: { key: "pi" } }];
  assert.equal(fixing("a/b#1", spaces, panes, [{ key: "pi" }]).pane, "p1");
  assert.equal(fixing("a/b#1", spaces, panes, []), null, "its agent has ended");
  assert.equal(fixing("a/b#2", spaces, panes, [{ key: "pi" }]), null);
  const pull = { name: "a/b#1", title: "T", url: "https://github.com/a/b/pull/1", reason: "checks failing" };
  assert.match(fixTask("redpen", pull, "/s/b", true), /needs work: checks failing\. Its clone is \/s\/b\./);
  assert.match(fixTask("redpen", pull, "/s/b", false), /clone it to \/s\/b first/);
});

test("the queue's review says how it went, and takes the filter as one argument", () => {
  const ran = (redpen) => spawnSync("/bin/sh", ["-c", queueScript(redpen), "redpen", "org:a it's"], { input: "\n" }).stdout.toString();
  assert.match(ran("printf '<%s>'"), /state=working:app=redpen\x1b\\[^]*<review><--queue><org:a it's>[^]*state=done/);
  assert.match(ran("false"), /state=error/);
});

test("a single pull request review runs redpen review on that pull and reports its status", () => {
  const spaces = [{ tabs: [{ id: "t1", name: pullReviewTab("a/b#1"), status: "done" }] }];
  const panes = [{ pane: "p1", tab: "t1" }];
  assert.deepEqual(reviewingPull("a/b#1", spaces, panes), { pane: "p1", status: "done" });
  assert.deepEqual(reviewingPull("a/b#1", spaces, panes, [{ pane: "p1", status: "working" }]), { pane: "p1", status: "working" });
  assert.equal(reviewingPull("a/b#2", spaces, panes), null);
  const ran = (redpen) => spawnSync("/bin/sh", ["-c", pullReviewScript(redpen), "redpen", "a/b#1"], { input: "\n" }).stdout.toString();
  assert.match(ran("printf '<%s>'"), /state=working:app=redpen\x1b\\[^]*<review><a\/b#1>[^]*state=done/);
  assert.match(ran("false"), /state=error/);
});

test("a plan is asked of the focused agent, on this computer only", () => {
  const spaces = [{ id: "s1", machine: null }, { id: "s2", machine: "mini" }];
  const panes = [{ pane: "p1", program: { key: "pi", name: "Pi" } }, { pane: "p2", program: { key: "fish", name: "fish" } }];
  const at = (pane, space = "s1") => agentAt({ pane, space, terminal: "t1" }, spaces, panes, [{ key: "pi" }]);
  assert.deepEqual(at("p1"), { terminal: "t1", name: "Pi" });
  assert.equal(at("p2"), null);
  assert.equal(at("p1", "s2"), null);
  assert.equal(agentAt(null, spaces, panes, []), null);
});

test("the sidebar block Herdr docked gets the id the palette toggles", async () => {
  const { panelNamed, PANEL_ID } = await import("./model.js");
  const sidebar = { id: "b06b08", type: "block", content: { mod: "redpen" }, size: { px: 270 } };
  const review = { id: "r1", type: "block", content: { mod: "redpen", props: { view: "review" } } };
  const tree = { id: "root", type: "row", children: [{ id: "work", type: "column", children: [review] }, sidebar] };
  const named = panelNamed(tree);
  assert.deepEqual(named.children[1], { ...sidebar, id: PANEL_ID });
  assert.equal(named.children[0].children[0].id, "r1");
  assert.equal(tree.children[1].id, "b06b08");
});

test("a layout with the panel id already, or no sidebar, is left alone", async () => {
  const { panelNamed, PANEL_ID } = await import("./model.js");
  const block = (id) => ({ id, type: "block", content: { mod: "redpen" } });
  assert.equal(panelNamed({ id: "root", type: "row", children: [block(PANEL_ID)] }), null);
  assert.equal(panelNamed({ id: "root", type: "row", children: [block("a"), { id: PANEL_ID, type: "block", content: { mod: "files" } }] }), null);
  assert.equal(panelNamed({ id: "root", type: "row", children: [] }), null);
  assert.equal(panelNamed(null), null);
});

test("only the first of two sidebar blocks is renamed", async () => {
  const { panelNamed, PANEL_ID } = await import("./model.js");
  const block = (id) => ({ id, type: "block", content: { mod: "redpen" } });
  const named = panelNamed({ id: "root", type: "row", children: [block("a"), block("b")] });
  assert.deepEqual(named.children.map((c) => c.id), [PANEL_ID, "b"]);
});
