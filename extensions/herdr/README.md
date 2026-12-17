# Red Pen for Herdr

A Herdr app mod: a sidebar with what's waiting on your review and the agents at work, and a tab or pane that shows a
folder's changes with their notes. It runs the app's own helper (`redpen pane …`, `ffi/src/pane.rs`), so the two change
together.

To use it from this checkout, link it into Herdr's mods:

```sh
ln -s "$PWD/extensions/herdr" ~/.config/herdr-app/mods/redpen
```

`node --test extensions/herdr/model.test.mjs` tests what needs no Herdr. Herdr writes `gpui-kit.d.ts` beside the mod,
and a `helper.json` there (`{"bin": …, "data": …}`) tries it on a built helper and a copy of the data.
