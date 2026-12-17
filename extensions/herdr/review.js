// The review tab: Red Pen's patch for a folder with its notes on their lines, and the round back to the agent.
import { div } from "gpui-kit";
import { h_flex, v_flex, InputState, Input } from "gpui-base";
import { theme, settings, checking, window } from "herdr";
import { parse, notesAt } from "./model.js";
import { redpen, failed } from "./helper.js";

// More rows than this in one file are cut off; the app shows the rest.
const MOST_ROWS = 1500;

const count = (n, what) => `${n} ${what}${n === 1 ? "" : "s"}`;
const alpha = (hex, aa) => (hex?.startsWith("#") && hex.length >= 7 ? `${hex.slice(0, 7)}${aa}` : hex);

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
    view.noteFocused = false;
    view.summaryFocused = false;
    view.note.on("focus", (_e, cx) => { view.noteFocused = true; cx.notify(); });
    view.note.on("blur", (_e, cx) => { view.noteFocused = false; cx.notify(); });
    view.summary.on("focus", (_e, cx) => { view.summaryFocused = true; cx.notify(); });
    view.summary.on("blur", (_e, cx) => { view.summaryFocused = false; cx.notify(); });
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
    const root = v_flex().size_full().min_h(0).bg(t.background).text_size(12.5).text_color(t.foreground);
    if (view.problem) {
      // `open` is older than `pane`, so the app can still show these changes.
      return root.p(16).gap(12).items_start()
        .child(div().text_color(t.muted).child(view.problem))
        .child(div().id("rp-app").px(12).py(6).rounded(7).bg(t.accent).text_color(t.accent_foreground)
          .font_medium().cursor_pointer().hover((s) => s.opacity(0.9))
          .on_click(() => redpen(["open", view.folder]).catch(failed)).child("Open in Red Pen"));
    }
    if (!view.data) return root.p(16).child(div().text_color(t.dim).child("Reading the changes…"));
    const notes = view.data.notes.filter((n) => !n.resolved);
    const file = view.files[Math.min(view.file, view.files.length - 1)];
    const fileStats = view.files.map((f) => {
      let add = 0, del = 0;
      for (const r of f.rows) {
        if (r.kind === "add") add++;
        else if (r.kind === "del") del++;
      }
      return { add, del };
    });
    const totalAdd = fileStats.reduce((n, s) => n + s.add, 0);
    const totalDel = fileStats.reduce((n, s) => n + s.del, 0);

    const pill = (text, color = t.muted, bg = t.raised) => div().flex_none().px(6).py(1).rounded(4).bg(bg)
      .text_size(10.5).font_medium().text_color(color).child(text);
    const link = (id, text, on) => div().id(id).px(6).py(2).rounded(4).text_size(11).text_color(t.muted)
      .cursor_pointer().hover((s) => s.bg(t.raised).text_color(t.foreground)).on_click(on).child(text);
    const field = (state, focused) => h_flex().flex_1().h(30).px(9).rounded(7).bg(t.background)
      .border_1().border_color(focused ? t.accent : t.input).items_center()
      .child(Input.new(state).flex_1().h_full().text_size(12).text_color(t.foreground));

    const noteBox = (n) => {
      const strip = n.sent ? t.dim : n.included ? t.accent : t.muted;
      const status = n.sent ? "sent" : n.included ? "in round" : null;
      return h_flex().mx(10).my(4).rounded(7).bg(t.surface).border_1().border_color(t.border).overflow_hidden()
        .child(div().w(3).flex_none().bg(strip))
        .child(v_flex().flex_1().min_w(0).px(10).py(7).gap(4)
          .child(h_flex().gap(6).items_center().text_size(11)
            .child(div().font_medium().text_color(t.foreground).child(n.by))
            .when(Boolean(n.ink), (e) => e.child(div().text_color(t.dim).child(`· ${n.ink}`)))
            .when(Boolean(status), (e) => e.child(pill(status, n.sent ? t.dim : t.accent, t.raised)))
            .child(div().flex_1())
            .when(!n.sent, (e) => e.child(link(`rp-inc-${n.id}`, n.included ? "Leave out" : "Add to round",
              (_e, cx) => this.change(view, ["include", String(n.id), n.included ? "off" : "on"], cx))))
            .child(link(`rp-res-${n.id}`, "Resolve", (_e, cx) => this.change(view, ["resolve", String(n.id)], cx))))
          .child(div().text_size(12.5).text_color(t.foreground).child(n.body)));
    };

    const lines = [];
    for (const [i, r] of (file?.rows ?? []).slice(0, MOST_ROWS).entries()) {
      if (r.kind === "hunk") {
        lines.push(div().px(10).py(4).mt(i ? 4 : 0).text_size(11).text_color(t.dim).bg(t.surface)
          .border_y(1).border_color(t.border).truncate().child(r.text));
        continue;
      }
      const side = r.kind === "del" ? "old" : "new", line = r.kind === "del" ? r.old : r.now;
      const picked = view.at?.path === file.path && view.at.line === line && view.at.side === side;
      const rowBg = picked ? t.selected : r.kind === "add" ? alpha(t.ansi2, "18") : r.kind === "del" ? alpha(t.ansi1, "18") : null;
      lines.push(h_flex().id(`rp-row-${i}`).items_start().gap(6).px(8).py(1).cursor_pointer()
        .when(Boolean(rowBg), (e) => e.bg(rowBg))
        .hover((s) => s.bg(picked ? t.selected : t.hover))
        .on_click((_e, cx) => { view.at = { path: file.path, line, side }; view.note.focus(); cx.notify(); })
        .child(div().w(38).flex_none().pr(4).text_right().text_size(11).text_color(t.dim).child(String(line)))
        .child(div().w(10).flex_none().text_center()
          .text_color(r.kind === "add" ? t.ansi2 : r.kind === "del" ? t.ansi1 : t.dim)
          .child(r.kind === "add" ? "+" : r.kind === "del" ? "−" : " "))
        .child(div().flex_1().min_w(0).overflow_hidden()
          .text_color(r.kind === "ctx" ? t.muted : t.foreground)
          .child(r.text || " ")));
      for (const n of notesAt(notes, file.path, r)) lines.push(noteBox(n));
    }
    if ((file?.rows.length ?? 0) > MOST_ROWS) {
      lines.push(div().p(10).text_size(11.5).text_color(t.dim).child("The rest of this file is cut off here — open in Red Pen to view all lines."));
    }

    return root
      // Top header bar
      .child(h_flex().h(40).flex_none().px(12).gap(8).items_center().bg(t.chrome).border_b(1).border_color(t.border)
        .child(div().truncate().font_semibold().text_size(13).child(view.data.name))
        .child(pill(`against ${view.data.base}`))
        .child(div().flex_1())
        .when(totalAdd > 0, (e) => e.child(div().text_size(11).text_color(t.ansi2).child(`+${totalAdd}`)))
        .when(totalDel > 0, (e) => e.child(div().text_size(11).text_color(t.ansi1).child(`−${totalDel}`)))
        .child(div().text_size(11).text_color(t.dim).child(`· ${count(view.files.length, "file")} · ${count(notes.length, "note")}`))
        .child(div().id("rp-open-app").px(8).py(3).rounded(5).bg(t.raised).border_1().border_color(t.border)
          .text_size(11).text_color(t.muted).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
          .on_click(() => redpen(["open", view.folder]).catch(failed))
          .child("Open in App")))
      // File list
      .child(v_flex().id("rp-files").flex_none().h(Math.min(view.files.length * 26 + 8, 140)).p(4).gap(1)
        .overflow_y_scrollbar().bg(t.surface).border_b(1).border_color(t.border)
        .children(view.files.map((f, i) => {
          const marks = notes.filter((n) => n.path === f.path).length;
          const stats = fileStats[i];
          const parts = f.path.split("/");
          const name = parts.pop();
          const dir = parts.length ? `${parts.join("/")}/` : "";
          const active = f === file;
          return h_flex().id(`rp-file-${i}`).h(25).flex_none().px(8).gap(6).items_center().rounded(6).cursor_pointer()
            .when(active, (e) => e.bg(t.selected))
            .hover((s) => s.bg(active ? t.selected : t.hover))
            .on_click((_e, cx) => { view.file = i; view.at = null; cx.notify(); })
            .child(h_flex().flex_1().min_w(0)
              .when(Boolean(dir), (e) => e.child(div().text_color(t.dim).truncate().child(dir)))
              .child(div().min_w(0).truncate().when(active, (e) => e.font_medium()).child(name)))
            .when(stats.add > 0, (e) => e.child(div().flex_none().text_size(10.5).text_color(t.ansi2).child(`+${stats.add}`)))
            .when(stats.del > 0, (e) => e.child(div().flex_none().text_size(10.5).text_color(t.ansi1).child(`−${stats.del}`)))
            .when(marks > 0, (e) => e.child(pill(String(marks), t.working, alpha(t.working, "22"))));
        })))
      // Diff viewport
      .child(v_flex().id(`rp-diff-${view.file}`).flex_1().min_h(0).overflow_y_scrollbar()
        .font_family(settings().font_family).text_size(settings().font_size ?? 12)
        .children(lines.length ? lines : [div().p(16).text_color(t.dim).child(file ? "No lines to show." : "No changes.")]))
      // Bottom composer
      .child(v_flex().flex_none().p(10).gap(8).bg(t.chrome).border_t(1).border_color(t.border)
        .when(Boolean(view.at), (e) => e.child(h_flex().gap(6).items_center()
          .child(pill(`${view.at.path.split("/").pop()}:${view.at.line}`, t.foreground, t.raised))
          .child(field(view.note, view.noteFocused))
          .child(h_flex().id("rp-add-note").h(30).px(10).rounded(7).bg(t.raised).border_1().border_color(t.border)
            .items_center().text_size(11.5).font_medium().text_color(t.foreground).cursor_pointer()
            .hover((s) => s.bg(t.hover))
            .on_click((_e, cx) => this.addNote(view, cx))
            .child("Add"))
          .child(h_flex().id("rp-cancel-note").h(30).w(28).rounded(7).items_center().justify_center()
            .text_size(13).text_color(t.dim).cursor_pointer().hover((s) => s.bg(t.raised).text_color(t.foreground))
            .on_click((_e, cx) => { view.at = null; cx.notify(); })
            .child("×"))))
        .child(h_flex().gap(6).items_center()
          .child(field(view.summary, view.summaryFocused))
          .child(h_flex().id("rp-ok").h(30).px(12).rounded(7).bg(alpha(t.ansi2, "22")).border_1().border_color(alpha(t.ansi2, "44"))
            .items_center().text_size(12).font_medium().text_color(t.ansi2).cursor_pointer()
            .hover((s) => s.bg(alpha(t.ansi2, "33")))
            .on_click((_e, cx) => this.send(view, "approve", cx))
            .child("Looks good"))
          .child(h_flex().id("rp-back").h(30).px(12).rounded(7).bg(t.accent).text_color(t.accent_foreground)
            .items_center().text_size(12).font_medium().cursor_pointer()
            .hover((s) => s.opacity(0.9))
            .on_click((_e, cx) => this.send(view, "changes", cx))
            .child("Send back")))
        .when(Boolean(view.said), (e) => e.child(h_flex().gap(8).items_center().px(8).py(5).rounded(6)
          .bg(t.surface).border_1().border_color(t.border)
          .child(div().flex_1().text_size(11.5).text_color(t.muted).child(view.said))
          .child(div().id("rp-said-close").px(4).text_size(12).text_color(t.dim).cursor_pointer()
            .hover((s) => s.text_color(t.foreground))
            .on_click((_e, cx) => { view.said = ""; cx.notify(); })
            .child("×")))));
  },
};
