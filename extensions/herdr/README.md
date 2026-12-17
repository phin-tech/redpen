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

`Review …'s plan` asks the agent in the focused pane to send its plan to Red Pen and wait for your answer. A plan
someone else wrote opens with Review a Plan File… in the palette.

The filter over the pull requests takes the words Red Pen's own does (`org:acme -is:draft retry`), and shows your drafts
and those waiting on others too. On one that's your move, `fix` puts your agent on it in a tab behind: it works in a
git worktree, commits, and waits for your word to push. Its clone is looked for in `~/src`, `~/Developer`, `~/Projects`
and `~/code`, and made in `~/src` if there's none. `review all` runs `redpen review --queue` on the Review Queue as it's
filtered, with the agent chosen in Red Pen's settings; its notes are in Red Pen, and nothing is posted.
