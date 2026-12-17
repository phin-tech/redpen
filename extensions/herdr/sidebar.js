// The sidebar: what is waiting on you, the agents at work, and starting a review.
import { div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { agents, exec, focused, spaces, panes, run, notify, nextCommand, pickFiles, theme, checking, readTextFile } from "herdr";
import * as fs from "fs/promises";
import { listener, label, url, update, age, folderOf, task } from "./model.js";
import { redpen, shellCommand, dataFolder, failed } from "./helper.js";

const SEEN = "redpen.seen";
const AGENT = "claude";

// The focused terminal's folder, else the shown space's. Red Pen reads this computer's files only.
function here() {
  const space = spaces().find((s) => s.id === focused()?.space) ?? spaces().find((s) => s.active);
  if (space?.machine) throw new Error(`This space is on ${space.machine}; Red Pen reviews folders on this computer.`);
  const path = focused()?.cwd || space?.folder;
  if (!path) throw new Error("No folder to review.");
  return path;
}

function reviewTab(folder) {
  run("tab.new", { name: "Review", folder, mod: "redpen", props: { view: "review", folder } });
}

export const sidebar = {
  init(view, cx) {
    view.waiting = [];
    view.drawn = "";
    try { view.seen = JSON.parse(localStorage.getItem(SEEN)) ?? {}; } catch { view.seen = {}; }
    if (checking()) return;
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        try { await this.act(view, command); } catch (error) { failed(error); }
      }
    });
    cx.timer.every(2000, (cx) => this.poll(view, cx));
    cx.timer.every(400, () => this.settle(view));
    this.poll(view, cx);
  },

  async act(view, command) {
    if (command === "review") return reviewTab(here());
    if (command === "ask") return this.ask(view, here());
    if (command === "app") return redpen(["open", here()]);
    if (command === "plan") {
      const files = await pickFiles({ prompt: "Plan to review (Markdown)" });
      if (files) await redpen(["plan", files[0]]);
      return;
    }
    if (command === "waiting") {
      if (!view.waiting.length) throw new Error("No agent is waiting on a review.");
      await this.open(view.waiting[view.waiting.length - 1].subject);
    }
  },

  // A wait on a folder opens its review in a tab; a plan is reviewed in the app.
  async open(subject) {
    const folder = folderOf(subject);
    if (folder) reviewTab(folder);
    else await exec("/usr/bin/open", [url(subject)]);
  },

  // A tab with an agent reviewing `folder`. The review pane joins it once the tab is there (`settle`).
  async ask(view, folder) {
    let base = null;
    try { base = JSON.parse(await redpen(["pane", "state", folder])).base; } catch {}
    const before = focused()?.tab;
    run("tab.new", { name: "Review", folder, argv: [AGENT], task: task(await shellCommand(), base) });
    view.pending = { folder, before, until: Date.now() + 10000 };
  },

  // `tab.new` doesn't say which tab it made, so wait for the focus to land in it.
  settle(view) {
    const wanted = view.pending;
    if (!wanted) return;
    const now = focused();
    if (now?.tab && now.tab !== wanted.before && now.pane) {
      view.pending = null;
      run("pane.split", { pane: now.pane, direction: "right", mod: "redpen", props: { view: "review", folder: wanted.folder } });
    } else if (Date.now() > wanted.until) {
      view.pending = null;
    }
  },

  poll(view, cx) {
    if (view.polling) return;
    view.polling = true;
    cx.spawn(async (cx) => {
      try {
        const now = Date.now();
        const dir = `${await dataFolder()}/live/listeners`;
        let names = [];
        // No folder until an agent has waited once.
        try { names = await fs.readdir(dir); } catch {}
        const listeners = [];
        for (const name of names.filter((n) => n.endsWith(".json"))) {
          const text = await readTextFile(`${dir}/${name}`);
          const one = text && listener(text, now);
          if (one) listeners.push(one);
        }
        const next = update(view.seen, listeners, now);
        view.seen = next.seen;
        view.waiting = next.waiting;
        for (const wait of next.fresh) {
          notify({ title: `${wait.agent} is waiting for your review`, body: label(wait.subject), action: { name: "redpen.waiting" } });
        }
        if (next.fresh.length) localStorage.setItem(SEEN, JSON.stringify(view.seen));
        const drawn = view.waiting.map((w) => w.subject + age(w.since, now)).join("|");
        if (drawn !== view.drawn) {
          view.drawn = drawn;
          cx.notify();
        }
      } finally {
        view.polling = false;
      }
    });
  },

  render(view) {
    const t = theme();
    const now = Date.now();
    const heading = (text) => div().px(8).pt(10).text_size(11).text_color(t.dim).child(text);
    const quiet = (text) => div().px(8).text_color(t.muted).child(text);
    const row = (id) => h_flex().id(id).gap(7).px(8).py(4).rounded(6).items_center().hover((s) => s.bg(t.raised));
    const dot = (color) => div().w(7).h(7).flex_none().rounded(4).bg(color);
    const action = (id, text, command) => row(id).text_color(t.foreground).child(text)
      .on_click(() => this.act(view, command).catch(failed));
    const local = agents().filter((a) => !spaces().find((s) => s.id === a.space)?.machine);

    return v_flex().id("redpen-sidebar").size_full().bg(t.chrome).p(6).gap(2).text_size(13).overflow_y_scrollbar()
      .child(action("rp-review", "Review changes in a tab", "review"))
      .child(action("rp-ask", "Ask Claude to review", "ask"))
      .child(action("rp-plan", "Send a plan…", "plan"))
      .child(heading("WAITING ON YOU"))
      .child(view.waiting.length
        ? v_flex().gap(2).children(view.waiting.map((w) => row(`rp-wait-${w.subject}`).text_color(t.foreground)
          .on_click(() => this.open(w.subject).catch(failed))
          .child(dot(t.blocked))
          .child(div().flex_1().truncate().child(label(w.subject)))
          .child(div().text_color(t.dim).child(age(w.since, now)))))
        : quiet("Nothing"))
      .child(heading("AGENTS ON THIS COMPUTER"))
      .child(local.length
        ? v_flex().gap(2).children(local.map((a) => row(`rp-agent-${a.address}`).text_color(t.foreground)
          .on_click(() => {
            const cwd = panes().find((p) => p.pane === a.pane)?.cwd ?? spaces().find((s) => s.id === a.space)?.folder;
            if (cwd) reviewTab(cwd);
          })
          .child(dot(t[a.status] ?? t.unknown))
          .child(div().flex_1().truncate().child(`${a.space_name} · ${a.program.name}`))
          .child(div().text_color(t.dim).child("review"))))
        : quiet("None running"));
  },
};
