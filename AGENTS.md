# Red Pen

A SwiftUI and AppKit Mac app over a Rust engine. Rust keeps the logic, data, git, Forges and agents; Swift is the shell:
windows, lists, the diff, menus, keys, settings. What's built is `FEATURES.md`; read `CONTEXT.md` before naming
anything. An earlier app in GPUI over the same engine ended at `v0.11.9`: comments that say "the old app" mean it, and
its source is there (`git show v0.11.9:crates/app/src/…`).

## Guardrails

These protect Sam's real data and accounts; each has no exception.

- What you run works on a copy of the data: `.data/` (made by `scripts/run --fresh`) or the throwaway copy
  `scripts/drive` makes. Open `~/.config/redpen/data.sqlite` read-only and only to copy it, with
  `sqlite3 "file:…?mode=ro" ".backup …"`: `Core.open` migrates whatever it's given. Only Sam's installed app
  (`/Applications/Red Pen.app`, his choice) opens `~/.config/redpen` itself; the app picks its folder in
  `Engine.open()` (`REDPEN_DATA`, else none while driving, else `~/.config/redpen`).
- Forge writes (posting a review, comments, merging, any `redpen_forges::act` or `post_review`) are built and
  unit-tested with no network. Run them against a Forge only when Sam asks for that run. Forge reads (refresh, a
  pull request's diff) run only when Sam runs the app himself; drives and tests stay offline.
- Runs stay hidden: use `scripts/drive`. Ask Sam before anything that needs the foreground.
- Commit locally when a slice is done; push nothing.

## Layout

- `ffi/`: the `redpen-ffi` crate. `lib.rs` holds `Core`, one object over a data folder (`data.sqlite`,
  `settings.toml`, `conversations/`), and `FfiError`, and lists the modules: one per area, each with its own records
  and an `#[uniffi::export] impl Core` block. Records are flat and shaped as a view shows them; the core's types stay
  on the Rust side. It builds the app's library and the bundled `redpen` command and MCP server (`src/bin/redpen.rs`), in a
  Cargo workspace of its own.
- `crates/`: the engine, free of UI and tested headless. `core` holds pull requests, the database (a change to its
  tables is a new step at the end of `MIGRATIONS`, never an edit to a released one), local git and agents; `forges` asks
  GitHub and Gitea; `mcp` is the tools and commands agents use.
- `Sources/App/`: the app. Each file opens with a doc comment saying what it is. The ones the rest hang on:
  `AppModel.swift` (state, and `Engine`, which makes every `Core` call off the main thread with `@concurrent`),
  `Views.swift` (the window: `RootView`'s split view, the one `.toolbar`), `DiffView.swift` (the diff, one
  `NSTableView` drawing its own rows), `Commands/CommandList.swift` (every command), `Driver.swift` (scripted runs,
  each slice's steps in a `Driver<Area>.swift`).
- `scripts/build` prints the app's binary, and only when the build worked. `scripts/run` runs it on `.data/`, with
  `REDPEN_BINARY` (the `redpen` the build makes) serving the agent its tools on the same copy.
- `scripts/drives/<slice>.sh` prints a slice's drive steps (given the appearance and the repo), and `scripts/check`
  runs the lints, tests and build, then every drive hidden in light and dark, logs in `build/drives/`. The clones
  drives read are made by `scripts/look-fixture`, `notes-fixture` (both by `check`) and `local-fixture` (by the
  `rounds` and `conflicts` steps).

## A slice

A **slice** is one group or row of `FEATURES.md`, built end to end: its Rust in a new `ffi/src/<area>.rs`, its Swift
in new files under `Sources/App/`, a `Driver` step if it needs one to be checked. A slice adds files; to an existing
file it adds only what wires it in (a `mod` line, a re-export, an `Engine` method, a menu item, a `case`). Shared
files (`lib.rs`, `AppModel.swift`, `Views.swift`, `RedPenApp.swift`, `project.yml`) change in the smallest way that
works, so slices merge cleanly.

- Driver steps go in a file of the slice's own (`Driver<Area>.swift`, as `DriverAgent.swift`), reached from
  `Driver.run` by one `case` on a prefix.
- Commands: everything the app does from a menu, a key, a row's menu or the palette (⌘K) is an `AppCommand` in
  `Sources/App/Commands/CommandList.swift`'s `AppCommands.all`, which makes the menus (`CommandViews.swift`), as
  the old app's `COMMANDS` did. Don't write a menu `Button`; add a command:
  - an `id` of its menu's word and what it does (`pull.snooze-later`), its `name`, and its `place` (menu, section,
    submenu), in its menu's order in the list;
  - a `key` that `KEYS.md` says is free, added there; `keywords` the palette finds it by;
  - `isEnabled` (and `title`, `isOn`, `isShown` if it changes) and `run`, each given a `CommandContext`. `run` finds
    what it acts on there when it runs (`context.pull` is the clicked row, else the selected one), never in anything
    kept from when a menu was drawn: SwiftUI draws a menu bar item again only when its menu opens, so a captured
    `PullRow` goes stale. A button elsewhere that does the same is a `CommandButton`, or calls `AppCommands.run`.
  - The Pull Request and Changes menus' commands, and any marked `windowBound`, run only while the main window has
    the keys (`CommandContext.windowReady`): not from Settings, a sheet or the palette's field, where their keys mean
    something else. Refresh, Go, the diff's moves and the Agent's run from anywhere.
  - `scripts/drive light "commands; shortcuts"` fails on a menu item that isn't a command, a command not in its menu,
    a key that differs between them, or an id or key used twice; give it a state where your command shows.
- Rust: `cargo fmt`, `cargo clippy --all-targets` with nothing reported, and a test for every exported call against
  `Core::in_memory()`, named as a sentence saying what it does.
- Swift 6, strict concurrency. Native parts first: `List`, `Table`, `.searchable`, `.inspector`, `Settings`,
  menus from `AppCommands`, `UndoManager`, system colours. Everything reached by mouse is also a menu item.
- Comments say why, in plain sentences.

## Done

A slice is done when every line here holds, and its report names any that doesn't:

- `cargo clippy --workspace --all-targets` and `cargo test --workspace` pass with no warnings, at the top for the engine
  and in `ffi/` for the app's crate.
- `scripts/build` prints a binary.
- The slice has a drive, `scripts/drives/<slice>.sh`, exercising it with `expect-…` checks, and `scripts/check`
  passes with it: every other slice's drive still passing. Its shots in `light` and `dark`
  (`shot build/shots/<name>-light.png`) have been looked at, at the window's real size.
- `FEATURES.md`'s row says `Built`, with how it was checked.
- It's committed.

## Gotchas

- `Text` and `Image` clash with swift-markdown's types in a file that imports `Markdown`: write `SwiftUI.Text`.
- A SwiftUI `List` made before its rows arrive keeps one line's height per row; `QueueList` waits for the first load.
- A button's `keyboardShortcut` arrives through `performKeyEquivalent`; the driver's `key cmd-…` sends it that way.
- A hidden run's app is never active, so it has no key window: SwiftUI's own key handling (`onKeyPress`,
  `onDeleteCommand`, `@FocusedValue`) does nothing in a drive. Menu shortcuts and AppKit views' `keyDown` do
  work. Check SwiftUI key handling in the foreground run Sam allows, listed in `KEYS.md`.
- `REDPEN_FOREGROUND=1 scripts/drive …` runs in front, with Sam's OK: the script asks LaunchServices to bring the app
  forward (an app can't activate itself), and keys go through `NSApp.sendEvent`, as a keystroke does. `app-state`
  says whether it worked.
- SwiftUI brings the menu bar's items up to date only when a menu opens, so an item's closure keeps what it was drawn
  with: a key can act on the row selected before. Commands look up their target as they run, and
  `CommandMenus.refresh` does what opening every menu would before each ⌘ or ⌃ key reaches them (and in the driver's
  `key`), so an item's dimming and title are current when its key is pressed, hidden runs included. `menu-dump` opens a
  menu's contents as clicking it would.
- `scripts/live` is the only way a run reaches a Forge: an empty data folder given one Account
  (`gh`'s on GitHub), reads opened by `live-check` once it has seen no other, and writes
  only to the sandbox repository (`sam-phinizy/redpen-sandbox`), since a refresh lists the
  Account's real pull requests too. Ask Sam before a live run.
- Hidden captures show no vibrancy: the sidebar draws black. That's the capture, not the app.
- A hidden run's windows must stay off every screen, or they flash on Sam's: macOS keeps an edge of a titled window
  on screen and SwiftUI moves the main window back as its content resizes. `Driver.keepOffScreen` and `DriverWindows`
  make every window see-through and put it back off screen before it's drawn; a step that opens a window checks it
  with `expect-ui-offscreen` (or `expect-conflicts-offscreen`).
- `REDPEN_EXAMPLES` being set at all runs the made-up pull requests: set it only for that run.
- SwiftUI rebuilds a window's whole toolbar whenever the view declaring `.toolbar` draws again, which made keying
  through the lists slow. The toolbar is declared once, on `RootView`, and its items are views that read the model
  themselves; the split view's columns are views of their own, so a selection doesn't redraw the root. Keep new
  toolbar items there. `time-redraw <select|show|checks|resize|nothing> <n>` (`DriverPerf.swift`) times a redraw.
- An undoable action registered after an `await` joins whatever undo group the event left open; register through
  `registerUndo(name, undo:, redo:)` (`Reviewing.swift`), which closes each in a group of its own.
- A generated Swift name can clash with one of ours: the generated `Core` methods are called through `engine.core`.
