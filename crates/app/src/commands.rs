//! Every Command, by name, and the ones any window runs. A menu item or a shortcut names a Command; the focused
//! window's view runs what's its own and hands the rest to [`run`].

use gpui_kit::component::{ActiveTheme as _, ThemeMode};
use gpui_kit::*;
use redpen_core::Appearance;

use crate::guides::Guide;
use crate::{about, cli, logging, palette, queue, settings, view, welcome};
use rust_i18n::t;

/// Every Command, by name. Menus and shortcuts name these, and a test holds them to this list.
pub const COMMANDS: &[&str] = &[
    "agent.float",
    "agent.leave",
    "agent.new",
    "agent.stop",
    "agent.toggle",
    "app.about",
    "app.check-updates",
    "app.examples",
    "app.hide",
    "app.hide-others",
    "app.install-cli",
    "app.install-skill",
    "app.keys",
    "app.leader",
    "app.logs",
    "app.palette",
    "app.quit",
    "app.settings",
    "app.show-all",
    "app.tour",
    "ask.review",
    "ask.summary",
    "ask.risks",
    "ask.tests",
    "ask.since",
    "ask.house",
    "ask.answers",
    "ask.tour",
    "ask.triage",
    "ask.specialists",
    "ask.stop-specialists",
    "ask.own-1",
    "ask.own-2",
    "ask.own-3",
    "ask.own-4",
    "ask.own-5",
    "ask.own-6",
    "ask.own-7",
    "ask.own-8",
    "ask.own-9",
    "app.welcome",
    "changes.ask",
    "changes.cancel-note",
    "changes.delete-note",
    "changes.edit-note",
    "changes.copy-path",
    "changes.files",
    "changes.folder",
    "changes.ink",
    "changes.post-review",
    "changes.next-note",
    "changes.note",
    "changes.previous-note",
    "changes.promote",
    "changes.propose",
    "changes.reply",
    "changes.resolve",
    "changes.review",
    "changes.show-all",
    "changes.show-forge",
    "changes.show-house",
    "changes.show-notes",
    "changes.show-tour",
    "changes.since",
    "changes.split",
    "changes.tour",
    "changes.tour-back",
    "changes.tour-end",
    "changes.validate",
    "changes.viewed",
    "changes.whitespace",
    "changes.whole-files",
    "conflicts.abort",
    "conflicts.accept-both",
    "conflicts.accept-current",
    "conflicts.accept-incoming",
    "conflicts.apply-edit",
    "conflicts.apply-proposal",
    "conflicts.ask",
    "conflicts.ask-all",
    "conflicts.cancel-edit",
    "conflicts.continue",
    "conflicts.edit",
    "conflicts.next",
    "conflicts.previous",
    "conflicts.stage-file",
    "conflicts.undo",
    "file.close",
    "file.new",
    "guide.agent",
    "guide.local",
    "guide.review",
    "guide.triage",
    "local.open",
    "open.with-1",
    "open.with-2",
    "open.with-3",
    "open.with-4",
    "open.with-5",
    "open.with-6",
    "open.with-7",
    "open.with-8",
    "open.with-9",
    "pull.close",
    "pull.reopen",
    "pull.comment",
    "pull.approve",
    "pull.request-changes",
    "pull.squash",
    "pull.merge",
    "pull.rebase",
    "pull.auto-merge",
    "pull.update-branch",
    "pull.ready",
    "pull.draft",
    "pull.reviewers",
    "pull.label",
    "pull.unlabel",
    "pull.resolve-conflicts",
    "queue.bots",
    "queue.bottom",
    "queue.changes",
    "queue.checks",
    "queue.copy",
    "queue.copy-branch",
    "queue.description",
    "queue.dismiss",
    "queue.down",
    "queue.exclude-day",
    "queue.exclude-good",
    "queue.exclude-month",
    "queue.exclude-until",
    "queue.exclude-week",
    "queue.filter",
    "queue.full",
    "queue.mark-blocked",
    "queue.mark-other",
    "queue.mark-reviewed",
    "queue.mark-testing",
    "queue.mark-waiting",
    "queue.mark-waiting-review",
    "queue.next",
    "queue.open",
    "queue.pick",
    "queue.preview",
    "place.all",
    "place.following",
    "place.mine",
    "place.picked",
    "place.review",
    "place.team",
    "queue.preview-down",
    "queue.preview-up",
    "queue.previous",
    "queue.refresh",
    "queue.refresh-one",
    "queue.repo",
    "queue.snooze-later",
    "queue.snooze-monday",
    "queue.snooze-tomorrow",
    "queue.snooze-until",
    "queue.switch-pane",
    "queue.toggle",
    "queue.top",
    "queue.undo",
    "queue.unmark",
    "queue.up",
    "search.1",
    "search.2",
    "search.3",
    "search.4",
    "search.5",
    "search.6",
    "search.7",
    "search.8",
    "search.9",
    "search.jump",
    "search.save",
    "stack.link",
    "stack.merge",
    "stack.open",
    "tab.close",
    "tab.keep",
    "tab.next",
    "tab.previous",
    "view.back",
    "view.actual-text",
    "view.bigger-text",
    "view.dark",
    "view.group-repo",
    "view.sidebar",
    "view.smaller-text",
    "window.fullscreen",
    "window.front",
    "window.minimize",
    "window.zoom",
];

