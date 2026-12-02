# Red Pen

Red Pen is a macOS app in Rust. `crates/core` (`redpen-core`) holds everything that isn't UI and is tested
headless; `crates/app` is the GPUI front end. Read `CONTEXT.md` before naming anything.

## Where things are

- `crates/app/src/commands.rs`: every Command, in `COMMANDS`, and the ones any window runs. `view.rs` runs the main
  view's own and hands it the rest. `shortcuts.rs`: keys. `menus.rs`: the menu bar, which the command palette
  (`palette.rs`, ⌘K) lists too. Tests hold every menu item and key to `COMMANDS`, and every Command to having a case in
  a `run` and a place in a menu or a key. The palette is Typecase's (`typecase::palette`); in the main window `#`
  lists its pull requests too, from `MainView::palette_pulls`.
- `view.rs`: the main window: a sidebar of Places and Saved Searches (`sidebar.rs`; ⌥⌘S, `sidebar_hidden` in
  `state.toml`, giving way in a narrow window or to the open changes), then three columns as rounded panels on the
  sidebar's colour, as Typecase's shell draws them
  (`typecase::shell`; the look is `DESIGN.md` in the typecase skill): the queue (the filter and the lists, its width kept as `queue_width` in
  `state.toml`), the selected pull request's description, changes or checks, switched between by the segmented `Showing` switch over
  that column (`i`, `c`, `⇧C`; the checks are `Queue::want_checks`, asked again each time they're shown), and the Agent
  panel, a panel of its own beside it or, with `agent_floating` in the settings file (Settings › Agent, `agent.float`),
  Typecase's floating panel over the pull request's column, or over the diff below the changes' heading
  (`ChangesView::set_floating_agent`), sliding out before it's gone (`agent_leaving`). The panel's header button
  switches it (`AgentSetup::on_place`), and hidden while floating it leaves Typecase's `pill` in the corner. Docked,
  it's `Place::edge(false)`, its rounded panel being its edge, and it's outlined while `has_focus`. The open
  changes have the window: the queue and sidebar step aside until Escape, unless ⌘B asked for the queue beside them
  (`queue_beside_changes` in `state.toml`, kept for next time), and even then a window too narrow for all three
  (`CHANGES_LEAST`) gives them the queue's place. Clicking another row with the queue beside the changes shows that
  one's changes; a note being written keeps its tab. The pull request
  and the Agent panel are under a strip of Tabs (`Tab`), each with its own description or changes, scroll and panel;
  the active one's are in `MainView`'s own fields, the rest `Parked`. One tab isn't kept and follows the selection
  (`follow_tab`), and isn't drawn: the strip shows only tabs opened on purpose, with a double click, ⌘-click, ⌘Return,
  the row's menu (`row_menu`) or `tab.keep`. Writing a note in its changes keeps it too, so nothing's lost. Kept tabs are in
  `state.toml` (`OpenTab`). Escape and `q` step back (`view.back`) and do nothing with nothing open; ⌘H hides.
- `settings.rs`: the Settings window (⌘,), over `redpen_core::Settings`, a TOML file in `~/.config/redpen`, beside
  the database (`data.sqlite`). The window is Typecase's `SettingsFrame`: a sidebar of `Section`s and a search box,
  each section a page of gpui-kit setting groups. A new setting is a `SettingItem` in `page`, drawn with `draw` from
  the view's state, given `keywords` for the search box and, with `resets`, a way back to its default. Its control is
  a `Switch` for on or off, Typecase's `Choice` (a pop-up) for one of several, or its `FontPicker` for a font, never a
  row of radio buttons. `open_at`
  opens on a section; otherwise Settings opens on the one shown last (`settings_section` in `state.toml`).
  `restore.rs` puts the main window back where it was (`state.toml`, beside the settings).
- `language.rs` and `locales/app.toml`: the language, and translations keyed by the English text.
- `crates/core/src/database.rs`: SQLite, with migrations; `crates/app/src/database.rs` opens it.
- `login_item.rs`: Open at login, in Settings.
- `menu_bar.rs`: the menu bar extra and its shortcut (`hotkey` in the settings file).
- `about.rs`: About, and Keys (⌘/), which lists every key by its menu. `logging.rs`: `tracing`, to stderr and
  `~/Library/Logs/tech.phin.redpen/`; `crash.rs` writes a report there on a panic and says so at the next launch.
- `opened.rs`: `redpen:` links. Each target is something a web page may ask for, since one can.
  `theme.rs`, over Typecase's shared themes: the look, which follows the appearance and text size set there.
- `welcome.rs`: Welcome, shown once at a first launch with no Accounts (`welcomed` in `state.toml`) and from the Help
  menu. The window, stepper and key list are Typecase's `welcome`; the steps' words are here. Its examples are
  `view::open_examples`: a window over `queue::examples`, made-up pull requests with a database of their own in memory,
  so nothing done to them is kept.
- `guides.rs`: Take a Tour (`app.tour`) and Help › How To (`guide.review`, `.triage`, `.local`, `.agent`), each a
  `Guide`: Typecase's `tour::Tour` over the made-up pull requests (`view::open_guide`). A guide's steps point at
  `.tour_target(…)` names drawn in `MainView` and `ChangesView`, and say what the window needs for them (`Setup`: a
  row selected, the changes open). Local and Agent can't run on made-up pull requests, so their steps are cards only.
  While a tour runs the view's key context is `Tour`, so Return and Escape are the tour's and not the lists'; a
  `Setup` mustn't move focus, which the tour holds.
- `picks.rs`: Review a Pull Request… (⌘⇧O, `queue.pick`), for one that asks nothing of you, by `owner/name#12` or its
  address (`redpen_core::pull_to_pick`), a copied one filled in. It's kept per Account in the database (`picked`),
  fetched with the rest by its number (`redpen_forges::fetch_pick`), and listed under Picked until it's merged or
  closed, or dismissed, which puts it back.
- `apps.rs`: your other apps on this Mac (Corkboard, Microfiche), found through `typecase_agent::discovery`: Red Pen
  announces its server and `redpen` command as it starts and reads theirs; the agent gets the tools of those you've
  allowed (`[apps]` in the settings file), asked about at launch (`typecase::found::ask`), at the top of the Agent panel
  and in Settings › Apps, a section of its own (`Section::Apps`, Typecase's `apps_settings`).
- `open_with.rs`: Open With (`open.with-1`…`9`, Pull Request › Open With, `g 1`… in the lists, and ⌘K by each
  one's name): your commands from `[[open_with]]` in the settings file (`name`, `command`, `login`;
  `redpen_core::open_with`, checked as it's run), run by `/bin/sh -c` with your login shell's PATH
  (`typecase_agent::path::search_path`), or with `login = true` by `$SHELL -l -c` as hooks are. They run in the pull
  request's folder (a clone of yours with its head commit, not checked out at it, else its Repository Copy) or the
  open Local Changes' clone, told about it in `REDPEN_FOLDER`, `REDPEN_REPO`, `REDPEN_NUMBER`, `REDPEN_TITLE`,
  `REDPEN_URL`, `REDPEN_BRANCH`, `REDPEN_BASE`, `REDPEN_HEAD` and `REDPEN_NAME` (`repo#12`). One still running after
  a few seconds, such as an agent, is left to run. Settings › Reviewing › Open With lists them, with Remove, and
  adds one from `open_with::examples` (Herdr, herdr-core, Terminal, Ghostty, Zed…). The agent has them too: the
  `open_with` tool and `redpen open-with [name pull]` (`crates/mcp/src/open_with.rs`, told where the settings file is
  by `configure_open_with` as the binary starts) list them and run one by name, never a command of the agent's own;
  a specialist can't.
- `pull_actions.rs`: what's done to a pull request on its Forge (`pull.*`, Pull Request › On the Forge, `Space p c`):
  close with a note, reopen, comment, approve or ask for changes (`post_review` with no lines), merge (squash, merge,
  rebase) or merge when it's ready, bring up to date with its base, ready for review or a draft again, ask for
  reviewers, add or take off labels. `redpen_forges::act` (`crates/forges/src/actions.rs`) asks the Forge: GitHub's
  REST API, and its GraphQL for drafts and auto-merge; Forgejo and Gitea, whose drafts are a `WIP:` title. Each asks
  for what it needs in a dialog, or before a merge, a confirmation, then refreshes that pull request
  (`Queue::refresh_one`, also `r` in the lists).
- Sorting and grouping are filter words, so a Saved Search keeps them: `sort:` (`opened`, `updated`, `repo`, `author`,
  `title`, `number`; `-sort:` or `sort:-x` the other way round) and `group:` (`repo`, `org`, `author`, `label`,
  `mark`, `none`), read into `Narrow::sort` and `group` and applied by `Lists::arranged`. With no `group:`, View ›
  Group by Repository decides (`MainView::group`).
- `marks.rs`: Mark… (`m m`), for a word of your own; marks are kept in the database, several to a pull request.
- `agent.rs`: the Agent panel (`a`, ⌘⇧A), which is Typecase's (`typecase::agent`, over the `typecase-agent` crate),
  set up for Red Pen: a conversation per pull request, the agent chosen in Settings, run in
  `~/Library/Caches/tech.phin.redpen/agent` with a `redpen` link on its `PATH`, and conversations kept in
  `conversations/` beside the settings. Its part of Settings is Typecase's too (`typecase::agent_settings`). Its tools are `redpen_mcp`'s, and any MCP servers of yours (`[[mcp]]` in the settings file, pasted in as JSON in
  Settings › Agent), as an MCP server or as commands (`redpen queue`,
  `redpen diff owner/repo#1`); what it's told is `redpen_core::agent::prompt`. Past the diff, `search`, `files` and
  `read_file` (`redpen search`, `files`, `read`) read the whole repository: Local Changes in their clone, a pull
  request in its Repository Copy (`redpen_core::copies`: a shallow store per repository in
  `~/Library/Caches/tech.phin.redpen/repos`, fetched with the Account's token in git's environment, and a folder per
  pull request at its head, made under a lock and renamed into place, since the app and `redpen mcp` are separate
  processes). Searching and walking are ripgrep's crates in the process (`redpen_core::tree`), not `rg`. `definitions`
  (`redpen definitions`, `redpen_core::definitions`) parses only the files that mention the name with tree-sitter's
  tags queries, for the grammars that ship one (Rust, Go, Python, JavaScript, TypeScript, Swift). `checks`
  (`redpen checks`, `redpen_forges::checks`) asks the Forge for each check on the head and, for a GitHub Actions
  job, its log, trimmed to the errors and the end; Forgejo and Gitea give statuses only.
- Prompts (`redpen_core::prompts`): messages to the agent kept under a name, Red Pen's own (`BUILT_IN`, written for its
  tools) and yours from `[[prompts]]` in the settings file (the first nine as `ask.own-1`…, ⌥⌘1…). Each is about the
  pull request you're looking at or the whole queue, and `view::ask_prompt` sends it at once in that conversation.
  They're under Pull Request › Ask the Agent, Ask in the changes' heading, `Space q`, and the Agent panel's `/` menu
  (`/review`, yours by name: `prompts::slash`).
- `redpen track owner/repo#1` (`track_command`, same file): picks a pull request that asks nothing of you, as Review a
  Pull Request… does, so `redpen review` can be asked about it; it refuses to run under an agent. It brings a merged or closed one too (`fetch_pick_closed`), for reviewing after
  the fact.
- `redpen review owner/repo#1` (`crates/mcp/src/review.rs`): one of the prompts (`--prompt risks`; `review` unless
  named) answered with no window by the agent chosen in Settings, run by `redpen_core::headless` as the panel runs it,
  in the panel's folder (`agent::folder`) and the pull request's conversation, so its notes are on the diff and its
  answer in the panel. `--queue [filter]` asks about each pull request in the Review Queue not yet asked at its head
  (`prompted` in the database), one run at a time, for cron. It refuses to run under an agent (`REDPEN_AGENT`). The
  panel reads a conversation's file once, so an answer added while it's open shows after a relaunch.
  `--specialists` asks several agents at once (`AT_ONCE` at a time), each about one kind of problem in a copy of the
  data (`redpen_core::sandbox`), reporting with `report_finding`; a collector checks them and posts the notes, and
  what they came to is added to the conversation (`record`). Every agent is held to `redpen_core::agent::BAR`.
- `specialists.rs`: Review It with Specialists (`ask.specialists`, `Space q p`), that run from the app on a thread of
  its own, one at a time across every window (a `Global`), with `ask.stop-specialists` (`Space q x`) and quitting
  stopping it (`Reviewer::stop`). The Agent panel's `/` menu has both as well, `/specialists` and `/stop-specialists`
  (`specialists::SLASH`). Which specialists there are is `redpen_core::specialists`: Red Pen's (`BUILT_IN`), turned off
  or changed, and yours added, by `[specialists]` and `[[specialist]]` in the settings file, with each one's agent and
  model and how many run at once. `plan` checks them, since they're read leniently so a mistake can't stop the
  settings file being read; Settings › Agent lists them, or what's wrong.
- `validate.rs`: Validate the Comment… (`changes.validate`, `⇧V`, and a button on each note and review comment), for a
  pull request's changes. A dialog chooses the agent, model and effort (what `typecase_agent::offered` says it has;
  the last choice is `validator` in `state.toml`), and `redpen_mcp::validate` asks it, in a copy of the data, whether
  the comment is right (`redpen_core::validate`: Confirmed, Doubtful or Wrong). Its verdict is a note under the
  comment, which stays in Red Pen unless promoted, and is added to the pull request's conversation. Not for made-up
  pull requests (`Queue::made_up`), whose data the agent can't read.
- `changes.rs`: a pull request's changes (`c`), with notes in ink (`redpen_core::notes`), the Forge's review
  comments, and House note files from `docs/house-notes/` (`redpen_core::house`) on their lines. Notes promoted (`p`)
  go in your review (⌘Return), posted through `redpen_forges::post_review`; `⇧S` shows what's new since you last looked.
  The file list groups files under their folders (`grouped`; the diff is sorted to match, and `z` folds one), and
  `x` marks a file Viewed (`viewed` in the database, with `redpen_core::diffs::fingerprint` of its part of the diff,
  so it's unmarked when that changes), which folds it in the diff and counts toward "n of N viewed". Each file's
  heading has Viewed, copy path, split and whitespace (`w`, `whitespace_hidden` in `state.toml`,
  `diffs::ignore_whitespace`). Once the files at the head can be read, Local Changes' from their clone and a pull
  request's from a clone of yours that has its head commit (`clones.rs` over `redpen_core::clones`: found under the
  folders in Settings › Reviewing, `clones` in the settings file, and read with `git show`; nothing is fetched),
  `diffs::widen` fills in the whole of each file, so the kit's folds can show more around a change
  (`changes.whole-files` shows all of it); the swap keeps your place (`replace_files_in_place`, vendored).
- `base_compare.rs`: Compare with the Base (`changes.compare-base`, ⇧B, On the Diff), in place of the diff: in each
  file both the branch and its base have changed since the branch left it, the base as it is now, the file as merging
  the branch in now would leave it, and the branch, as the merge view lays them out (`conflicts::merge_items`), with
  each conflict coming between them. `]` and `[` step through those files. `redpen_core::base_compare` merges each
  with `git merge-file -p` from copies, so nothing in the clone changes; it reads Local Changes' clone as it is, or a
  pull request's head in a clone of yours, against `origin/<base>` as that clone last fetched it, never fetching.
- `overview.rs`: the strip beside the diff marking every change (added, removed, changed) and the part on screen, as
  JetBrains marks them by its scrollbar; a click goes there. It reads the vendored kit's `DiffState::overview`.
- `annotate.rs`: Annotate (`changes.annotate`, ⇧A, On the Diff): who last changed each line and how long ago, in the
  vendored kit's line-info lane (`Diff::line_info`), the commit on hover. `redpen_core::blame` runs `git blame` in the
  clone Compare with the Base uses, the working tree for Local Changes, so lines not committed say so.
- `history.rs`: the Log (`changes.log`, ⇧L, On the Diff), in place of the changes: the clone's commits with the
  branches drawn as a graph, newest first, the selected one's message and changes beside them (`j`, `k`), and a box
  filtering by words, `author:` and `path:` (no graph while filtered, as the commits have gaps). Every branch for
  Local Changes; a pull request's head and base. `redpen_core::history` reads `git log` a page at a time and lays out
  the lanes (`graph`).
- Local Changes (⌘O, `local.open`): a branch in a clone reviewed before it's a pull request, in the same changes view
  (`changes::Subject::Local`), read with `git` by `redpen_core::local`. Its notes never go to a Forge
  (`docs/adr/0002-…`); ⌘Return sends a Round (`redpen_core::rounds`) to the agent writing it, which `redpen poll`
  hands over. `redpen skill` is the skill telling an agent so (`crates/mcp/src/skill.md`).
- Agent tours: an agent offers one with `start_tour` (`redpen tour`), stops on lines of a pull request's diff or of
  Local Changes, kept in the database (`redpen_core::tours`) because the agent's MCP server is another process. It's
  kept while the head commit is the one it was made on (new commits end it), and replaced when the agent makes another.
  `changes.rs` shows it as a card floating over the diff (`tour_card`), once it's asked for: an unseen
  one puts nothing over the diff, only marks the Tour button with its stops (`fresh`), and its diagram waits for the
  tour to start. Then it goes stop by stop (`t`,
  `⇧T`, Escape puts it away), scrolling the diff to each stop; the Tour button in the heading brings it back or, with
  none, asks the agent for one, and each stop has a thread under it in the card: you ask in its box (a message to the agent, only for pull requests), and the agent answers with `tour_reply`, kept with the tour (`tour_thread`) and gone with it. The card floats beside
  the stop's lines (`anchored_stop`), following them as the diff scrolls and sticking to the top or bottom edge when they
  leave the view, or is a row pinned under them, as `cards` in Settings says (`drops_in`). Floating needs `line_bounds` and a
  scroll notification, which the vendored kit has (`vendor/`, every change marked `REDPEN:`).
- Showing kinds on the diff: `Layer` in `changes.rs` (notes, the forge's comments, House notes, the tour's pinned stop)
  is hidden or shown from the On the Diff menu in the changes' heading (with side
  by side and whitespace, so the heading stays short), the View menu and the leader (`Space v n/f/h/t/a`), for the
  open changes only. A hidden kind is left out of `marks`, so it's out of the notes keys' way too.
