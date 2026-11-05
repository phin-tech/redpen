# Red Pen

Pull requests waiting on your review, and yours waiting on others

A Mac app in Rust, on [GPUI](https://gpui.rs) and [gpui-kit](https://gpui-kit.com).

```sh
just run
```

Red Pen keeps two lists: the **Review Queue** (pull requests waiting on your review, with team requests apart) and
**Your Pulls** (yours, by whose move it is). [CONTEXT.md](CONTEXT.md) says exactly what each word means.

The first launch opens Welcome, which walks through the lists, signing in and the keys, and offers made-up pull
requests to try them on (both are in the Help menu after). To see only some organizations (only work, on a work machine), name them under the account in Settings; `org:acme`
in the filter bar narrows to one for a while, and a Saved Search keeps that. It signs in to GitHub through `gh` the
first time it runs, refreshes every three minutes, and counts what's waiting on
you in the menu bar. ⌃⌥⌘Space brings it forward from anywhere.

| Keys | |
|---|---|
| `j` `k` | down, up |
| `g g` `G` | top, bottom |
| `↩` | show or hide the preview beside the lists |
| `o` or `g o` | open the pull request in the browser |
| `g r` | open its repository in the browser |
| `y` | copy the link |
| `s l` `s t` `s m` | snooze for 3 hours, until tomorrow, until Monday |
| `s s` | snooze until a time you pick on a calendar or type: `fri 3pm`, `+2h`, `next mon`, `in two weeks` |
| `d` | dismiss until something happens |
| `x d` `x w` `x m` `x x` | exclude the repository for a day, a week, a month, for good (Settings › Excluded Repositories brings one back) |
| `x t` | exclude the repository until a time you pick or type, as `s s` does |
| `u` | undo the last snooze, dismiss or exclude |
| `Tab` | move the keys into the preview (`j` `k` `g g` `G` scroll it) and back |
| `f` | show the pull request over the whole window |
| `b` | show or hide bots' comments in the conversation |
| `m w` `m b` `m t` `m r` | mark waiting for author, blocked, needs testing, reviewed; again takes it off (yours alone, and several at once) |
| `m m` | mark with a word of your own; `m x` takes every mark off |
| `J` `K` | next, previous pull request, even in the preview |
| `Ctrl-d` `Ctrl-u` | scroll the preview by half a page |
| `/` or `⌘F` | filter: `repo:`, `org:`, `author:`, `+label`, `topic:`, `mark:`, `is:` (`is:stacked`, `is:changed`, `is:bot`…), or words; `-` leaves out |
| `Space v r` | group each list by repository (View › Group by Repository) |
| `Space` or `,` | the leader menu: every command in groups, with a panel saying what each next key does |
| `g s` | open the stack on GitHub (`, s l` copies `gh stack link` for it, `, s m` copies `gh stack merge`) |
| `r` | refresh |
| `q` or `⎋` | step out of the preview or sheet, or hide |

## Hooks

Red Pen can run programs of your own when you review a pull request, are asked for a review, or mark, snooze or
dismiss one: to keep a worklog, say. [docs/hooks.md](docs/hooks.md) says how.

## For agents

Red Pen answers the Model Context Protocol from its own binary, reading what it keeps (so it works with Red Pen
closed, as fresh as its last refresh). For Claude Code:

```sh
claude mcp add redpen -- "/Applications/Red Pen.app/Contents/MacOS/Red Pen" mcp
```

Its tools are `review_queue`, `your_pulls`, `following`, `changed` (what's new since you last looked) and
`pull_request` (one in full, with its conversation). The list tools take a `filter` written as in the filter bar.

See [DEVELOPMENT.md](DEVELOPMENT.md) for building, checking and releasing.
