// The sidebar: what is waiting on you, the agents at work, and starting a review.
import { div } from "gpui-kit";
import { h_flex, v_flex, Input, InputState } from "gpui-base";
import { agents, exec, hc, home, knownAgents, focused, spaces, panes, run, notify, nextCommand, pickFiles, theme, checking, readTextFile } from "herdr";
import * as fs from "fs/promises";
import { listener, label, url, update, age, agentAt, folderOf, chosen, clonesOf, fixing, fixTab, fixTask, following, localAgents, planAsk, pullLink, pulls, queueScript, QUEUE_TAB, supported, supportTab, supportTask, task } from "./model.js";
import { redpen, remotes, shellCommand, dataFolder, failed } from "./helper.js";

const SEEN = "redpen.seen";
const WITH = "redpen.agent";
const FILTER = "redpen.filter";
const STARTING_MS = 20 * 1000;
// More pull requests than this in a section are left to the app.
const MOST_PULLS = 6;
// Yours that need nothing from you, shown only when a filter asks.
const QUIET = ["Waiting on Others", "Drafts"];

// The focused terminal's folder, else the shown space's. Red Pen reads this computer's files only.
function here() {
  const space = spaces().find((s) => s.id === focused()?.space) ?? spaces().find((s) => s.active);
  if (space?.machine) throw new Error(`This space is on ${space.machine}; Red Pen reviews folders on this computer.`);
  const path = focused()?.cwd || space?.folder;
  if (!path) throw new Error("No folder to review.");
  return path;
}

// The root of the clone `folder` is in, which is what Red Pen names a review by.
async function clone(folder) {
  const result = await exec("/usr/bin/git", ["-C", folder, "rev-parse", "--show-toplevel"]);
  if (result.code !== 0) throw new Error(`${folder} isn't in a git repository.`);
  return result.stdout.trim();
}

function reviewTab(folder) {
  run("tab.new", { name: "Review", folder, mod: "redpen", props: { view: "review", folder } });
}

