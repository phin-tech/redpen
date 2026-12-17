// The review tab: Red Pen's patch for a folder with its notes on their lines, and the round back to the agent.
import { div } from "gpui-kit";
import { h_flex, v_flex, InputState, Input } from "gpui-base";
import { theme, settings, checking, window } from "herdr";
import { parse, notesAt } from "./model.js";
import { redpen, failed } from "./helper.js";

// More rows than this in one file are cut off; the app shows the rest.
const MOST_ROWS = 1500;

const count = (n, what) => `${n} ${what}${n === 1 ? "" : "s"}`;

export const review = {
  init(view, folder, cx) {
    view.folder = folder;
    view.files = [];
    view.data = null;
    view.problem = null;
    view.file = 0;
    view.at = null;
    view.said = "";
    view.raw = "";
    view.note = InputState.new({ placeholder: "Note on this line, then Return" });
    view.summary = InputState.new({ placeholder: "Summary (needed to send back without notes)" });
    view.note.on("submit", (_e, cx) => this.addNote(view, cx));
    if (checking()) return;
    cx.timer.every(5000, (cx) => { if (window()?.visible !== false) this.load(view, cx); });
    this.load(view, cx);
  },

  load(view, cx) {
    cx.spawn(async (cx) => {
      try {
        const raw = await redpen(["pane", "state", view.folder]);
        if (raw === view.raw && !view.problem) return;
        view.raw = raw;
        view.data = JSON.parse(raw);
        view.files = parse(view.data.patch);
        view.problem = null;
      } catch (error) {
        view.problem = String(error?.message ?? error);
      }
      cx.notify();
    });
  },

  // Runs a `pane` command, then reads again.
  change(view, args, cx, done) {
    cx.spawn(async (cx) => {
      try {
        await redpen(["pane", ...args]);
        done?.();
        this.load(view, cx);
      } catch (error) {
        failed(error);
      }
      cx.notify();
    });
  },

  addNote(view, cx) {
    const at = view.at, body = view.note.value().trim();
    if (!at || !body) return;
    this.change(view, ["note", view.folder, at.path, String(at.line), at.side, body], cx, () => {
      view.note.set_value("");
      view.at = null;
    });
  },

  send(view, verdict, cx) {
    const summary = view.summary.value().trim();
    this.change(view, ["send", view.folder, verdict, ...(summary ? [summary] : [])], cx, () => {
      view.summary.set_value("");
      view.said = "Sent. A waiting agent has it now; otherwise the next one to ask gets it.";
    });
  },

  render(view) {
    const t = theme();
    const root = v_flex().size_full().bg(t.background).text_size(12.5).text_color(t.foreground);
    if (view.problem) {
      // `open` is older than `pane`, so the app can still show these changes.
      return root.p(12).gap(10).items_start().child(view.problem)
        .child(div().id("rp-app").px(10).py(4).rounded(6).bg(t.raised).hover((s) => s.bg(t.hover))
          .on_click(() => redpen(["open", view.folder]).catch(failed)).child("Open in Red Pen"));
    }
    if (!view.data) return root.p(12).child(div().text_color(t.muted).child("Reading the changes…"));
    const notes = view.data.notes.filter((n) => !n.resolved);
    const file = view.files[Math.min(view.file, view.files.length - 1)];
    const link = (id, text, on) => div().id(id).px(6).rounded(4).text_color(t.muted)
      .hover((s) => s.bg(t.raised)).on_click(on).child(text);
    const button = (id, text, on) => div().id(id).px(10).py(4).rounded(6).bg(t.raised)
      .hover((s) => s.bg(t.hover)).on_click(on).child(text);
    const field = (state) => h_flex().flex_1().px(8).py(3).rounded(6).border(1).border_color(t.input)
      .child(Input.new(state).flex_1().text_color(t.foreground));

    const noteBox = (n) => v_flex().mx(8).my(3).p(7).gap(3).rounded(6).bg(t.surface).border(1).border_color(t.border)
      .child(h_flex().gap(6).items_center().text_size(11).text_color(t.dim)
        .child(div().flex_1().child(`${n.by} · ${n.ink}${n.sent ? " · sent" : n.included ? " · in the round" : ""}`))
        .when(!n.sent, (e) => e.child(link(`rp-inc-${n.id}`, n.included ? "leave out" : "add to round",
          (_e, cx) => this.change(view, ["include", String(n.id), n.included ? "off" : "on"], cx))))
        .child(link(`rp-res-${n.id}`, "resolve", (_e, cx) => this.change(view, ["resolve", String(n.id)], cx))))
      .child(div().child(n.body));

    const lines = [];
    for (const [i, r] of (file?.rows ?? []).slice(0, MOST_ROWS).entries()) {
      if (r.kind === "hunk") {
        lines.push(div().px(8).py(2).text_color(t.dim).bg(t.surface).truncate().child(r.text));
        continue;
      }
      const side = r.kind === "del" ? "old" : "new", line = r.kind === "del" ? r.old : r.now;
      const picked = view.at?.path === file.path && view.at.line === line && view.at.side === side;
      lines.push(h_flex().id(`rp-row-${i}`).items_start().gap(6).px(6)
        .when(picked, (e) => e.bg(t.selected))
        .hover((s) => s.bg(t.hover))
        .on_click((_e, cx) => { view.at = { path: file.path, line, side }; view.note.focus(); cx.notify(); })
        .child(div().w(36).flex_none().text_color(t.dim).child(String(line)))
        .child(div().w(8).flex_none().text_color(r.kind === "add" ? t.ansi2 : r.kind === "del" ? t.ansi1 : t.dim)
          .child(r.kind === "add" ? "+" : r.kind === "del" ? "−" : " "))
        .child(div().flex_1().overflow_hidden().text_color(r.kind === "ctx" ? t.muted : r.kind === "add" ? t.ansi2 : t.ansi1)
          .child(r.text || " ")));
      for (const n of notesAt(notes, file.path, r)) lines.push(noteBox(n));
    }
    if ((file?.rows.length ?? 0) > MOST_ROWS) lines.push(div().p(8).text_color(t.dim).child("The rest of this file is cut off here."));

    return root
      .child(h_flex().px(10).py(6).gap(8).items_center()
        .child(div().flex_1().truncate().font_semibold().child(view.data.name))
        .child(div().text_color(t.dim).child(`against ${view.data.base} · ${count(view.files.length, "file")} · ${count(notes.length, "note")}`)))
      .child(v_flex().id("rp-files").flex_none().h(Math.min(view.files.length * 23 + 4, 130)).overflow_y_scrollbar().border_b(1).border_color(t.border)
        .children(view.files.map((f, i) => {
          const marks = notes.filter((n) => n.path === f.path).length;
          return h_flex().id(`rp-file-${i}`).px(10).py(2).gap(6).when(f === file, (e) => e.bg(t.selected))
            .hover((s) => s.bg(t.hover)).on_click((_e, cx) => { view.file = i; view.at = null; cx.notify(); })
            .child(div().flex_1().truncate().child(f.path))
            .child(div().text_color(t.working).child(marks ? String(marks) : ""));
        })))
      .child(v_flex().id(`rp-diff-${view.file}`).flex_1().overflow_y_scrollbar().font_family(settings().font_family)
        .children(lines.length ? lines : [div().p(12).text_color(t.muted).child(file ? "No lines to show." : "No changes.")]))
      .child(v_flex().p(8).gap(6).border_t(1).border_color(t.border)
        .when(Boolean(view.at), (e) => e.child(h_flex().gap(6).items_center()
          .child(div().text_color(t.dim).child(`${view.at.path.split("/").pop()}:${view.at.line}`))
          .child(field(view.note))))
        .child(h_flex().gap(6).items_center()
          .child(field(view.summary))
          .child(button("rp-ok", "Looks good", (_e, cx) => this.send(view, "approve", cx)))
          .child(button("rp-back", "Send back", (_e, cx) => this.send(view, "changes", cx))))
        .when(Boolean(view.said), (e) => e.child(div().text_color(t.dim).child(view.said))));
  },
};
