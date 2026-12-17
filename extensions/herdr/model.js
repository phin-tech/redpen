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

// The agents on this computer: those that report a status, then panes running an agent that hasn't reported one, with
// no status. Herdr's `agents()` leaves the second kind out.
export function localAgents(agents, panes, spaces) {
  const home = new Map(spaces.filter((s) => !s.machine).flatMap((s) => s.tabs.map((t) => [t.id, s])));
  const here = new Set(spaces.filter((s) => !s.machine).map((s) => s.id));
  const reporting = agents.filter((a) => here.has(a.space)).map((a) => ({
    id: a.address, pane: a.pane, space: a.space, name: `${a.space_name} · ${a.program.name}`, status: a.status,
  }));
  const known = new Set(agents.map((a) => a.pane));
  const silent = panes.filter((p) => p.terminal && p.program?.agent && !known.has(p.pane) && home.has(p.tab)).map((p) => {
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

// The first message of an agent asked to review. `redpen` is how to run the helper from a shell.
export function task(redpen, base) {
  const against = base ? `its base, ${base}` : "the branch it came from";
  return `Review this branch's changes against ${against}, committed and uncommitted alike. Do not edit any files. ` +
    `Write each problem as a note on its line: ${redpen} note . path:line wrong|consider|note "text" ` +
    `(line numbers are the new file's). Then say what you found in a few lines.`;
}
