// The sidebar: what is waiting on you, the agents at work, and starting a review.
import { div } from "gpui-kit";
import { h_flex, v_flex, Input, InputState } from "gpui-base";
import { agents, layout, exec, hc, home, knownAgents, focused, spaces, panes, run, notify, nextCommand, pickFiles, theme, checking, readTextFile } from "herdr";
import * as fs from "fs/promises";
import { listener, label, url, update, age, agentAt, folderOf, chosen, clonesOf, fixing, fixTab, panelNamed, fixTask, following, localAgents, planAsk, pullLink, pullReviewScript, pullReviewTab, pulls, queueScript, QUEUE_TAB, reviewingPull, supported, supportTab, supportTask, task } from "./model.js";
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
    view.filterFocused = false;
    view.input = InputState.new({ value: view.filter, placeholder: "Filter PRs (e.g. org:acme -is:draft)" });
    view.input.on("focus", (_e, cx) => { view.filterFocused = true; cx.notify(); });
    view.input.on("blur", (_e, cx) => { view.filterFocused = false; cx.notify(); });
    view.input.on("change", (_e, cx) => {
      const typed = view.input.value().trim();
      if (typed === view.filter) return;
      view.filter = typed;
      localStorage.setItem(FILTER, typed);
      // Once the typing stops.
      cx.timer.after(250, (cx) => { if (view.filter === typed) this.readPulls(view, cx); });
    });
    if (checking()) return;
    nameThePanel();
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

  // Red Pen's own review of one pull request in the Review Queue, in a tab behind. One already going is shown instead.
  async reviewPull(view, pull) {
    const at = reviewingPull(pull.name, spaces(), panes());
    if (at) return void run("pane.focus", { pane: at.pane });
    const now = Date.now();
    const key = `review:${pull.url}`;
    if (now - (view.started[key] ?? 0) < STARTING_MS) return;
    view.started[key] = now;
    try {
      run("tab.new", {
        name: pullReviewTab(pull.name), folder: home(), focus: false,
        argv: ["/bin/sh", "-c", pullReviewScript(await shellCommand()), "redpen", pull.name],
      });
      notify({ title: `Reviewing ${pull.name}`, body: pull.title });
    } catch (error) {
      delete view.started[key];
      throw error;
    }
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
    const activeAgent = chosen(view.known, view.with);
    const asked = agentAt(focused(), spaces(), panes(), view.known);
    const local = localAgents(agents(), panes(), spaces(), view.known);

    const badge = (text, color = t.muted, bg = t.raised) => div().flex_none().px(5).py(1).rounded(4).bg(bg)
      .text_size(10).font_medium().text_color(color).child(String(text));
    const dot = (color) => div().w(7).h(7).flex_none().rounded(4).bg(color);
    const quiet = (text) => div().px(10).py(4).text_size(11.5).text_color(t.dim).child(text);
    const sectionHeader = (title, count, right = null) => h_flex().px(10).pt(12).pb(4).gap(6).items_center()
      .child(div().text_size(10.5).font_semibold().text_color(t.dim).child(title))
      .when(count > 0, (e) => e.child(badge(count)))
      .child(div().flex_1())
      .when(Boolean(right), (e) => e.child(right));
    const row = (id) => h_flex().id(id).gap(8).px(8).py(6).rounded(7).items_center().cursor_pointer()
      .hover((s) => s.bg(t.raised));
    // Inside a row that does something else when clicked.
    const pillButton = (id, text, act, tint = null) => div().id(id).flex_none().px(7).py(2).rounded(5)
      .border_1().border_color(tint ?? t.border).bg(t.surface)
      .text_size(11).font_medium().text_color(tint ?? t.muted).cursor_pointer()
      .hover((s) => s.bg(t.hover).text_color(t.foreground)).child(text)
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => { cx.stop_propagation(); Promise.resolve(act()).catch(failed); });
    const secondaryAction = (id, text, command) => h_flex().id(id).flex_1().h(28).px(8).rounded(7)
      .bg(t.raised).border_1().border_color(t.border).items_center().justify_center().cursor_pointer()
      .text_size(11.5).font_medium().text_color(t.foreground)
      .hover((s) => s.bg(t.hover))
      .on_click(() => this.act(view, command).catch(failed))
      .child(text);

    return v_flex().id("redpen-sidebar").size_full().min_h(0).bg(t.chrome).text_size(12.5).text_color(t.foreground)
      // Header bar with title and active agent switcher.
      .child(h_flex().h(38).flex_none().px(12).gap(8).items_center().border_b(1).border_color(t.border)
        .child(div().font_semibold().text_size(12.5).text_color(t.foreground).child("Red Pen"))
        .child(div().flex_1())
        .when(Boolean(activeAgent), (e) => e.child(h_flex().id("rp-with").gap(4).px(7).py(2).rounded(5)
          .bg(t.raised).border_1().border_color(t.border).items_center().cursor_pointer()
          .text_size(11).text_color(t.muted).hover((s) => s.bg(t.hover).text_color(t.foreground))
          .tooltip("Click to switch review agent")
          .on_click((_e, cx) => {
            view.with = following(view.known, view.with).key;
            localStorage.setItem(WITH, view.with);
            cx.notify();
          })
          .child(div().truncate().max_w(110).child(activeAgent.name))
          .child(div().text_size(9).text_color(t.dim).child("▾")))))
      // Primary actions pinned below header.
      .child(v_flex().flex_none().p(10).gap(6).border_b(1).border_color(t.border)
        .child(h_flex().id("rp-review").h(30).px(10).rounded(7).bg(t.accent).text_color(t.accent_foreground)
          .items_center().justify_center().font_medium().text_size(12).cursor_pointer()
          .hover((s) => s.opacity(0.9))
          .on_click(() => this.act(view, "review").catch(failed))
          .child("Review Changes"))
        .child(h_flex().gap(6)
          .child(secondaryAction("rp-ask", "Ask Agent", "ask"))
          .child(secondaryAction("rp-tab", "In Tab", "tab")))
        .when(Boolean(asked), (e) => e.child(h_flex().id("rp-plan").h(28).px(9).gap(6).rounded(7)
          .bg(t.surface).border_1().border_color(t.border).items_center().cursor_pointer()
          .hover((s) => s.bg(t.hover))
          .on_click(() => this.act(view, "plan").catch(failed))
          .child(dot(t.accent))
          .child(div().flex_1().truncate().text_size(11.5).text_color(t.foreground).child(`Review ${asked?.name}'s plan`)))))
      // Scrollable body: Waiting, Pull Requests, Agents.
      .child(v_flex().id("rp-body").flex_1().min_h(0).overflow_y_scrollbar().px(6).pb(12).gap(2)
        // Waiting on you
        .child(sectionHeader("WAITING ON YOU", view.waiting.length))
        .child(view.waiting.length
          ? v_flex().px(4).gap(4).children(view.waiting.map((w) => h_flex().id(`rp-wait-${w.subject}`)
            .gap(8).px(9).py(7).rounded(7).bg(t.surface).border_1().border_color(t.border)
            .items_center().cursor_pointer().hover((s) => s.bg(t.raised))
            .on_click(() => this.open(w.subject).catch(failed))
            .child(dot(t.blocked))
            .child(div().flex_1().truncate().font_medium().text_color(t.foreground).child(label(w.subject)))
            .child(div().flex_none().text_size(11).text_color(t.dim).child(age(w.since, now)))))
          : quiet("Nothing waiting"))
        // Pull Requests
        .child(sectionHeader("PULL REQUESTS", view.pulls.reduce((n, s) => n + s.pulls.length, 0)))
        .child(h_flex().mx(4).mb(4).h(28).px(8).gap(4).rounded(7).bg(t.background)
          .border_1().border_color(view.filterFocused ? t.accent : t.input).items_center()
          .child(Input.new(view.input).flex_1().h_full().text_size(11.5).text_color(t.foreground))
          .when(Boolean(view.filter), (e) => e.child(div().id("rp-filter-clear").px(4).py(1).rounded(4)
            .text_size(11).text_color(t.dim).cursor_pointer().hover((s) => s.bg(t.raised).text_color(t.foreground))
            .on_click((_e, cx) => {
              view.input.set_value("");
              view.filter = "";
              localStorage.setItem(FILTER, "");
              this.readPulls(view, cx);
              cx.notify();
            })
            .child("×"))))
        .when(!view.pulls.length, (e) => e.child(quiet(view.shown ? `None match "${view.shown}"` : "None need you")))
        .children(view.pulls.map((section) => v_flex().gap(2)
          .child(h_flex().px(10).pt(8).pb(2).gap(6).items_center()
            .child(div().text_size(10.5).font_medium().text_color(t.muted).child(section.title))
            .child(badge(section.pulls.length))
            .child(div().flex_1())
            .when(section.title === "Review Queue", (e) => e.child(pillButton("rp-queue",
              this.queueRun() ? "Reviewing…" : "Review All", () => this.reviewQueue(view), this.queueRun() ? t.accent : null))))
          .children(section.pulls.slice(0, MOST_PULLS).map((p) => row(`rp-pull-${p.url}`).items_start()
            .on_click(() => exec("/usr/bin/open", [pullLink(p.url)]).catch(failed))
            .child(div().mt(5).child(dot(p.changed ? t.accent : t.idle)))
            .child(v_flex().flex_1().min_w(0).gap(1)
              .child(div().truncate().font_medium().text_color(t.foreground).child(p.title))
              .child(div().truncate().text_size(11).text_color(t.dim).child([p.reason, p.name].filter(Boolean).join(" · "))))
            .when(section.title === "Review Queue", (e) => {
              const rev = reviewingPull(p.name, spaces(), panes(), agents());
              if (!rev) return e.child(pillButton(`rp-rev-${p.url}`, "Review", () => this.reviewPull(view, p)));
              if (rev.status === "done" || rev.status === "idle") {
                return e.child(pillButton(`rp-rev-${p.url}`, "Ready",
                  () => exec("/usr/bin/open", [pullLink(p.url)]), t.done ?? t.ansi2));
              }
              if (rev.status === "blocked") {
                return e.child(pillButton(`rp-rev-${p.url}`, "Failed",
                  () => run("pane.focus", { pane: rev.pane }), t.blocked));
              }
              return e.child(pillButton(`rp-rev-${p.url}`, "Reviewing…",
                () => run("pane.focus", { pane: rev.pane }), t.accent));
            })
            .when(section.title === "Your Move", (e) => e.child(pillButton(`rp-fix-${p.url}`,
              fixing(p.name, spaces(), panes(), view.known) ? "Agent" : "Fix", () => this.fix(view, p))))))
          .when(section.pulls.length > MOST_PULLS, (e) => e.child(quiet(`${section.pulls.length - MOST_PULLS} more in Red Pen`)))))
        // Agents on this computer
        .child(sectionHeader("AGENTS ON THIS COMPUTER", local.length))
        .child(local.length
          ? v_flex().gap(2).children(local.map((a) => row(`rp-agent-${a.id}`)
            .on_click(() => {
              const cwd = panes().find((p) => p.pane === a.pane)?.cwd ?? spaces().find((s) => s.id === a.space)?.folder;
              if (cwd) this.review(view, cwd).catch(failed);
            })
            .child(dot(t[a.status] ?? t.unknown))
            .child(div().flex_1().truncate().text_color(t.foreground).child(a.name))
            .child(div().flex_none().px(6).py(1).rounded(4).bg(t.surface).border_1().border_color(t.border)
              .text_size(10.5).text_color(t.dim).child("Review"))))
          : quiet("None running")));
  },
};

// Gives Herdr's docked block the id Toggle Sidebar names, once; a shipped layout may refuse it.
function nameThePanel() {
  const named = panelNamed(layout());
  if (named) try { run("layout.set", { layout: named }); } catch (error) { console.log(`redpen: ${error}`); }
}
