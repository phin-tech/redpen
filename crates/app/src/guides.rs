//! Guides: short tours of Red Pen, picked from the Help menu or the palette. Each is a Typecase tour over the
//! made-up pull requests, so it can show the real window without touching yours.
//!
//! What a step says and points at is here; `view.rs` marks the places they point at with `.tour_target(…)`, and does
//! what a step needs of the window (a row selected, the changes open) when it's shown.

use gpui_kit::base::Placement;
use rust_i18n::t;
use typecase::tour::Step;

use crate::shortcuts::key_for;

/// A tour to take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guide {
    /// The first look at the window: the lists, the filter, a pull request and the ways to find a key.
    Overview,
    /// From a pull request in the lists to the review sent to its Forge.
    Review,
    /// Snoozing, dismissing, marking and filtering the queue.
    Triage,
    /// A branch in a clone, reviewed before it's a pull request. It needs a clone, so this one is told, not run.
    Local,
    /// The Agent panel and what an agent can do with Red Pen. The examples aren't shared with it, so this is told too.
    Agent,
}

/// What a step needs of the window before it's shown, so the place it points at is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setup {
    /// A pull request selected, the first if none is.
    Select,
    /// The preview beside the lists, shown or put away.
    Preview(bool),
    /// The selected pull request's changes, open or closed.
    Changes(bool),
}

impl Guide {
    /// Whether it opens a pull request's changes, which close again when it ends.
    pub fn opens_changes(self) -> bool {
        self.steps()
            .iter()
            .any(|(_, setups)| setups.contains(&Setup::Changes(true)))
    }

    /// Its steps, each with what the window needs for it.
    pub fn steps(self) -> Vec<(Step, Vec<Setup>)> {
        match self {
            Guide::Overview => overview(),
            Guide::Review => review(),
            Guide::Triage => triage(),
            Guide::Local => local(),
            Guide::Agent => agent(),
        }
    }
}

fn key(command: &str) -> String {
    key_for(command).unwrap_or_default()
}

fn step(title: std::borrow::Cow<str>, body: std::borrow::Cow<str>) -> Step {
    Step::new(title.into_owned(), body.into_owned())
}

fn overview() -> Vec<(Step, Vec<Setup>)> {
    vec![
        (
            step(
                t!("A Quick Look Around"),
                t!(
                    "These pull requests are made up, so try anything: nothing you do here is kept. Escape ends \
                     the tour, and → goes on."
                ),
            ),
            vec![Setup::Preview(false)],
        ),
        (
            step(
                t!("Your Pull Requests"),
                t!(
                    "What's waiting on your review comes first, then the ones you opened by whose move it is, \
                     then the repositories you follow. %{down} and %{up} move through them.",
                    down = key("queue.down"),
                    up = key("queue.up")
                ),
            )
            .on("lists")
            .placement(Placement::Right),
            vec![Setup::Preview(false)],
        ),
        (
            step(
                t!("Filter"),
                t!(
                    "%{filter} narrows the lists by repository, organization, author, label or a word. Save one \
                     you use often and it's a key away.",
                    filter = key("queue.filter")
                ),
            )
            .on("filter")
            .placement(Placement::Bottom),
            vec![Setup::Preview(false)],
        ),
        (
            step(
                t!("The Pull Request"),
                t!(
                    "The selected one shows here, beside the queue; %{preview} puts it away and brings it back. \
                     %{changes} opens its changes in its place, to leave notes in ink and send them as a review.",
                    preview = key("queue.preview"),
                    changes = key("queue.changes")
                ),
            )
            .on("preview")
            .placement(Placement::Left),
            vec![Setup::Preview(true)],
        ),
        (
            step(
                t!("Every Command"),
                t!(
                    "%{leader} lists the keys one at a time, and %{palette} finds any command by name, these \
                     guides too. %{keys} shows them all. That's the tour: it's in the Help menu whenever you \
                     want it again.",
                    leader = key("app.leader"),
                    palette = key("app.palette"),
                    keys = key("app.keys")
                ),
            ),
            vec![],
        ),
    ]
}

