# Red Pen

A Mac app that keeps a busy engineer on top of pull requests: the ones waiting on their review, and the ones
they've opened.

## Language

**Forge**:
A place pull requests live and are reviewed: GitHub, a Forgejo or a Gitea. Everything below means the same on each.
_Avoid_: host, provider, GitHub (when any forge is meant)

**Account**:
You, signed in to one Forge as one user. You can have any number of Accounts, two on the same Forge among them (work
and personal GitHub, say). An Account can be kept to some organizations, so a work machine sees only work.
_Avoid_: login, profile, connection

**Group**:
A set of repositories you've named in Red Pen, such as "Platform", to narrow the Review Queue to. Groups are yours, not
the forge's: they don't depend on how the repositories are tagged there, and one Group can hold repositories from
different Forges.
_Avoid_: tag, topic, label

**Review Queue**:
The pull requests waiting on you to review them. It is made of Direct Requests, Returns and Team Requests.
_Avoid_: inbox, to-do

**Direct Request**:
A pull request whose author asked you, by name, to review it, and which you haven't reviewed since they asked.
_Avoid_: review request (ambiguous with Team Request)

**Return**:
A pull request you've already reviewed that has new commits or replies since your review, so it's waiting on you again.
_Avoid_: re-request, follow-up

**Team Request**:
A pull request whose author asked a team you're on, such as `@PrefectHQ/platform`, to review it. It leaves the Review
Queue once anyone on that team has reviewed it.
_Avoid_: group request

**Your Pulls**:
The open pull requests you've authored, grouped by whose move it is, with drafts apart.
_Avoid_: my PRs, outbox

**Your Move**:
One of Your Pulls that needs you before it can go further: changes were requested, a check is failing, it conflicts
with its base, or it's approved and ready to merge.

**Waiting on Others**:
One of Your Pulls that's ready for review and needs nothing from you: nobody has reviewed it yet, or a review is under
way.

**Draft**:
One of Your Pulls marked as a draft on GitHub. Drafts are kept apart, out of Your Move and Waiting on Others.

