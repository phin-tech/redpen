//! The leader menu: every Command behind `,`, in groups, with a which-key panel saying what each next key does, as
//! Microfiche's has. It's behind Space, as in Spacemacs, with Return for the preview; comma opens it too.

use typecase::leader::Binding;

/// What the panel calls the leader key.
pub const KEY: &str = "Space";

/// The marks, under the pull request's group and on their own as `Space m`, since they're asked for so often.
fn marks() -> Binding {
    let action = Binding::action;
    Binding::group(
        "mark",
        vec![
            ('w', action("waiting for author", "queue.mark-waiting")),
            (
                'o',
                action("waiting on review", "queue.mark-waiting-review"),
            ),
            ('b', action("blocked", "queue.mark-blocked")),
            ('t', action("needs testing", "queue.mark-testing")),
            ('r', action("reviewed", "queue.mark-reviewed")),
            ('m', action("a word of your own…", "queue.mark-other")),
            ('x', action("take them all off", "queue.unmark")),
        ],
    )
}

pub fn tree() -> Binding {
    let action = Binding::action;
    let group = Binding::group;
    group(
        "leader",
        vec![
            (
                'p',
                group(
                    "pull request",
                    vec![
                        ('o', action("open in browser", "queue.open")),
                        ('y', action("copy link", "queue.copy")),
                        ('f', action("whole window", "queue.full")),
                        ('d', action("dismiss", "queue.dismiss")),
                        ('r', action("refresh it", "queue.refresh-one")),
                        ('x', action("resolve conflicts…", "pull.resolve-conflicts")),
                        ('u', action("undo", "queue.undo")),
                        (
                            's',
                            group(
                                "snooze",
                                vec![
                                    ('l', action("3 hours", "queue.snooze-later")),
                                    ('t', action("tomorrow", "queue.snooze-tomorrow")),
                                    ('m', action("Monday", "queue.snooze-monday")),
                                    ('s', action("until…", "queue.snooze-until")),
                                ],
                            ),
                        ),
                        ('m', marks()),
                        (
                            'c',
                            group(
                                "on the forge",
                                vec![
                                    ('k', action("comment…", "pull.comment")),
                                    ('a', action("approve…", "pull.approve")),
                                    ('x', action("ask for changes…", "pull.request-changes")),
                                    ('v', action("ask for reviews…", "pull.reviewers")),
                                    ('s', action("squash and merge…", "pull.squash")),
                                    ('g', action("merge…", "pull.merge")),
                                    ('b', action("rebase and merge…", "pull.rebase")),
                                    ('w', action("merge when it's ready…", "pull.auto-merge")),
                                    (
                                        'u',
                                        action(
                                            "bring up to date with its base",
                                            "pull.update-branch",
                                        ),
                                    ),
                                    ('r', action("ready for review", "pull.ready")),
                                    ('d', action("a draft again", "pull.draft")),
                                    ('l', action("add labels…", "pull.label")),
                                    ('e', action("take labels off…", "pull.unlabel")),
                                    ('c', action("close…", "pull.close")),
                                    ('o', action("reopen", "pull.reopen")),
                                ],
                            ),
                        ),
                    ],
                ),
            ),
            (
                'c',
                group(
                    "changes",
                    vec![
                        ('c', action("show the changes", "queue.changes")),
                        ('d', action("description", "queue.description")),
                        ('k', action("checks", "queue.checks")),
                        ('f', action("changed files", "changes.files")),
                        ('t', action("tour, or its next stop", "changes.tour")),
                        ('b', action("back a stop", "changes.tour-back")),
                        ('0', action("tour overview", "changes.tour-overview")),
                        ('g', action("tour diagram", "changes.tour-diagram")),
                        ('r', action("rebuild tour…", "changes.tour-rebuild")),
                        ('e', action("put the tour away", "changes.tour-end")),
                        ('s', action("only what's new", "changes.since")),
                        ('v', action("side by side or one column", "changes.split")),
                        ('x', action("file viewed", "changes.viewed")),
                        ('h', action("hide whitespace changes", "changes.whitespace")),
                        ('o', action("whole files", "changes.whole-files")),
                        (
                            'm',
                            action("compare with the base now", "changes.compare-base"),
                        ),
                        ('y', action("copy the file's path", "changes.copy-path")),
                        ('n', action("next note", "changes.next-note")),
                        ('p', action("previous note", "changes.previous-note")),
                        ('a', action("ask the agent", "changes.ask")),
                        ('w', action("write your review…", "changes.review")),
                    ],
                ),
            ),
            (
                'q',
                group(
                    "ask the agent",
                    vec![
                        ('r', action("review it", "ask.review")),
                        ('s', action("summarize it", "ask.summary")),
                        ('b', action("what could it break?", "ask.risks")),
                        ('t', action("check its tests", "ask.tests")),
                        ('n', action("what's new since I looked?", "ask.since")),
                        ('h', action("check it against the house notes", "ask.house")),
                        (
                            'a',
                            action("draft answers to its review comments", "ask.answers"),
                        ),
                        ('o', action("give me a tour of it", "ask.tour")),
                        ('p', action("review it with specialists", "ask.specialists")),
                        ('x', action("stop the specialists", "ask.stop-specialists")),
                        ('w', action("what should I review first?", "ask.triage")),
                    ],
                ),
            ),
            (
                'x',
                group(
                    "exclude repository",
                    vec![
                        ('d', action("for a day", "queue.exclude-day")),
                        ('w', action("for a week", "queue.exclude-week")),
                        ('m', action("for a month", "queue.exclude-month")),
                        ('x', action("for good", "queue.exclude-good")),
                        ('t', action("until…", "queue.exclude-until")),
                    ],
                ),
            ),
            (
                's',
                group(
                    "stack",
                    vec![
                        ('o', action("open on GitHub", "stack.open")),
                        ('l', action("copy gh stack link", "stack.link")),
                        ('m', action("copy gh stack merge to here", "stack.merge")),
                    ],
                ),
            ),
            (
                'v',
                group(
                    "view",
                    vec![
                        ('q', action("the queue", "queue.toggle")),
                        ('p', action("preview", "queue.preview")),
                        ('i', action("into the preview", "queue.switch-pane")),
                        ('b', action("bots' comments", "queue.bots")),
                        ('n', action("notes on the diff", "changes.show-notes")),
                        (
                            'f',
                            action("forge comments on the diff", "changes.show-forge"),
                        ),
                        ('h', action("house notes on the diff", "changes.show-house")),
                        ('t', action("tour on the diff", "changes.show-tour")),
                        ('a', action("everything on the diff", "changes.show-all")),
                        ('d', action("dark mode", "view.dark")),
                        ('r', action("group by repository", "view.group-repo")),
                        ('+', action("bigger text", "view.bigger-text")),
                        ('-', action("smaller text", "view.smaller-text")),
                    ],
                ),
            ),
            (
                'g',
                group(
                    "go",
                    vec![
                        ('o', action("pull request in browser", "queue.open")),
                        ('r', action("repository in browser", "queue.repo")),
                        ('s', action("stack on GitHub", "stack.open")),
                        ('g', action("top", "queue.top")),
                        ('e', action("bottom", "queue.bottom")),
                        ('n', action("next", "queue.next")),
                        ('p', action("previous", "queue.previous")),
                    ],
                ),
            ),
            ('/', action("filter", "queue.filter")),
            (
                'f',
                group(
                    "saved searches",
                    vec![
                        ('/', action("filter", "queue.filter")),
                        ('s', action("save this search", "search.save")),
                        ('j', action("jump to one", "search.jump")),
                    ],
                ),
            ),
            ('m', marks()),
            ('r', action("refresh", "queue.refresh")),
            (':', action("command palette", "app.palette")),
            (
                'h',
                group(
                    "help",
                    vec![
                        ('t', action("tour", "app.tour")),
                        ('r', action("how to review a pull request", "guide.review")),
                        ('q', action("how to triage the queue", "guide.triage")),
                        ('b', action("how to review a branch", "guide.local")),
                        ('a', action("how to work with the agent", "guide.agent")),
                        ('w', action("welcome", "app.welcome")),
                    ],
                ),
            ),
            (
                'a',
                group(
                    "app",
                    vec![
                        ('s', action("settings", "app.settings")),
                        ('k', action("keys", "app.keys")),
                        ('l', action("logs", "app.logs")),
                        ('h', action("hide", "app.hide")),
                        ('q', action("quit", "app.quit")),
                    ],
                ),
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use crate::commands::COMMANDS;

    #[test]
    fn every_button_over_the_changes_has_a_leader_key_too() {
        // The heading's buttons, the Ask and Show menus' items and the tour offer's.
        let buttons = [
            "ask.review",
            "ask.summary",
            "ask.risks",
            "ask.tests",
            "ask.since",
            "ask.house",
            "ask.answers",
            "ask.tour",
            "ask.specialists",
            "changes.show-notes",
            "changes.show-forge",
            "changes.show-house",
            "changes.show-tour",
            "changes.show-all",
            "changes.tour",
            "changes.tour-end",
            "changes.review",
        ];
        let names = super::tree().action_names();
        for button in buttons {
            assert!(names.iter().any(|name| name == button), "{button}");
        }
    }

    #[test]
    fn every_leader_action_is_a_command() {
        for name in super::tree().action_names() {
            assert!(COMMANDS.contains(&name.as_str()), "{name}");
        }
    }
}