fn review() -> Vec<(Step, Vec<Setup>)> {
    vec![
        (
            step(
                t!("How to Review a Pull Request"),
                t!(
                    "From a pull request in the lists to the review on its Forge, on a made-up one. Nothing here \
                     is kept or sent."
                ),
            ),
            vec![Setup::Changes(false), Setup::Preview(false)],
        ),
        (
            step(
                t!("Pick One"),
                t!(
                    "Select a pull request with %{down} and %{up}, or a click. %{changes} opens its changes.",
                    down = key("queue.down"),
                    up = key("queue.up"),
                    changes = key("queue.changes")
                ),
            )
            .on("selected")
            .placement(Placement::Bottom),
            vec![Setup::Select],
        ),
        (
            step(
                t!("The Files"),
                t!(
                    "Every file it touches, with what was added and taken out. J and K move between files, or \
                     click one."
                ),
            )
            .on("changed-files")
            .placement(Placement::Right),
            vec![Setup::Changes(true)],
        ),
        (
            step(
                t!("Read the Changes"),
                t!(
                    "j and k move between changes. Notes already on them, from the Forge, a House note file or \
                     an agent, show on their lines: ] and [ move between them."
                ),
            )
            .on("diff")
            .placement(Placement::Left),
            vec![Setup::Changes(true)],
        ),
        (
            step(
                t!("Leave a Note"),
                t!(
                    "%{note} notes the selected lines. A note is in ink: yours alone, and not on the Forge. \
                     %{reply} replies to one and %{resolve} resolves it.",
                    note = key("changes.note"),
                    reply = key("changes.reply"),
                    resolve = key("changes.resolve")
                ),
            )
            .on("diff")
            .placement(Placement::Left),
            vec![Setup::Changes(true)],
        ),
        (
            step(
                t!("Promote What's Worth Sending"),
                t!(
                    "%{promote} promotes a note into your review. The ones you don't promote stay yours.",
                    promote = key("changes.promote")
                ),
            )
            .on("diff")
            .placement(Placement::Left),
            vec![Setup::Changes(true)],
        ),
        (
            step(
                t!("Write the Review"),
                t!(
                    "%{review}, or this button, puts the promoted notes together as one review. Escape closes \
                     the changes and goes back to the description.",
                    review = key("changes.review")
                ),
            )
            .on("review")
            .placement(Placement::Bottom),
            vec![Setup::Changes(true)],
        ),
    ]
}

fn triage() -> Vec<(Step, Vec<Setup>)> {
    vec![
        (
            step(
                t!("How to Triage the Queue"),
                t!(
                    "Most of the queue takes a key. This is on made-up pull requests, so try them: nothing you \
                     do here is kept."
                ),
            ),
            vec![Setup::Preview(false)],
        ),
        (
            step(
                t!("Move and Look"),
                t!(
                    "%{down} and %{up} move through the lists, and the one selected shows beside them. \
                     %{preview} puts it away and brings it back, and %{open} opens it in the browser.",
                    down = key("queue.down"),
                    up = key("queue.up"),
                    preview = key("queue.preview"),
                    open = key("queue.open")
                ),
            )
            .on("selected")
            .placement(Placement::Bottom),
            vec![Setup::Select, Setup::Preview(false)],
        ),
        (
            step(
                t!("Snooze"),
                t!(
                    "Put one off: %{later} for 3 hours, %{tomorrow} until tomorrow, %{monday} until Monday.",
                    later = key("queue.snooze-later"),
                    tomorrow = key("queue.snooze-tomorrow"),
                    monday = key("queue.snooze-monday")
                ),
            )
            .on("selected")
            .placement(Placement::Bottom),
            vec![Setup::Select],
        ),
        (
            step(
                t!("Dismiss"),
                t!(
                    "%{dismiss} dismisses one until something happens on it. %{undo} undoes the last thing you \
                     did.",
                    dismiss = key("queue.dismiss"),
                    undo = key("queue.undo")
                ),
            )
            .on("selected")
            .placement(Placement::Bottom),
            vec![Setup::Select],
        ),
        (
            step(
                t!("Mark"),
                t!(
                    "%{reviewed} marks it reviewed, and %{other} a word of your own. A mark hides nothing, and \
                     the Forge never sees it.",
                    reviewed = key("queue.mark-reviewed"),
                    other = key("queue.mark-other")
                ),
            )
            .on("selected")
            .placement(Placement::Bottom),
            vec![Setup::Select],
        ),
        (
            step(
                t!("Filter, and Keep a Filter"),
                t!(
                    "%{filter} narrows the lists. %{save} keeps what you've typed as a Saved Search, which \
                     ⌘1 to ⌘9 and the View menu jump back to.",
                    filter = key("queue.filter"),
                    save = key("search.save")
                ),
            )
            .on("filter")
            .placement(Placement::Bottom),
            vec![],
        ),
    ]
}

