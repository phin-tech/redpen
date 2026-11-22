---
name: redpen
description: Get the user's review of your branch from Red Pen, and answer it. Use when you've finished a change in a git clone the user reviews in Red Pen, when the user mentions Red Pen, review notes or a round of feedback, or asks you to wait for their review.
---

<!-- From Red Pen {version}. `redpen skill install` updates it. -->

# Review rounds from Red Pen

The user reviews your branch in Red Pen, a Mac app, as Local Changes: everything the branch changes against its base,
committed or not. They write notes on lines, then send a round: a verdict, a summary, and the notes they promoted
into it. You get each round with the `redpen` command, run in the clone.

## The loop

1. When you've finished a change, start `redpen poll .` in the background (in Claude Code, Bash with
   `run_in_background`). It waits until the user sends a round, prints it, and exits. Carry on or stop; you're
   woken when it exits.
2. Read what it printed. Its exit status says what it is:
   - 0: feedback to act on.
   - 3: the user says it looks good. Answer any notes it has, then stop polling.
   - 2: `--timeout` ran out with nothing sent.
   - 1: something went wrong, said on stderr. If the branch changed, poll again on the branch the user reviews.
3. Answer each note. A note starts `#12 wrong · src/pool.rs:5-6`, then the code it's on and what it says.
   - Fix it, then run `redpen reply . 12 "What you changed"` and `redpen resolve 12`.
   - If you disagree, or it needs the user to decide, run `redpen reply . 12 "Why not"` and leave it open.
4. Start `redpen poll .` in the background again.

## Rules

- Answer every note in a round, even in one line. The user reads your replies under their notes.
- Resolve only what you fixed. Leave open anything you argued with.
- A note's ink says what it is: `wrong` is a real problem, `consider` could be better, `note` is a question or
  remark, and `house` is lasting knowledge about the code.
- A round is handed over once. If you lost one, `redpen notes .` lists every note on the branch with its replies.

## Commands

- `redpen poll [folder] [--timeout seconds]`: wait for the next round on the branch checked out there.
- `redpen notes .`: every note on this branch, open or resolved, with replies.
- `redpen reply . <id> <text>`: answer a note.
- `redpen resolve <id>`: mark a note fixed.
- `redpen note . <path>[:<start>[-<end>]] wrong|consider|note|house <text>`: write a note of your own, on lines as
  the file has them now, for the user to see in Red Pen.
- `redpen tour . '<json>'`: leave a guided tour of your branch for the user before calling `redpen poll .`, with
  `title`, `summary`, `changes` (before -> after shifts), `watch_out`, `skipped`, optional `diagram` (`caption`,
  `nodes` linked to 1-based `stop`s, and `edges`), and `stops` (`chapter`, `path`, `start`, `end`, `title`, `body`,
  `watch_out`) ordered by narrative flow.
- `redpen search <owner/repo#123> <pattern> [path] [-i]`, `redpen files <owner/repo#123> [path]` and
  `redpen read <owner/repo#123> <path>[:<start>-<end>]`: search, list and read a pull request's whole repository at
  its head, from Red Pen's own copy, when a note points at code beyond the diff. In your own clone, read it as you
  always do.
- `redpen definitions <owner/repo#123> <name> [path]`: where a function, method, type or module is defined in a pull
  request's repository at its head. Prefer it to `search` for "where is this defined".
- `redpen checks <owner/repo#123> [name]`: a pull request's checks (CI) on its head; with a failing check's name, what
  it wrote and the end of its log. Use it when asked why CI is failing.
- `redpen open-with [name <owner/repo#123>]`: the user's Open With commands, or runs the one called name in the pull
  request's folder (`.` for Local Changes). Only when they ask to open it somewhere; you can't add commands.
