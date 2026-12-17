# Red Pen for Herdr

A Herdr app mod: a sidebar with what's waiting on your review, the pull requests that need you (as of
Red Pen's last refresh) and the agents at work. Review changes opens the
folder's changes in Red Pen and starts an agent in a tab behind, which waits for what you send back and works through it.
The agent is the one you start
most in Herdr, or another installed one picked in the sidebar. A tab or pane can show the changes and their notes in Herdr too. It runs the app's own helper (`redpen pane …`, `ffi/src/pane.rs`), so the two change
together.

To use it from this checkout, link it into Herdr's mods:

```sh
ln -sfn "$PWD/extensions/herdr" ~/.config/herdr-app/mods/redpen
```

Herdr doesn't see files saved through the link: run that again to load a change.

`node --test extensions/herdr/model.test.mjs` tests what needs no Herdr. Herdr writes `gpui-kit.d.ts` beside the mod,
and a `helper.json` there (`{"bin": …, "data": …}`) tries it on a built helper and a copy of the data.
