// What the strip shows, worked out from Red Pen's listener files. No host calls, so `node --test` can run it.

// A wait times out and the agent calls again, leaving a gap. A subject back within this long is the same wait.
export const SAME_WAIT_MS = 10 * 60 * 1000;

export function listener(text, now) {
  try {
    const l = JSON.parse(text);
    return typeof l.subject === "string" && l.expires_at * 1000 >= now ? l : null;
  } catch {
    return null;
  }
}

export function label(subject) {
  if (subject.startsWith("plan:")) return `plan ${subject.slice(5)}`;
  const rest = subject.replace(/^local:/, "");
  const at = rest.lastIndexOf("#");
  const folder = at < 0 ? rest : rest.slice(0, at);
  const name = folder.split("/").filter(Boolean).pop() ?? folder;
  return at < 0 ? name : `${name} · ${rest.slice(at + 1)}`;
}

export function url(subject) {
  if (subject.startsWith("plan:")) return `redpen:plan/${encodeURIComponent(subject.slice(5))}`;
  const rest = subject.replace(/^local:/, "");
  const at = rest.lastIndexOf("#");
  return `redpen:local/${encodeURIComponent(at < 0 ? rest : rest.slice(0, at))}`;
}

// `seen` maps a subject to when its wait began and was last heard. Returns the waits now live, oldest first,
// and those that are new enough to announce.
export function update(seen, listeners, now) {
  const next = {};
  for (const [subject, s] of Object.entries(seen)) {
    if (now - s.last < SAME_WAIT_MS) next[subject] = s;
  }
  const fresh = [];
  const waiting = listeners.map((l) => {
    const old = next[l.subject];
    const since = old?.since ?? now;
    next[l.subject] = { since, last: now };
    const wait = { subject: l.subject, agent: l.agent, since };
    if (!old) fresh.push(wait);
    return wait;
  });
  waiting.sort((a, b) => a.since - b.since);
  return { seen: next, waiting, fresh };
}