export const sidebar = {
  init(view, cx) {
    view.waiting = [];
    view.drawn = "";
    view.started = {};
    view.known = [];
    view.pulls = [];
    view.read = "";
    view.with = localStorage.getItem(WITH);
    try { view.seen = JSON.parse(localStorage.getItem(SEEN)) ?? {}; } catch { view.seen = {}; }
    view.filter = localStorage.getItem(FILTER) ?? "";
    view.input = InputState.new({ value: view.filter, placeholder: "Filter, as in Red Pen" });
    view.input.on("change", (_e, cx) => {
      const typed = view.input.value().trim();
      if (typed === view.filter) return;
      view.filter = typed;
      localStorage.setItem(FILTER, typed);
      // Once the typing stops.
      cx.timer.after(250, (cx) => { if (view.filter === typed) this.readPulls(view, cx); });
    });
    if (checking()) return;
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        try { await this.act(view, command); } catch (error) { failed(error); }
      }
    });
    cx.spawn(async (cx) => {
      try { view.known = await knownAgents(); } catch {}
      cx.notify();
    });
    cx.timer.every(2000, (cx) => this.poll(view, cx));
    cx.timer.every(60 * 1000, (cx) => this.readPulls(view, cx));
    this.readPulls(view, cx);
    cx.timer.every(400, () => this.settle(view));
    this.poll(view, cx);
  },

  async act(view, command) {
    if (command === "review") return this.review(view, here());
    if (command === "tab") return reviewTab(await clone(here()));
    if (command === "ask") return this.ask(view, here());
    if (command === "queue") return this.reviewQueue(view);
    if (command === "app") return redpen(["open", here()]);
    if (command === "plan") {
      const agent = agentAt(focused(), spaces(), panes(), view.known);
      if (!agent) throw new Error("Focus the agent whose plan you want, on this computer.");
      // Waits for anything half typed there to be sent, and won't answer a question it's asking.
      const sent = await hc(["send", agent.terminal, planAsk(await shellCommand())]);
      if (sent.code !== 0) throw new Error(sent.stderr.trim() || `${agent.name} couldn't be asked.`);
      return notify({ title: `Asked ${agent.name} for its plan`, body: "It opens in Red Pen when it's ready." });
    }
    if (command === "plan-file") {
      const files = await pickFiles({ prompt: "Plan to review (Markdown)" });
      if (files) await redpen(["plan", files[0]]);
      return;
    }
    if (command === "waiting") {
      if (!view.waiting.length) throw new Error("No agent is waiting on a review.");
      await this.open(view.waiting[view.waiting.length - 1].subject);
    }
  },

  // How to start the agent reviews run with.
  async launcher(view) {
    view.known = await knownAgents();
    const agent = chosen(view.known, view.with);
    if (!agent) throw new Error("No agent Herdr knows is installed.");
    return agent.run;
  },

  // Opens what an agent is waiting on in the app.
  async open(subject) {
    await exec("/usr/bin/open", [url(subject)]);
  },

  // Opens a folder's changes in the app, with an agent in a tab behind to work through what's sent back. One that's
  // there already is kept: two would edit the same files.
  async review(view, at) {
    const folder = await clone(at);
    await redpen(["open", folder]);
    const now = Date.now();
    // A tab just made takes a moment to say what it runs.
    if (now - (view.started[folder] ?? 0) < STARTING_MS || supported(folder, view.waiting, spaces(), panes(), view.known)) return;
    view.started[folder] = now;
    try {
      run("tab.new", { name: supportTab(folder), folder, argv: await this.launcher(view), task: supportTask(await shellCommand()), focus: false });
    } catch (error) {
      delete view.started[folder];
      throw error;
    }
  },

  // Puts an agent on a pull request of yours, in a tab behind; the one already on it is shown instead.
  async fix(view, pull) {
    const at = fixing(pull.name, spaces(), panes(), view.known);
    if (at) return void run("pane.focus", { pane: at.pane });
    const now = Date.now();
    if (now - (view.started[pull.url] ?? 0) < STARTING_MS) return;
    view.started[pull.url] = now;
    try {
      const clones = clonesOf(await remotes())[pull.name.replace(/#\d+$/, "").toLowerCase()];
      const parts = /^https?:\/\/([^/]+)\/([^/]+\/[^/]+)\//.exec(pull.url);
      const folder = clones?.[0] ?? `${home()}/src/${parts[1]}/${parts[2]}`;
      run("tab.new", {
        name: fixTab(pull.name), folder: clones ? folder : home(), argv: await this.launcher(view),
        task: fixTask(await shellCommand(), pull, folder, Boolean(clones)), focus: false,
      });
      notify({ title: `An agent is on ${pull.name}`, body: clones ? pull.title : `It clones ${parts[2]} first.` });
    } catch (error) {
      delete view.started[pull.url];
      throw error;
    }
  },

  // Red Pen's own review of the Review Queue as it's filtered, in a tab behind. One already going is shown instead.
  async reviewQueue(view) {
    const going = this.queueRun();
    if (going) return void run("pane.focus", { pane: going.pane });
    run("tab.new", {
      name: QUEUE_TAB, folder: home(), focus: false,
      argv: ["/bin/sh", "-c", queueScript(await shellCommand()), "redpen", ...(view.filter ? [view.filter] : [])],
    });
  },

  queueRun: () => agents().find((a) => a.app === "redpen" && a.status === "working"),

  // A tab with an agent reviewing `folder`. The review pane joins it once the tab is there (`settle`).
  async ask(view, folder) {
    let base = null;
    try { base = JSON.parse(await redpen(["pane", "state", folder])).base; } catch {}
    const before = focused()?.tab;
    run("tab.new", { name: "Review", folder, argv: await this.launcher(view), task: task(await shellCommand(), base) });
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

  // The pull requests as of Red Pen's last refresh: those waiting on you, and yours that need you.
  readPulls(view, cx) {
    cx.spawn(async (cx) => {
      const filter = view.filter;
      const words = filter ? [filter] : [];
      let queue, mine;
      // Without Red Pen the rest still works, so this says nothing.
      try {
        queue = await redpen(["queue", ...words]);
        mine = await redpen(["mine", ...words]);
      } catch { return; }
      const read = [filter, queue, mine].join("\n");
      // The filter may have changed while these were read.
      if (filter !== view.filter || read === view.read) return;
      view.read = read;
      view.shown = filter;
      view.pulls = [
        ...pulls(queue),
        ...pulls(mine).filter((s) => filter || !QUIET.includes(s.title)),
      ];
      cx.notify();
    });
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
    // Inside a row that does something else when clicked.
    const button = (id, text, act) => div().id(id).flex_none().px(6).py(2).rounded(5).text_size(11).text_color(t.dim)
      .hover((s) => s.bg(t.surface).text_color(t.foreground)).child(text)
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => { cx.stop_propagation(); act().catch(failed); });
    const asked = agentAt(focused(), spaces(), panes(), view.known);
    const local = localAgents(agents(), panes(), spaces(), view.known);

    return v_flex().id("redpen-sidebar").size_full().bg(t.chrome).p(6).gap(2).text_size(13).overflow_y_scrollbar()
      .child(action("rp-review", "Review changes in Red Pen", "review"))
      .child(action("rp-ask", "Ask an agent to review", "ask"))
      .when(Boolean(asked), (e) => e.child(action("rp-plan", `Review ${asked?.name}'s plan`, "plan")))
      .when(Boolean(chosen(view.known, view.with)), (e) => e.child(row("rp-with").text_color(t.dim)
        .on_click((_e, cx) => {
          view.with = following(view.known, view.with).key;
          localStorage.setItem(WITH, view.with);
          cx.notify();
        })
        .child(div().flex_1().truncate().child(`with ${chosen(view.known, view.with).name}`))
        .child("change")))
      .child(heading("WAITING ON YOU"))
      .child(view.waiting.length
        ? v_flex().gap(2).children(view.waiting.map((w) => row(`rp-wait-${w.subject}`).text_color(t.foreground)
          .on_click(() => this.open(w.subject).catch(failed))
          .child(dot(t.blocked))
          .child(div().flex_1().truncate().child(label(w.subject)))
          .child(div().text_color(t.dim).child(age(w.since, now)))))
        : quiet("Nothing"))
      .child(heading("PULL REQUESTS"))
      .child(div().px(4).py(4).child(Input.new(view.input).h(28).w_full().px(8).rounded(6).bg(t.background)
        .border_1().border_color(t.input).text_size(12).text_color(t.foreground)))
      .when(!view.pulls.length, (e) => e.child(quiet(view.shown ? `None match ${view.shown}` : "None need you")))
      .children(view.pulls.map((section) => v_flex().gap(2)
        .child(h_flex().items_end().child(heading(`${section.title.toUpperCase()} ${section.pulls.length}`).flex_1())
          .when(section.title === "Review Queue", (e) => e.child(button("rp-queue", this.queueRun() ? "reviewing…" : "review all",
            () => this.reviewQueue(view)))))
        .children(section.pulls.slice(0, MOST_PULLS).map((p) => row(`rp-pull-${p.url}`).items_start()
          .on_click(() => exec("/usr/bin/open", [pullLink(p.url)]).catch(failed))
          .child(div().mt(5).child(dot(p.changed ? t.accent : t.idle)))
          .child(v_flex().flex_1().overflow_hidden()
            .child(div().truncate().text_color(t.foreground).child(p.title))
            .child(div().truncate().text_size(11).text_color(t.dim).child([p.reason, p.name].filter(Boolean).join(" · "))))
          .when(section.title === "Your Move", (e) => e.child(button(`rp-fix-${p.url}`,
            fixing(p.name, spaces(), panes(), view.known) ? "agent" : "fix", () => this.fix(view, p))))))
        .when(section.pulls.length > MOST_PULLS, (e) => e.child(quiet(`${section.pulls.length - MOST_PULLS} more in Red Pen`)))))
      .child(heading("AGENTS ON THIS COMPUTER"))
      .child(local.length
        ? v_flex().gap(2).children(local.map((a) => row(`rp-agent-${a.id}`).text_color(t.foreground)
          .on_click(() => {
            const cwd = panes().find((p) => p.pane === a.pane)?.cwd ?? spaces().find((s) => s.id === a.space)?.folder;
            if (cwd) this.review(view, cwd).catch(failed);
          })
          .child(dot(t[a.status] ?? t.unknown))
          .child(div().flex_1().truncate().child(a.name))
          .child(div().text_color(t.dim).child("review"))))
        : quiet("None running"));
  },
};
