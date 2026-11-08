# Vendored crates

`gpui-component` is the crates.io 0.9.0 release, the kit's styled components, with a patch for Red Pen's diff. Every
change is marked `REDPEN:`, so `grep -rn REDPEN: vendor` lists the whole patch. When bumping gpui-kit, re-vendor the
matching release and reapply those changes.

## What it changes

Nothing for a diff that doesn't ask. It adds, to `DiffState`:

- `line_bounds`: where a source line is on screen now, in window coordinates, so a card can be laid over the diff at a
  line. It's none when the line isn't laid out, as when it's above the viewport.
- `viewport_bounds`: the part of the diff that's on screen.
- A scroll notification: the state notifies its observers when the list scrolls, so what's laid over the diff follows.
