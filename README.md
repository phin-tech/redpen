# Red Pen

Pull requests waiting on your review, and yours waiting on others

A Mac app in Rust, on [GPUI](https://gpui.rs) and [gpui-kit](https://gpui-kit.com).

```sh
just run
```

Red Pen keeps two lists: the **Review Queue** (pull requests waiting on your review, with team requests apart) and
**Your Pulls** (yours, by whose move it is). [CONTEXT.md](CONTEXT.md) says exactly what each word means.

It signs in to GitHub through `gh` the first time it runs, refreshes every three minutes, and counts what's waiting on
you in the menu bar. ⌃⌥⌘Space brings it forward from anywhere.

| Keys | |
|---|---|
| `j` `k` | down, up |
| `g g` `G` | top, bottom |
| `o` or `↩` | open in the browser |
| `y` | copy the link |
| `s l` `s t` `s m` | snooze for 3 hours, until tomorrow, until Monday |
| `d` | dismiss until something happens |
| `u` | undo the last snooze or dismiss |
| `r` | refresh |
| `q` or `⎋` | hide |

See [DEVELOPMENT.md](DEVELOPMENT.md) for building, checking and releasing.