**Following**:
The open pull requests in repositories you've chosen to follow through an Account that ask nothing of you. A pull
request that concerns you is in the Review Queue or Your Pulls instead, wherever it is.
_Avoid_: watching, subscribed (the Forge's own words, for its notifications)

**Mark**:
A word of your own on a pull request, such as "waiting for author", "waiting on review", "blocked", "reviewed" or any you type, kept in Red
Pen; the Forge never knows. A pull request can have several. Unlike a Snooze or a Dismiss, it hides nothing.
_Avoid_: status (Red Pen's word for where a pull request stands), tag, label (the Forge's)

**Saved Search**:
A filter you've kept under a name of your own, such as "Failing" for `is:failing`, to jump back to from the sidebar,
the View menu, ⌘1 to ⌘9 or the picker. Kept in Settings, as the text the filter bar reads.
_Avoid_: view, smart list, bookmark

**Place**:
A row in the sidebar that shows one of the lists, or Everything: the Review Queue, Team Requests, Your Pulls, Following,
Picked. A Place is only a filter, as a Saved Search is, so typing the same filter lights it.
_Avoid_: folder, inbox, smart list, view

**Stack**:
Open pull requests built on one another: each one's base is the branch of the one below, down to the one that merges
into the default branch.
_Avoid_: chain, train

**Local Changes**:
What a branch in a clone on your Mac changes, reviewed before it's a pull request: its commits since it left the default
branch, and whatever isn't committed yet. Notes on it stay in Red Pen; no Forge has seen it.
_Avoid_: working copy, diff, local PR

**Suggestion**:
A note that carries code to put in place of the lines it's on, which an Agent writes with `suggest_change`. Promoted
into your review, it goes to the Forge as a suggested change the author can commit with a click. Only on lines the
pull request keeps or adds.
_Avoid_: patch, fix, edit

**Answer**:
A draft reply to a review comment on a Forge, kept as a note on that comment's line, usually written by an Agent with
`draft_reply`. Nothing reaches the Forge until you press Post Reply, which posts it as you.
_Avoid_: response, comment (the Forge's word for what someone else wrote)

**Round**:
Feedback on Local Changes sent at once to the agent writing them: a verdict, what to do first, and the notes promoted
into it. The agent gets each Round once, from `redpen poll`, and answers its notes in Red Pen.
_Avoid_: review (what goes to a Forge), batch, message

**Tab**:
A pull request or Local Changes open in the strip over the main window's middle column, keeping its own place:
description or changes, notes being written, the Agent panel. Opened on purpose, with a double click, ⌘-click or
⌘Return on a row; a click only shows the pull request, with no tab.
Not the Tab key, which moves the keys into the description.
_Avoid_: page, document, pane

**Snooze**:
To hide a pull request from your lists until a time you pick. It comes back then, or sooner if anything new happens on
it. Kept in Red Pen; the Forge never knows.
_Avoid_: defer, remind

**Dismiss**:
To hide a pull request from your lists until something new happens on it: new commits, a new reply, or a new request
for your review. Kept in Red Pen; the Forge never knows.
_Avoid_: done, archive, mute, ignore

**Exclude**:
To keep a repository's pull requests out of your lists for a day, a week, a month or for good, from every Account;
`owner/*` is all of an owner's repositories. Unlike a Snooze, nothing new on them ends it early. Kept in Settings; the
Forge never knows.
_Avoid_: hide, ignore, mute, block

**Limit**:
To show only some repositories' pull requests, each `owner/name` or `owner/*`, as on a work Mac that should see only
the work organization's: Settings › Only These Repositories. One you picked or follow is shown anyway, and an Exclude
still wins. None means every repository.
_Avoid_: allowlist, whitelist, filter (which is the queue's search)

**Command**:
Something the app does, by name (`queue.open`), which a menu item, a key or the palette runs.
_Avoid_: action, which is GPUI's word for the message that carries one

**Hook**:
A program of your own that Red Pen runs when something happens on a pull request, such as your reviewing it. Listed
in `hooks.toml`, beside the Settings, not in them.
_Avoid_: script, plugin, extension, action

**Agent**:
A coding agent of your own, such as Claude Code, Pi, oh-my-pi or PiG, that Red Pen runs in the Agent panel beside the
lists to talk about pull requests: what they change and what's been said on them. It's the program you already use,
signed in as you are, kept to Red Pen's own tools.
_Avoid_: assistant, AI, chat, bot (the Forge's word for an account that isn't a person)

**Specialist**:
An Agent asked to review a pull request for one kind of problem only, such as concurrency or security, beside others
asked at once about the same pull request. Each reports what it finds; a collector then checks those against the code
and posts the notes that stand. Red Pen has its own; you can turn them off, change one's agent or model, or add your
own in the settings file.
_Avoid_: reviewer (a person on the Forge), sub-agent, expert

**Repository Copy**:
Red Pen's own copy of a pull request's repository, kept in its caches at the pull request's head, so an Agent can
search and read the whole repository and not only what changed. Fetched when an Agent first asks, and again when the
head moves; nothing in it is ever changed or pushed. Local Changes need none: their clone is read as it is.
_Avoid_: clone (the user's own), mirror, checkout

**Settings**:
What you've chosen in the Settings window, kept between runs.
_Avoid_: preferences, config

## Relationships

- Direct Requests and Returns are the main part of the **Review Queue**; **Team Requests** are shown apart from them.
- The **Review Queue** and **Your Pulls** each merge every **Account** into one list; each pull request shows which
  Account it came through.
- The **Review Queue** can be narrowed to one **Group** at a time; it stays one list, not a section per Group.
- A **Snoozed** or **Dismissed** pull request can be in either the **Review Queue** or **Your Pulls**. Nothing hides a
  pull request for good.
- A pull request where you're only @-mentioned or assigned, with no review asked of you, is not in the **Review Queue**.