/// Runs a Command that isn't one window's own, in `window`. False if it's not one of these.
pub fn run(name: &str, window: &mut Window, cx: &mut App) -> bool {
    match name {
        "app.about" => about::about(window, cx),
        "app.check-updates" => {
            if !crate::update::check() {
                tell(
                    &t!("Updates come with the released app"),
                    &t!(
                        "%{app} updates itself once it's installed from a release, from apps.phin.tech.",
                        app = "Red Pen"
                    ),
                    window,
                    cx,
                );
            }
        }
        "app.keys" => about::keys(window, cx),
        "app.install-cli" => install(
            t!("The redpen Command").into_owned(),
            cli::install_command,
            window,
            cx,
        ),
        "app.install-skill" => install(
            t!("The Agent Skill").into_owned(),
            cli::install_skill,
            window,
            cx,
        ),
        "app.tour" => {
            view::open_guide(Guide::Overview, cx);
        }
        "guide.review" => {
            view::open_guide(Guide::Review, cx);
        }
        "guide.triage" => {
            view::open_guide(Guide::Triage, cx);
        }
        "guide.local" => {
            view::open_guide(Guide::Local, cx);
        }
        "guide.agent" => {
            view::open_guide(Guide::Agent, cx);
        }
        "app.welcome" => welcome::open(cx),
        "app.examples" => {
            view::open_examples(cx);
        }
        "app.logs" => logging::reveal(cx),
        "app.palette" => palette::open(window, cx, None),
        "app.settings" => settings::open(cx),
        "app.hide" => cx.hide(),
        "app.hide-others" => cx.hide_other_apps(),
        "app.show-all" => cx.unhide_other_apps(),
        "app.quit" => cx.quit(),
        "file.new" => {
            view::open(false, cx);
        }
        "file.close" => window.remove_window(),
        // A window with no tabs of its own closes, as the Mac's ⌘W does.
        "tab.close" => window.remove_window(),
        // Only the main window has tabs, or anything to step back out of.
        "tab.next" | "tab.previous" | "tab.keep" | "view.back" => {}
        "queue.refresh" => {
            if let Some(queue) = queue::get(cx) {
                queue.update(cx, |queue, cx| queue.refresh(cx));
            }
        }
        // A lasting choice, the same one as in Settings.
        "view.dark" => {
            let dark = cx.theme().mode == ThemeMode::Dark;
            let appearance = if dark {
                Appearance::Light
            } else {
                Appearance::Dark
            };
            settings::set_appearance(appearance, window, cx);
        }
        "view.bigger-text" => settings::step_text(1, window, cx),
        "view.smaller-text" => settings::step_text(-1, window, cx),
        "view.actual-text" => settings::step_text(0, window, cx),
        "window.minimize" => window.minimize_window(),
        "window.zoom" => window.zoom_window(),
        "window.fullscreen" => window.toggle_fullscreen(),
        "window.front" => cx.activate(true),
        _ => return false,
    }
    true
}

/// Does `work` off the main thread, as installing asks the login shell for its PATH, and says how it went on `window`.
fn install(title: String, work: fn() -> anyhow::Result<String>, window: &mut Window, cx: &mut App) {
    let task = cx.background_spawn(async move { work() });
    window
        .spawn(cx, async move |cx| {
            let said = match task.await {
                Ok(said) => said,
                Err(error) => format!("{error:#}"),
            };
            let _ = cx.update(|window, cx| tell(&title, &said, window, cx));
        })
        .detach();
}

/// Shows a message on `window`, with an OK button.
pub fn tell(title: &str, detail: &str, window: &mut Window, cx: &mut App) {
    let answer = window.prompt(PromptLevel::Info, title, Some(detail), &[&*t!("OK")], cx);
    cx.background_spawn(async move {
        let _ = answer.await;
    })
    .detach();
}
