# Keys

The keyboard follows the Mac's own conventions: every command is in a menu with its key, so Help's search finds it,
and lists, sheets and text use the standard keys. `scripts/drive light shortcuts` prints every menu key and fails on
one used twice, and `scripts/drive light commands` fails on a menu item that isn't a command of
`Sources/App/Commands/CommandList.swift` or a key that differs between the two. Every key below that's a menu item's
is a command's `key` there; add a key by adding it to its command.

| Key | What | Checked hidden |
|---|---|---|
| ⌘K | Command Palette… (View): ↑ ↓ choose, Return runs, Escape closes, `#` for pull requests | ⌘K and the palette's keys foreground; `palette…` steps hidden |
| ⌘O | Open Local Changes… | yes |
| ⇧⌘O | Review a Pull Request… (File): Return picks, Escape cancels | `commands` holds it to its item; Return and Escape in the sheet foreground |
| ⌘R | Read the lists again (Refresh, once it fetches) | yes |
| ⌃⌘1 … ⌃⌘6 | Go to Everything, Review Queue, Team Requests, Your Pulls, Following, Picked | yes |
| ⌥⌘↓ / ⌥⌘↑ | Next / previous pull request, wherever the focus is | yes |
| ↓ ↑ | Move through a list (the list's own) | foreground |
| ⌘F | Find pull requests | foreground |
| ⌥⌘O | Open in browser | not run: it opens the browser |
| ⇧⌘C | Copy the branch name | foreground |
| ⌘C | Copy the selected pull request's link (in the list) | foreground |
| ⌥⌘1 / 2 / 3 | Snooze 3 hours / until tomorrow / until Monday, the row selected when the key is pressed | foreground (`bug` drive in the report) |
| ⌥⌘4 | Snooze Until… (calendar, presets, typed time) | foreground |
| ⇧⌘R | Refresh This Pull Request (Pull Request menu) | `commands` holds it to its item; `lists2-refresh-pull` runs it on a fixture |
| ⌃⌘M | Mark… (Pull Request › Mark) | `commands` holds it to its item; `lists2-marking` opens it |
| ⇧⌥⌘↑ / ⇧⌥⌘↓ | Up / Down the Stack (Go menu) | `commands` holds it to its item; `lists2-stack` runs it |
| ⌘⌫, or ⌫ in the list | Dismiss until something happens | not by a drive: the driver's ⌘⌫ reaches no menu item, hidden or in front (its Delete isn't matched to the item's backspace), so this wants a real keystroke |
| ⌘Z / ⇧⌘Z | Undo / Redo a Snooze or Dismiss | yes (through the undo manager) |
| ⌥⌘I | View › Show or Hide the Tour (the inspector, and the toolbar's Tour toggle) | yes |
| ⌃1 … ⌃9 | Go to Saved Search 1 to 9 | `commands` (each Saved Search's slot is a command, `go.search-1`…) |
| ⌥⌘S | Save Search… | foreground |
| Space, Return in the search field | Make a whole filter (`repo:x`) a token | foreground (drive sets the text: `lists-type`) |
| ⌃⌘S | Show or hide the sidebar | system |
| n, Return | Note on the selected line of a diff | yes |
| ⌘Return / Escape | Add the note / cancel it | yes |
| ⌃⌘↓ / ⌃⌘↑ | Next / previous change in the diff (View menu) | yes |
| ⌃⌥⌘↓ / ⌃⌥⌘↑ | Next / previous file in the diff (View menu) | yes |
| j / k, ⇧J / ⇧K | Next / previous change, next / previous file, in the diff | yes |
| ⌃⌘W | Hide Whitespace (View menu) | through the model, as the item does |
| ⌃⌘B | Side by Side (View menu) | `commands` holds it to its item; `look-split` through the model |
| ⌃⌘A | Show Whole Files, once a clone gave them (View menu) | `commands` holds it to its item; `look-whole` |
| ⌃⌘N, or ⇧S in the diff | Show Only What's New since you last looked, or everything (View menu) | ⇧S yes, as a key sent to the diff; ⌃⌘N `commands` |
| Click, Return or n on a fold | Show the unchanged lines folded there | Return yes (`look-select-fold`, `key return`); the click's action through `look-unfold` |
| ⌘C / ⌘A in the diff | Copy the selected text (or lines), select the file's text | sent to the diff; the menu's key needs the foreground |
| Escape in the diff | Clear the selected text | yes |
| Drag, double, triple click | Select text across lines, a word, a line | yes, as events sent to the diff's view |

| ⌘T | Keep in a Tab (the row's menu, Pull Request) | yes (`expect-ui-tabs`) |
| ⇧⌘W | Close Tab (Pull Request menu) | `commands` holds it to its item; `run-command tab.close`. The driver's ⇧⌘W is taken by the menus yet closes nothing (cause not found), so the key wants the foreground |
| ⇧⌘] / ⇧⌘[ | Next / previous tab (Go menu) | yes |
| ⌘= / ⌘- / ⌘0 | Bigger, smaller, actual-size text (View menu) | yes (`expect-ui-text`) |
| j k, G, g g, o, y, s l/t/m, d, u, r, /, a, c, i, ⇧C, q, v, w, n, ] [, g 1…9, x… m… | Single keys in the lists, as the GPUI app's (`SingleKeys.swift`); never in a text field, sheet, palette or tour; off in Settings › General | through the router (`key` steps, `ui-focus`); the real NSEvent monitor needs the foreground |
| x, e, p, ⇧D, ⇧V, t, a in the diff | Viewed, resolve, promote, delete, validate, tour, ask (j k ⇧J ⇧K n ⇧S r ⇧E stay the diff's own) | `x` yes; the rest map to commands (`ui-keys-check`) |
| Space | The leader menu: a panel of groups (p, c, q, x, s, v, t, g, /, f, m, r, :, h), Delete back, Escape closes | yes (`expect-ui-leader`) |
| Return / ← → / Escape on a guide's card | Next, back, end | foreground (`ui-guide-next`/`-back`/`-end` hidden) |
| Return in Welcome | Continue, Done | foreground (`ui-welcome-step` hidden) |
| ⌘L / ⌘. | Ask the Agent… / Stop Answering | `commands` holds it to its item |
| ⌥⌘A, ⌥⌘0 | Show or Hide the Agent; switch its conversation between the pull request and all | `commands` holds it to its item |
| ⌃⌥⌘1 … ⌃⌥⌘5 | The first five prompts about the selected pull request (Ask) | `commands` holds it to its item |
| ⌘1 / ⌘2 / ⌘3 | Show Description / Changes / Checks | `commands` holds it to its item |
| ⌥⌘N, ⌥⌘E, ⌥⌘P, ⌥⌘⌫ | Add Note, Resolve or Reopen Note, Add to or Leave Out of Review, Delete Note | `commands` holds it to its item |
| ⌃⌥1 … ⌃⌥4 | Ink: Wrong, Consider, Note, House Note | `commands` holds it to its item |
| ⌥⌘V | Mark File Viewed | `commands` holds it to its item |
| ⌃⌘R, or r in the diff | Reply… to the selected note, or Answer the Comment… selected | `commands` holds it to its item; `r` yes, as a key sent to the diff |
| ⌃⌘E, or ⇧E in the diff | Edit Note… | `commands` holds it to its item; `E` yes, as a key sent to the diff |
| ⌥⌘P on an Answer | Post Reply (the item Add to Review becomes) | `commands`; refused as driven |
| ⌃⌥⌘V | Validate the Comment… (Changes; the GPUI app's ⇧V, a single key the native diff doesn't take) | `commands` holds it to its item; `ai-validate…` steps |
| Return in a tour stop's box | Ask the agent about that stop | `ai-tour-ask` sends as it does |
| ⌃⌘] / ⌃⌘[ | Next / Previous Conflict (Changes › Conflicts) | `commands` holds it to its item |
| ⌃⌥⌘← / ⌃⌥⌘→ | Keep Current / Keep Incoming, for the conflict shown | yes (`key ctrl-opt-cmd-left` in the `conflicts-` drive) |
| ⌃⌥⌘B, ⌃⌥⌘E | Keep Both; Edit the Lines… | `commands` holds it to its item; `run-command` |
| ⌃⌥⌘P | Apply the Agent's Resolution | `commands` holds it to its item; `run-command` |
| ⌘S | Save and Stage the File (conflicts) | yes (`key cmd-s`) |
| ⌥⌘Return | Finish the Merge / Apply and Continue (conflicts). ⇧⌘Return would read better, but the menus give it to ⌘Return's Send a Round | yes (`key opt-cmd-return`) |
| ⌘Return | Review… in a pull request's changes, Send a Round… in Local Changes (Add the note while one's being written) | `commands` holds it to its item; `run-command changes.review` in the `round-` drive |
| ⌃⇧1 … ⌃⇧9 | Open With your first nine commands (Pull Request › Open With) | `commands` holds it to its item; `shell-open-with` runs one |
| ⌃⌥⌘Space | From any app: bring Red Pen Native forward (`hotkey` in the settings file, Settings › General; not a menu key) | registering a stand-in key and its handler are (`shell-hotkey-register`, `shell-hotkey-press`); a real press needs the foreground |

"Foreground" rows are SwiftUI key handling, which needs the app active; they wait for a run Sam allows.