fn local() -> Vec<(Step, Vec<Setup>)> {
    vec![
        (
            step(
                t!("How to Review a Branch Before It's a Pull Request"),
                t!(
                    "Local Changes are a branch in a clone on your Mac, reviewed before anyone has opened a pull \
                     request. It needs a clone of your own, so this one tells you how, and doesn't run."
                ),
            ),
            vec![],
        ),
        (
            step(
                t!("Open a Clone"),
                t!(
                    "%{open} asks for a folder. You get the branch's commits since it left the default branch, \
                     and whatever isn't committed yet, in the same changes view a pull request has.",
                    open = key("local.open")
                ),
            ),
            vec![],
        ),
        (
            step(
                t!("Notes Stay Here"),
                t!(
                    "Notes and promoting work as they do on a pull request, except that no Forge has seen the \
                     branch, so none of it goes to one. %{refresh} reads the changes again as the branch moves.",
                    refresh = key("queue.refresh")
                ),
            ),
            vec![],
        ),
        (
            step(
                t!("Send a Round"),
                t!(
                    "%{review} sends your promoted notes to the agent writing the branch, as a Round. It gets \
                     them with `redpen poll`, and says when it's done so you can look again.",
                    review = key("changes.review")
                ),
            ),
            vec![],
        ),
        (
            step(
                t!("Tell the Agent"),
                t!(
                    "An agent knows to do that from the Red Pen skill. Install it, and the `redpen` command, \
                     from the Red Pen menu or Settings."
                ),
            ),
            vec![],
        ),
    ]
}

fn agent() -> Vec<(Step, Vec<Setup>)> {
    vec![
        (
            step(
                t!("How to Work with the Agent"),
                t!(
                    "The agent talks about your own pull requests, which these made-up ones aren't, so this one \
                     tells you how, and doesn't run."
                ),
            ),
            vec![],
        ),
        (
            step(
                t!("The Agent Panel"),
                t!(
                    "%{panel} shows it on the right, with a conversation for each pull request. It reads \
                     the one that's selected. Which agent it is, is in Settings.",
                    panel = key("agent.toggle")
                ),
            ),
            vec![],
        ),
        (
            step(
                t!("Ask About Part of a Change"),
                t!(
                    "In a pull request's changes, %{ask} asks the agent about the selected lines, and what it \
                     says comes back as notes on them.",
                    ask = key("changes.ask")
                ),
            ),
            vec![],
        ),
        (
            step(
                t!("What It Can Reach"),
                t!(
                    "It's given Red Pen's tools: your queue and any pull request's diff, as an MCP server or as \
                     the `redpen` command. Install the command and the skill from the Red Pen menu or Settings."
                ),
            ),
            vec![],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::Guide;

    const ALL: [Guide; 5] = [
        Guide::Overview,
        Guide::Review,
        Guide::Triage,
        Guide::Local,
        Guide::Agent,
    ];

    #[test]
    fn every_guide_has_steps_to_show() {
        for guide in ALL {
            assert!(!guide.steps().is_empty(), "{guide:?} has no steps");
        }
    }

    #[test]
    fn only_the_review_guide_opens_the_changes() {
        let opening: Vec<_> = ALL
            .into_iter()
            .filter(|guide| guide.opens_changes())
            .collect();
        assert_eq!(opening, [Guide::Review]);
    }
}
