//! Every Command, by name, and the ones any window runs. A menu item or a shortcut names a Command; the focused
//! window's view runs what's its own and hands the rest to [`run`].

use gpui_kit::component::{ActiveTheme as _, ThemeMode};
use gpui_kit::*;
use redpen_core::Appearance;

use crate::guides::Guide;
use crate::{about, cli, logging, palette, queue, settings, view, welcome};
use rust_i18n::t;
use typecase::Toast;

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
    "changes.annotate",
    "changes.ask",
    "changes.cancel-note",
    "changes.delete-note",
    "changes.edit-note",
    "changes.compare-base",
    "changes.copy-path",
    "changes.files",
    "changes.folder",
    "changes.ink",
    "changes.post-review",
    "changes.log",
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
    "changes.tour-diagram",
    "changes.tour-end",
    "changes.tour-overview",
    "changes.tour-rebuild",
    "changes.validate",
    "changes.viewed",
    "changes.whitespace",
    "changes.whole-files",
    "conflicts.abort",
    "conflicts.accept-both",
    "conflicts.accept-current",
    "conflicts.accept-incoming",
    "conflicts.apply-all-proposals",
    "conflicts.apply-edit",
    "conflicts.apply-proposal",
    "conflicts.ask",
    "conflicts.ask-all",
    "conflicts.cancel-edit",
    "conflicts.continue",
    "conflicts.edit",
    "conflicts.next",
    "conflicts.next-unresolved",
    "conflicts.plan",
    "conflicts.previous",
    "conflicts.previous-unresolved",
    "conflicts.skip-commit",
    "conflicts.stage-file",
    "conflicts.toggle-base",
    "conflicts.toggle-commit-diff",
    "conflicts.toggle-view",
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

/// Runs a Command that needs no window. False if it needs a window or belongs to one.
pub fn run_app(name: &str, cx: &mut App) -> bool {
    match name {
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
        "app.settings" => settings::open(cx),
        "app.hide" => cx.hide(),
        "app.hide-others" => cx.hide_other_apps(),
        "app.show-all" => cx.unhide_other_apps(),
        "app.quit" => cx.quit(),
        "file.new" => {
            view::open(false, cx);
        }
        "queue.refresh" => {
            if let Some(queue) = queue::get(cx) {
                queue.update(cx, |queue, cx| queue.refresh(cx));
            }
        }
        "window.front" => {
            if cx.windows().is_empty() {
                view::open(false, cx);
            }
            cx.activate(true);
        }
        _ => return false,
    }
    true
}

/// Runs a Command when no window handled it — for instance, after every window is closed while Red Pen stays in the
/// menu bar. Commands that show a dialog open a window first.
pub fn run_without_window(name: &str, cx: &mut App) -> bool {
    if run_app(name, cx) {
        return true;
    }
    match name {
        "app.about" | "app.check-updates" | "app.keys" | "app.install-cli"
        | "app.install-skill" => {
            cx.activate(true);
            let front = cx
                .active_window()
                .or_else(|| cx.windows().first().copied())
                .or_else(|| view::open(false, cx));
            if let Some(front) = front {
                let _ = front.update(cx, |_, window, cx| run(name, window, cx));
            }
            true
        }
        _ => false,
    }
}

/// Runs a Command that isn't one window's own, in `window`. False if it's not one of these.
pub fn run(name: &str, window: &mut Window, cx: &mut App) -> bool {
    if run_app(name, cx) {
        return true;
    }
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
        "app.palette" => palette::open(window, cx, None),
        "file.close" => window.remove_window(),
        // A window with no tabs of its own closes, as the Mac's ⌘W does.
        "tab.close" => window.remove_window(),
        // Only the main window has tabs, or anything to step back out of.
        "tab.next" | "tab.previous" | "tab.keep" | "view.back" => {}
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

/// Says how something went, in a Toast that goes by itself: a result isn't worth a window that waits to be dismissed.
pub fn tell(title: &str, detail: &str, window: &mut Window, cx: &mut App) {
    Toast::new(format!("{title}. {detail}"))
        .key("command-result")
        .show(window, cx);
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{
        AppContext as _, Context, FocusHandle, InteractiveElement as _, IntoElement, Render,
        TestAppContext, Window, div,
    };

    use super::{run, run_without_window};
    use crate::shortcuts::RunAction;

    struct WindowView {
        focus: FocusHandle,
        handled: Rc<Cell<usize>>,
    }

    impl Render for WindowView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let handled = self.handled.clone();
            div()
                .track_focus(&self.focus)
                .on_action(move |action: &RunAction, window, cx| {
                    handled.set(handled.get() + 1);
                    run(action.name, window, cx);
                })
        }
    }

    #[gpui_kit::test]
    fn app_commands_run_when_no_windows_are_open(cx: &mut TestAppContext) {
        let ran = Rc::new(Cell::new(false));
        let ran_flag = ran.clone();
        cx.update(|cx| {
            cx.on_action(move |action: &RunAction, cx| {
                if run_without_window(action.name, cx) {
                    ran_flag.set(true);
                }
            });
            cx.dispatch_action(&RunAction { name: "app.quit" });
        });
        cx.run_until_parked();
        assert!(
            ran.get(),
            "app.quit is handled at the app level even when every window is closed"
        );
    }

    #[gpui_kit::test]
    fn app_level_action_handler_does_not_double_run_when_a_window_handles_it(
        cx: &mut TestAppContext,
    ) {
        let window_handled = Rc::new(Cell::new(0));
        let app_handled = Rc::new(Cell::new(0));
        let wh = window_handled.clone();
        let ah = app_handled.clone();
        cx.update(|cx| {
            cx.on_action(move |action: &RunAction, cx| {
                ah.set(ah.get() + 1);
                run_without_window(action.name, cx);
            });
        });
        let handle = cx.add_window(|window, cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            WindowView { focus, handled: wh }
        });
        let _ = cx.update_window(handle.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_action(Box::new(RunAction { name: "tab.next" }), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            window_handled.get(),
            1,
            "the open window handles the action"
        );
        assert_eq!(
            app_handled.get(),
            0,
            "the app-level fallback does not run when the window already handled it"
        );
    }
}
