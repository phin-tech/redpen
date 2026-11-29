//! The Mac menu bar. Each item names a Command from [`crate::commands`], and the menus show whatever key is bound to
//! it. Labels go through `t!`, so they're in the language the app chose; built after it has.

use std::borrow::Cow;

use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::*;
use redpen_core::Settings;
use redpen_core::prompts::{self, About};
use rust_i18n::t;

use crate::searches::SLOTS;
use crate::shortcuts::RunAction;

const APP: &str = "Red Pen";

fn run(label: Cow<str>, name: &'static str) -> MenuItem {
    MenuItem::action(label.into_owned(), RunAction { name })
}

fn edit(label: Cow<str>, action: impl Action, os: OsAction) -> MenuItem {
    MenuItem::os_action(label.into_owned(), action, os)
}

fn menu(name: Cow<str>, items: Vec<MenuItem>) -> Menu {
    Menu {
        name: name.into_owned().into(),
        items,
        disabled: false,
    }
}

/// The menus, with the first nine Saved Searches under View › Saved Searches and the prompts under Pull Request › Ask
/// the Agent, yours named as you named them.
pub fn menus(settings: &Settings) -> Vec<Menu> {
    let searches = &settings.searches;
    let mut saved = vec![
        run(t!("Save Search…"), "search.save"),
        run(t!("Jump to Saved Search…"), "search.jump"),
    ];
    if !searches.is_empty() {
        saved.push(MenuItem::separator());
    }
    for (search, slot) in searches.iter().zip(SLOTS) {
        saved.push(run(search.name.clone().into(), slot));
    }
    // Your own commands, by the names you gave them, so the palette lists them as Open With › Herdr. With none yet,
    // the menu says how to add one.
    let open_with: Vec<MenuItem> = if settings.open_with.is_empty() {
        vec![run(
            t!("Add a Command in the Settings File…"),
            "open.with-1",
        )]
    } else {
        settings
            .open_with
            .iter()
            .zip(crate::open_with::SLOTS)
            .enumerate()
            .map(|(at, (command, slot))| run(command.label(at).into(), slot))
            .collect()
    };
    let mut ask = vec![];
    for about in [About::Pull, About::Queue] {
        if !ask.is_empty() {
            ask.push(MenuItem::separator());
        }
        for prompt in prompts::all(&settings.prompts)
            .into_iter()
            .filter(|prompt| prompt.about == about)
        {
            let label = if prompt.command.starts_with("ask.own-") {
                prompt.name.into()
            } else {
                t!(prompt.name.as_str())
            };
            ask.push(run(label, prompt.command));
        }
        // Several agents at once, after the prompts one agent answers.
        if about == About::Pull {
            ask.push(MenuItem::separator());
            ask.push(run(t!("Review It with Specialists"), "ask.specialists"));
            ask.push(run(t!("Stop the Specialists"), "ask.stop-specialists"));
        }
    }
    vec![
        menu(
            APP.into(),
            vec![
                run(t!("About %{app}", app = APP), "app.about"),
                run(t!("Check for Updates…"), "app.check-updates"),
                MenuItem::separator(),
                run(t!("Settings…"), "app.settings"),
                run(t!("Install the redpen Command"), "app.install-cli"),
                run(t!("Install the Agent Skill"), "app.install-skill"),
                MenuItem::separator(),
                MenuItem::os_submenu(t!("Services").into_owned(), SystemMenuType::Services),
                MenuItem::separator(),
                run(t!("Hide %{app}", app = APP), "app.hide"),
                run(t!("Hide Others"), "app.hide-others"),
                run(t!("Show All"), "app.show-all"),
                MenuItem::separator(),
                run(t!("Quit %{app}", app = APP), "app.quit"),
            ],
        ),
        menu(
            t!("File"),
            vec![
                run(t!("New Window"), "file.new"),
                run(t!("Review Local Changes…"), "local.open"),
                run(t!("Review a Pull Request…"), "queue.pick"),
                MenuItem::separator(),
                run(t!("Close Tab"), "tab.close"),
                run(t!("Close Window"), "file.close"),
            ],
        ),
        // The kit's own actions, which every Input handles, and which the system needs to recognise.
        menu(
            t!("Edit"),
            vec![
                edit(t!("Undo"), Undo, OsAction::Undo),
                edit(t!("Redo"), Redo, OsAction::Redo),
                MenuItem::separator(),
                edit(t!("Cut"), Cut, OsAction::Cut),
                edit(t!("Copy"), Copy, OsAction::Copy),
                edit(t!("Paste"), Paste, OsAction::Paste),
                edit(t!("Select All"), SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                // The Mac's Find, which here narrows the queue.
                run(t!("Find…"), "queue.filter"),
            ],
        ),
        menu(
            t!("View"),
            vec![
                run(t!("Refresh"), "queue.refresh"),
                run(t!("Back"), "view.back"),
                MenuItem::submenu(menu(
                    t!("Go To"),
                    vec![
                        run(t!("Everything"), "place.all"),
                        run(t!("Review Queue"), "place.review"),
                        run(t!("Team Requests"), "place.team"),
                        run(t!("Your Pulls"), "place.mine"),
                        run(t!("Following"), "place.following"),
                        run(t!("Picked"), "place.picked"),
                    ],
                )),
                MenuItem::submenu(menu(t!("Saved Searches"), saved)),
                MenuItem::separator(),
                run(t!("Command Palette…"), "app.palette"),
                run(t!("Leader Menu"), "app.leader"),
                MenuItem::separator(),
                run(t!("Show or Hide the Sidebar"), "view.sidebar"),
                run(t!("Show or Hide the Queue"), "queue.toggle"),
                run(t!("Show or Hide Agent"), "agent.toggle"),
                run(t!("Float the Agent Panel or Dock It"), "agent.float"),
                run(t!("Stop the Agent"), "agent.stop"),
                run(t!("New Conversation with the Agent"), "agent.new"),
                MenuItem::separator(),
                run(t!("Bigger Text"), "view.bigger-text"),
                run(t!("Smaller Text"), "view.smaller-text"),
                run(t!("Actual Text Size"), "view.actual-text"),
                MenuItem::separator(),
                run(t!("Dark Mode"), "view.dark"),
                run(t!("Group by Repository"), "view.group-repo"),
                // macOS adds Enter Full Screen here itself; ⌃⌘F stays bound to window.fullscreen for it.
            ],
        ),
        menu(
            t!("Pull Request"),
            vec![
                run(t!("Open in Browser"), "queue.open"),
                run(t!("Open the Repository in Browser"), "queue.repo"),
                MenuItem::submenu(menu(t!("Open With"), open_with)),
                run(t!("Refresh This Pull Request"), "queue.refresh-one"),
                run(t!("Resolve Conflicts…"), "pull.resolve-conflicts"),
                MenuItem::submenu(menu(
                    t!("Resolve Conflicts"),
                    vec![
                        run(t!("Next Conflict"), "conflicts.next"),
                        run(t!("Previous Conflict"), "conflicts.previous"),
                        run(t!("Next Unresolved Conflict"), "conflicts.next-unresolved"),
                        run(
                            t!("Previous Unresolved Conflict"),
                            "conflicts.previous-unresolved",
                        ),
                        MenuItem::separator(),
                        run(t!("Accept Current Change"), "conflicts.accept-current"),
                        run(t!("Accept Incoming Change"), "conflicts.accept-incoming"),
                        run(t!("Accept Both Changes"), "conflicts.accept-both"),
                        run(t!("Edit Conflict…"), "conflicts.edit"),
                        run(t!("Undo Conflict Resolution"), "conflicts.undo"),
                        MenuItem::separator(),
                        run(t!("Toggle Base Ancestor"), "conflicts.toggle-base"),
                        run(t!("Toggle Focused / Full File"), "conflicts.toggle-view"),
                        run(t!("Toggle Commit Context"), "conflicts.toggle-commit-diff"),
                        MenuItem::separator(),
                        run(t!("Ask the Agent about This Conflict"), "conflicts.ask"),
                        run(t!("Ask the Agent about This Commit"), "conflicts.ask-all"),
                        run(t!("View Agent Plan"), "conflicts.plan"),
                        run(t!("Apply Agent's Resolution"), "conflicts.apply-proposal"),
                        run(
                            t!("Apply All Agent Proposals"),
                            "conflicts.apply-all-proposals",
                        ),
                        MenuItem::separator(),
                        run(t!("Save and Stage File"), "conflicts.stage-file"),
                        run(t!("Apply Commit and Continue"), "conflicts.continue"),
                        run(t!("Skip Commit"), "conflicts.skip-commit"),
                        run(t!("Abort Merge or Rebase…"), "conflicts.abort"),
                    ],
                )),
                MenuItem::submenu(menu(
                    t!("On the Forge"),
                    vec![
                        run(t!("Comment…"), "pull.comment"),
                        run(t!("Approve…"), "pull.approve"),
                        run(t!("Request Changes…"), "pull.request-changes"),
                        run(t!("Ask for Reviews…"), "pull.reviewers"),
                        MenuItem::separator(),
                        run(t!("Squash and Merge…"), "pull.squash"),
                        run(t!("Merge…"), "pull.merge"),
                        run(t!("Rebase and Merge…"), "pull.rebase"),
                        run(t!("Merge When It's Ready…"), "pull.auto-merge"),
                        run(t!("Bring Up to Date with Its Base"), "pull.update-branch"),
                        MenuItem::separator(),
                        run(t!("Mark Ready for Review"), "pull.ready"),
                        run(t!("Make It a Draft Again"), "pull.draft"),
                        run(t!("Add Labels…"), "pull.label"),
                        run(t!("Take Labels Off…"), "pull.unlabel"),
                        MenuItem::separator(),
                        run(t!("Close…"), "pull.close"),
                        run(t!("Reopen"), "pull.reopen"),
                    ],
                )),
                run(t!("Copy Link"), "queue.copy"),
                run(t!("Copy the Branch Name"), "queue.copy-branch"),
                run(t!("Show or Hide Preview"), "queue.preview"),
                run(t!("Move Into or Out of Preview"), "queue.switch-pane"),
                run(t!("Show Over the Whole Window"), "queue.full"),
                run(t!("Show the Description"), "queue.description"),
                run(t!("Show Changes"), "queue.changes"),
                run(t!("Show the Checks"), "queue.checks"),
                run(
                    t!("Show Changes Side by Side or in One Column"),
                    "changes.split",
                ),
                run(t!("Show or Hide the Changed Files"), "changes.files"),
                run(t!("Mark the File Viewed or Not"), "changes.viewed"),
                run(t!("Fold or Unfold the File's Folder"), "changes.folder"),
                run(t!("Copy the File's Path"), "changes.copy-path"),
                run(t!("Show or Hide Whitespace Changes"), "changes.whitespace"),
                run(
                    t!("Compare with the Base as It Is Now"),
                    "changes.compare-base",
                ),
                run(t!("Annotate: Who Changed Each Line"), "changes.annotate"),
                run(t!("Show the Log"), "changes.log"),
                run(
                    t!("Show the Whole Files or Only Around the Changes"),
                    "changes.whole-files",
                ),
                run(t!("Next Note"), "changes.next-note"),
                run(t!("Previous Note"), "changes.previous-note"),
                run(t!("Reply to the Note"), "changes.reply"),
                run(t!("Edit the Note"), "changes.edit-note"),
                run(t!("Resolve the Note or Open It Again"), "changes.resolve"),
                run(t!("Validate the Comment…"), "changes.validate"),
                run(t!("Delete the Note"), "changes.delete-note"),
                run(t!("Promote the Note to Your Review"), "changes.promote"),
                run(t!("Write Your Review…"), "changes.review"),
                run(t!("Post Your Review"), "changes.post-review"),
                run(t!("Propose the House Note to the Team"), "changes.propose"),
                run(t!("Ask the Agent about the Selection"), "changes.ask"),
                MenuItem::submenu(menu(t!("Ask the Agent"), ask)),
                run(
                    t!("Show the Agent's Tour or Go On to Its Next Stop"),
                    "changes.tour",
                ),
                run(t!("Go Back a Stop in the Tour"), "changes.tour-back"),
                run(t!("Show the Tour Overview"), "changes.tour-overview"),
                run(t!("Add or Toggle the Tour Diagram"), "changes.tour-diagram"),
                run(t!("Rebuild Tour…"), "changes.tour-rebuild"),
                run(t!("Put the Tour Away"), "changes.tour-end"),
                run(t!("Show Only What's New since You Looked"), "changes.since"),
                run(t!("Show or Hide Notes"), "changes.show-notes"),
                run(
                    t!("Show or Hide the Forge's Comments"),
                    "changes.show-forge",
                ),
                run(t!("Show or Hide House Notes"), "changes.show-house"),
                run(t!("Show or Hide the Tour on the Diff"), "changes.show-tour"),
                run(t!("Show All Notes and Comments"), "changes.show-all"),
                run(t!("Show or Hide Bots' Comments"), "queue.bots"),
                run(t!("Next Pull Request"), "queue.next"),
                run(t!("Previous Pull Request"), "queue.previous"),
                MenuItem::separator(),
                run(t!("Snooze for 3 Hours"), "queue.snooze-later"),
                run(t!("Snooze until Tomorrow"), "queue.snooze-tomorrow"),
                run(t!("Snooze until Monday"), "queue.snooze-monday"),
                run(t!("Snooze until…"), "queue.snooze-until"),
                run(t!("Dismiss until Something Happens"), "queue.dismiss"),
                run(t!("Undo Snooze, Dismiss or Exclude"), "queue.undo"),
                MenuItem::separator(),
                run(t!("Exclude the Repository for a Day"), "queue.exclude-day"),
                run(
                    t!("Exclude the Repository for a Week"),
                    "queue.exclude-week",
                ),
                run(
                    t!("Exclude the Repository for a Month"),
                    "queue.exclude-month",
                ),
                run(t!("Exclude the Repository for Good"), "queue.exclude-good"),
                run(t!("Exclude the Repository until…"), "queue.exclude-until"),
                MenuItem::separator(),
                run(t!("Mark Waiting for Author"), "queue.mark-waiting"),
                run(t!("Mark Waiting on Review"), "queue.mark-waiting-review"),
                run(t!("Mark Blocked"), "queue.mark-blocked"),
                run(t!("Mark Needs Testing"), "queue.mark-testing"),
                run(t!("Mark Reviewed"), "queue.mark-reviewed"),
                run(t!("Mark…"), "queue.mark-other"),
                run(t!("Take the Marks Off"), "queue.unmark"),
                MenuItem::separator(),
                run(t!("Open the Stack on GitHub"), "stack.open"),
                run(t!("Copy gh stack link for the Stack"), "stack.link"),
                run(t!("Copy gh stack merge up to Here"), "stack.merge"),
                MenuItem::separator(),
                run(t!("Move Down"), "queue.down"),
                run(t!("Move Up"), "queue.up"),
                run(t!("Jump to Top"), "queue.top"),
                run(t!("Jump to Bottom"), "queue.bottom"),
            ],
        ),
        // GPUI finds the Window menu by this name to make it the system's, so it stays as it is.
        menu(
            "Window".into(),
            vec![
                run(t!("Minimize"), "window.minimize"),
                run(t!("Zoom"), "window.zoom"),
                MenuItem::separator(),
                run(t!("Show Next Tab"), "tab.next"),
                run(t!("Show Previous Tab"), "tab.previous"),
                run(t!("Open in New Tab"), "tab.keep"),
                MenuItem::separator(),
                run(t!("Bring All to Front"), "window.front"),
            ],
        ),
        menu(
            t!("Help"),
            vec![
                run(t!("Welcome to %{app}", app = APP), "app.welcome"),
                run(
                    t!("Try %{app} on Made-Up Pull Requests", app = APP),
                    "app.examples",
                ),
                run(t!("Take a Tour of %{app}", app = APP), "app.tour"),
                MenuItem::submenu(menu(
                    t!("How To"),
                    vec![
                        run(t!("Review a Pull Request"), "guide.review"),
                        run(t!("Triage the Queue"), "guide.triage"),
                        run(
                            t!("Review a Branch Before It's a Pull Request"),
                            "guide.local",
                        ),
                        run(t!("Work with the Agent"), "guide.agent"),
                    ],
                )),
                run(t!("Keys…"), "app.keys"),
                run(t!("Show Logs in Finder"), "app.logs"),
            ],
        ),
    ]
}