// What `redpen queue` and `redpen mine` print, as sections of pull requests, the empty ones left out.
export function pulls(text) {
  const sections = [];
  for (const line of text.split("\n")) {
    const heading = /^## (.+) \((\d+)\)$/.exec(line);
    if (heading) sections.push({ title: heading[1], pulls: [] });
    // The address ends what a title or a reason could have brackets or dashes in.
    const pull = /^- (\S+#\d+) (.*) \((https?:\/\/[^\s()]+\/pulls?\/\d+)\)(.*)$/.exec(line);
    if (!pull || !sections.length) continue;
    const at = pull[2].lastIndexOf(" — ");
    sections.at(-1).pulls.push({
      name: pull[1],
      title: at < 0 ? pull[2] : pull[2].slice(0, at),
      reason: at < 0 ? "" : pull[2].slice(at + 3),
      url: pull[3],
      changed: pull[4].includes("since last looked"),
    });
  }
  return sections.filter((s) => s.pulls.length);
}

export const pullLink = (address) => `redpen:pull/${encodeURIComponent(address)}`;

export function age(since, now) {
  const minutes = Math.floor((now - since) / 60000);
  if (minutes < 1) return "now";
  return minutes < 60 ? `${minutes}m` : `${Math.floor(minutes / 60)}h`;
}

export function folderOf(subject) {
  if (subject.startsWith("plan:")) return null;
  const rest = subject.replace(/^local:/, "");
  const at = rest.lastIndexOf("#");
  return at < 0 ? rest : rest.slice(0, at);
}

// Whether a pane runs an agent. Herdr marks one as such only once it reports a status, so the program counts too.
const runsAgent = (pane, known) => Boolean(pane.program?.agent || known.some((a) => a.key === pane.program?.key));

// The agents on this computer: those that report a status, then panes running an agent that hasn't reported one, with
// no status. Herdr's `agents()` leaves the second kind out.
export function localAgents(agents, panes, spaces, known) {
  const home = new Map(spaces.filter((s) => !s.machine).flatMap((s) => s.tabs.map((t) => [t.id, s])));
  const here = new Set(spaces.filter((s) => !s.machine).map((s) => s.id));
  const reporting = agents.filter((a) => here.has(a.space)).map((a) => ({
    id: a.address, pane: a.pane, space: a.space, name: `${a.space_name} · ${a.program.name}`, status: a.status,
  }));
  const told = new Set(agents.map((a) => a.pane));
  const silent = panes.filter((p) => p.terminal && runsAgent(p, known) && !told.has(p.pane) && home.has(p.tab)).map((p) => {
    const space = home.get(p.tab);
    return { id: p.pane, pane: p.pane, space: space.id, name: `${space.name} · ${p.program.name}`, status: null };
  });
  return [...reporting, ...silent];
}

// Red Pen's patch as files of rows, each row carrying its line number on either side.
export function parse(patch) {
  const files = [];
  let file = null, old = 0, now = 0, inHunk = false;
  for (const line of patch.split("\n")) {
    if (line.startsWith("diff --git ")) {
      file = { path: line.slice(line.lastIndexOf(" b/") + 3), rows: [] };
      files.push(file);
      inHunk = false;
    } else if (!file) {
      continue;
    } else if (line.startsWith("@@")) {
      const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(line);
      [old, now] = [Number(m[1]), Number(m[2])];
      inHunk = true;
      file.rows.push({ kind: "hunk", old: null, now: null, text: line });
    } else if (!inHunk) {
      continue;
    } else if (line.startsWith("+")) {
      file.rows.push({ kind: "add", old: null, now: now++, text: line.slice(1) });
    } else if (line.startsWith("-")) {
      file.rows.push({ kind: "del", old: old++, now: null, text: line.slice(1) });
    } else if (line.startsWith(" ")) {
      file.rows.push({ kind: "ctx", old: old++, now: now++, text: line.slice(1) });
    }
  }
  return files;
}

export const notesAt = (notes, path, row) =>
  notes.filter((n) => n.path === path && (n.oldSide ? row.old : row.now) === n.line);

// The agent reviews start: the one chosen here, else the one you start most. `known` is most picked first.
export function chosen(known, key) {
  const installed = known.filter((a) => a.installed);
  return installed.find((a) => a.key === key) ?? installed[0] ?? null;
}

// The installed agent after `key`'s, around again at the end.
export function following(known, key) {
  const installed = known.filter((a) => a.installed);
  return installed[(installed.indexOf(chosen(known, key)) + 1) % installed.length] ?? null;
}

// The tab of an agent that works through a folder's review.
export const supportTab = (folder) => `Red Pen · ${folder.split("/").filter(Boolean).pop() ?? folder}`;

// Whether an agent is already there for a review of `folder`: waiting on it through Red Pen, or at work on the last
// round in the tab made for it.
export function supported(folder, waiting, spaces, panes, known) {
  if (waiting.some((w) => folderOf(w.subject) === folder)) return true;
  const tabs = new Set(spaces.flatMap((s) => s.tabs).filter((t) => t.name === supportTab(folder)).map((t) => t.id));
  return panes.some((p) => tabs.has(p.tab) && p.cwd === folder && runsAgent(p, known));
}

// The first message of an agent that supports a review you do in the app.
export function supportTask(redpen) {
  return `I'm reviewing this branch's changes in Red Pen, and you're here to work through what I send back. Don't ` +
    `change anything until I've sent something. Run \`${redpen} poll .\` and wait for it, in the background if your ` +
    `commands have a time limit: it ends when I send a round of notes, and prints them. Exit code 0 is feedback, 3 means it looks good and you're done, ` +
    `2 means the time ran out, so run it again. For each note #id: fix it, then \`${redpen} reply . <id> "what you ` +
    `changed"\` and \`${redpen} resolve <id>\`. If it's a question, or you disagree, reply and leave it open. ` +
    `When every note has an answer, poll again. Don't commit or push unless I ask.`;
}

// The first message of an agent asked to review. `redpen` is how to run the helper from a shell.
export function task(redpen, base) {
  const against = base ? `its base, ${base}` : "the branch it came from";
  return `Review this branch's changes against ${against}, committed and uncommitted alike. Do not edit any files. ` +
    `Write each problem as a note on its line: ${redpen} note . path:line wrong|consider|note "text" ` +
    `(line numbers are the new file's). Then say what you found in a few lines.`;
}