- The change keys (`j`, `k` in the changes) select the change they move to (the kit's `change_group`), so it shows
  where they are and `n` notes on it; with nothing selected, `n` notes on the file being read (`top_file`).
- Notes, the forge's comments and House notes on a diff are blocks under their lines, or with `cards` in
  Settings floating, a marker in the gutter each (`render_gutter_marker`), the one moved to (`]`, `[`, or a click) floating beside
  its lines as a card (`mark_card`, placed by `card_place` like the tour's), which Escape puts away. Both floating
  cards have a grip to drag them by (`Floating`, `drag_card`); the offset is kept, so they still follow their lines, and a
  double-click on the grip puts the card back. A mark on a whole
  file has no line to float beside, and keeps its block. Floating where there's room, the default, a card that would
  cover code below its lines goes under them instead (`drops_in`, measured with `notes::rows_from`).
- Links the agent writes in the Agent panel: `redpen:note/12` (a note, `redpen_core::notes::link`) and
  `redpen:diff/owner/repo/123/src/pool.rs:11-14` (lines of a pull request's diff, `lines_link`, `@old` for removed
  lines). `view.rs` opens the changes at them (`reveal_note`, `reveal_lines`); the prompt and the `diff` tool tell the
  agent the format. They only move around Red Pen, so unlike the `redpen:` links a web page may open (`opened.rs`),
  they come from the panel alone.
- `cli.rs`: installs the `redpen` command (a link in `~/.local/bin`, `redpen_core::cli`) and the skill, from Settings
  or the Red Pen menu.
- `hooks.rs`: runs the Hooks in `hooks.toml` (`docs/hooks.md`); `redpen_core::hooks` tells what's new at each
  refresh (`Watch`) and what a hook is given.
- `update.rs`: Sparkle, which only the released app carries; Check for Updates… and Settings ask it.
- `extensions/browser`: Open in Red Pen, a browser extension (Chrome, Brave, Firefox) putting a button on GitHub pull
  requests that opens `redpen:pull/<its address, escaped>`. `just extension` tests and zips it.
- `DEVELOPMENT.md`: building, checking, CI, releasing.

## Done

The change is done when these pass, and your report names any you did not run:

- `just check`, always: formatting, clippy and every test.
- `just lint` for a new dependency: its licence has to be in `deny.toml`.
- `just shot`, looked at in light and dark, for anything visible.
- `just release-check` for changes to `release.toml` or `scripts/release`.

Write test names as sentences saying what the app does. Comments say why, in plain sentences.

## Seeing the GUI

The maintainer works alongside you, so GUI runs stay hidden and leave focus alone. Ask before any run that needs the
foreground.

- `just shot <name> <appearance>` saves a frame to `target/shots/<name>.png`, and `just record <name> <appearance>` frames
  (30 a second) to `target/recordings/<name>/` with an `events.json` of what was done on which frame, for a video editor
  to draw a pointer, click rings and key caps over (the frames have none). Both are `scripts/drive`: it builds the
  capture build (`screenshot` feature, which turns on Typecase's `driver`), runs it hidden with `REDPEN_DRIVER` naming
  a socket, and sends `REDPEN_KEYS` to it with `typecase-drive` (the README's Driver section lists its commands).
- `REDPEN_KEYS` is steps separated by spaces: a key such as `j` or `enter`, `click:X,Y` in window points (half the
  frame's pixels, which are 2x) or `cmd-click:X,Y`, `scroll:X,Y,DY` (down, positive), `drag:X1,Y1,X2,Y2`, `hover:X,Y`
  (then a few `wait`s, for a tooltip) and `wait` for half a second. `REDPEN_KEYS="cmd-, wait"` shows Settings and
  `cmd-k` the palette: the frame is the newest window. Keys and clicks go to the first window until `window:last`
  sends them to the newest, as for stepping through Welcome. For anything else, run the capture build by hand
  (`REDPEN_DRIVER=/tmp/rp.sock cargo run -p redpen --features screenshot`) and use `typecase-drive` directly: it can
  click by label or `#id`, list `elements`, and run an `action`.
- A recording films the window that was newest when it started, so a clip of Settings can't follow a window that opens
  during it, and it moves at the driver's pace (a pause after each step, clicks glide).
- `REDPEN_LOCAL=<folder>` answers the folder picker, so `REDPEN_KEYS="cmd-o wait"` shows that clone's Local Changes.
- Shots read and write no settings, so yours are safe. `REDPEN_SETTINGS=<file>` gives them some, and
  `REDPEN_WIDTH` sets the main window's width.
- Hidden frames don't show a selection highlight.
- Check layout at the window's real size. A larger frame hides clipping.

## Gotchas

- `use gpui_kit::*` in a test module shadows `#[test]` and fails with a recursion limit error. Import names from `super`
  instead.
- The kit's `Input` fills whatever height it's offered, so give it a fixed height. It also binds `tab` and `escape`, so
  overriding them takes a binding on `Parent > Input`.
- `cargo test` leaves `target/debug/redpen` stale. Run `cargo build` before trying that binary.
- Text the app shows goes through `t!("The English text")` (`rust_i18n::t`), with `%{name}` for what goes in it:
  `t!("Save the changes to “%{name}”?", name = title)`. The English is the key, and what shows until someone
  translates it. GPUI finds the Window menu by its English name, so that one stays as it is.
- Errors: `thiserror` enums in the core, where a caller may match on them; `anyhow` in the app, with `.context(…)`
  saying what was being done, shown with `{error:#}`.
- Text output, file formats and reports are tested with `insta::assert_snapshot!`; `just review` accepts a change.
- `just inspect` runs the app with the element inspector (⌥⌘I): click anything to see its layout, style and source.
- Log with `tracing::info!` and friends, not `eprintln!`, so it reaches the log file. `REDPEN_LOG=debug`
  shows more.
- Unsafe code is denied in the workspace (`Cargo.toml`'s lints); a module that needs the Objective-C runtime says so
  with `#![expect(unsafe_code, reason = …)]`, as `update.rs` does, and each block with a `// SAFETY:` comment.
- Colours are Typecase's shared themes. Views take them from `cx.theme()`, and text sizes from the theme or
  rems, so the text size in Settings reaches them; a fixed width that holds text should grow with it too.
- A window of a new kind hands the Commands it doesn't run to `commands::run`, as Settings does, or the menus do
  nothing while it has focus.
- Anything reached with the mouse should be a Command in a menu, which puts it in the palette as well.
- macOS adds Enter Full Screen to the View menu itself, so there's no menu item for `window.fullscreen`, only ⌃⌘F.
- `vendor/gpui-component` is the kit's diff with a small patch (`grep -rn REDPEN: vendor`); re-vendor it when the kit is bumped.
- `gpui-kit` is pinned exactly, and its GPUI snapshot's API moves. Bump it on its own, with `rust-toolchain.toml` if it
  needs that. If the kit itself needs changing, copy the crate to `vendor/`, add it under `[patch.crates-io]`, exclude
  `vendor` from the workspace and mark each change, so it can be reapplied at the next bump.
- `release.toml`'s `[cargo]` copies one binary into the bundle, named after the package. Anything else the app needs at
  run time has to be compiled in (`include_str!`, `include_bytes!`).
- Files the app keeps (settings, state, documents) are written with `write_atomically` from the core, so a crash
  midway never leaves half a file.
- `.ci.star`'s steps get a clean environment. A step that needs a variable sets it in its `env`. `.github/workflows/ci.yml`
  is compiled from it (`just ci-compile`), so edit `.ci.star` and compile again.
- The release tool is app-release, a separate repository pinned in `scripts/release/pyproject.toml`; change it there.

## Releases

The maintainer releases with `just ship patch|minor|major|beta`; leave releases, version bumps and pushes to them unless
asked. Every release recipe takes `--dry-run`.
