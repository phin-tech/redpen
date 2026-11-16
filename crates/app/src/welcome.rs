//! Welcome to Red Pen: a few steps shown once, at the first launch with no Accounts, and again from the Help menu.
//! What the two lists hold, signing in, the keys worth knowing first (with made-up pull requests to try them on),
//! and the menu bar and Open at login.
//!
//! The window around the steps is Typecase's `welcome`; what each step says is here.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_i18n::t;
use typecase::welcome::{self, KeyLine, KeyList, Step, WelcomeFrame};

use crate::shortcuts::{RunAction, written_key_for};
use crate::{commands, database, login_item, queue, restore, settings, view};

/// The keys worth knowing first: what they do, and the Commands whose keys they are.
pub const KEYS: [(&str, &[&str]); 10] = [
    ("Move through the lists", &["queue.down", "queue.up"]),
    (
        "Show or hide the pull request beside them",
        &["queue.preview"],
    ),
    ("Open it in the browser", &["queue.open"]),
    (
        "Snooze for 3 hours, until tomorrow or until Monday",
        &[
            "queue.snooze-later",
            "queue.snooze-tomorrow",
            "queue.snooze-monday",
        ],
    ),
    (
        "Dismiss until something happens, and undo",
        &["queue.dismiss", "queue.undo"],
    ),
    (
        "Mark it reviewed, or with a word of your own",
        &["queue.mark-reviewed", "queue.mark-other"],
    ),
    ("Filter the lists", &["queue.filter"]),
    ("Every command, a key at a time", &["app.leader"]),
    ("Find any command by name", &["app.palette"]),
    ("Every key", &["app.keys"]),
];

/// The Welcome window, if it's open.
struct Open(AnyWindowHandle);

impl Global for Open {}

/// Opens Welcome at a first launch: once, and only with no Accounts yet, so someone who already has Red Pen set up
/// isn't shown it on updating.
pub fn open_if_new(cx: &mut App) {
    if cfg!(feature = "screenshot") || queue::showing_sample() || restore::welcomed(cx) {
        return;
    }
    restore::set_welcomed(cx);
    if database::accounts(cx).is_empty() {
        open(cx);
    }
}

/// Opens Welcome, or brings it forward if it's open already.
pub fn open(cx: &mut App) {
    if let Some(Open(handle)) = cx.try_global::<Open>()
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let options = WindowOptions {
        show: !cfg!(feature = "screenshot"),
        focus: !cfg!(feature = "screenshot"),
        ..welcome::window_options(t!("Welcome to %{app}", app = "Red Pen").into_owned(), cx)
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| WelcomeView::new(window, cx))
    }) {
        Ok((handle, _)) => cx.set_global(Open(handle)),
        Err(error) => tracing::error!("the Welcome window didn't open: {error}"),
    }
}

/// `ctrl+alt+super+Space`, as `global-hotkey` reads the setting, as a Mac shows it: ⌃⌥⌘Space.
pub fn hotkey_said(hotkey: &str) -> String {
    let keys: Vec<String> = hotkey
        .split('+')
        .map(|key| {
            let key = key.trim().to_lowercase();
            match key.as_str() {
                "super" | "cmd" | "command" | "meta" => "cmd".to_string(),
                "control" => "ctrl".to_string(),
                "option" => "alt".to_string(),
                _ => key
                    .strip_prefix("key")
                    .or_else(|| key.strip_prefix("digit"))
                    .filter(|rest| !rest.is_empty())
                    .unwrap_or(&key)
                    .to_string(),
            }
        })
        .collect();
    crate::shortcuts::symbols(&keys.join("-"))
}

/// Typecase's Welcome, in a view that runs Red Pen's Commands, so `cmd-q` and the rest work in its window too.
pub struct WelcomeView {
    frame: Entity<WelcomeFrame>,
    _queue: Option<Subscription>,
}

impl WelcomeView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let steps = vec![
            Step::new(t!("Two Lists").into_owned(), |_, cx| lists(cx)),
            Step::new(t!("Sign In").into_owned(), |_, cx| sign_in(cx)),
            Step::new(t!("Keys").into_owned(), |_, _| keys()),
            Step::new(t!("Always at Hand").into_owned(), |_, cx| at_hand(cx)),
        ];
        // Signing in through gh, or in Settings, shows here as soon as the queue knows.
        let observed = queue::get(cx).map(|queue| cx.observe(&queue, |_, _, cx| cx.notify()));
        WelcomeView {
            frame: cx.new(|cx| {
                WelcomeFrame::new(
                    t!("Welcome to %{app}", app = "Red Pen").into_owned(),
                    steps,
                    window,
                    cx,
                )
            }),
            _queue: observed,
        }
    }
}

impl Render for WelcomeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .key_context("Welcome")
            .on_action(cx.listener(|_, action: &RunAction, window, cx| {
                commands::run(action.name, window, cx);
            }))
            .child(self.frame.clone())
    }
}

fn paragraph(text: std::borrow::Cow<str>) -> impl IntoElement {
    div().child(text.into_owned())
}

fn lists(cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let term = |name: String, means: String| {
        v_flex()
            .gap_0p5()
            .child(div().font_semibold().child(name))
            .child(div().text_sm().text_color(muted).child(means))
    };
    v_flex()
        .gap_4()
        .child(paragraph(t!(
            "Red Pen keeps you on top of pull requests in two lists, from every account you add, on GitHub, \
             Forgejo or Gitea."
        )))
        .child(
            v_flex()
                .gap_3()
                .child(term(
                    t!("Review Queue").into_owned(),
                    t!(
                        "What's waiting on your review: asked of you by name, or new since you reviewed it. \
                         Requests to a team you're on are shown apart."
                    )
                    .into_owned(),
                ))
                .child(term(
                    t!("Your Pulls").into_owned(),
                    t!(
                        "The ones you opened, by whose move it is: Your Move when changes are asked for, checks \
                         fail or it's ready to merge, else Waiting on Others. Drafts are kept apart."
                    )
                    .into_owned(),
                ))
                .child(term(
                    t!("Following").into_owned(),
                    t!("Repositories you choose to follow, for what asks nothing of you.").into_owned(),
                )),
        )
        .into_any_element()
}

fn sign_in(cx: &mut App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let accounts = database::accounts(cx);
    let (refreshing, step) = queue::get(cx).map_or((false, None), |queue| {
        let queue = queue.read(cx);
        (queue.refreshing, queue.steps.last().cloned())
    });
    v_flex()
        .gap_4()
        .child(paragraph(t!(
            "Red Pen signs in to GitHub through gh by itself when gh is signed in. For Forgejo, Gitea or another \
             GitHub account, add a token in Settings."
        )))
        .child(if accounts.is_empty() {
            v_flex()
                .gap_1()
                .child(t!("No accounts yet.").into_owned())
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(t!("In a terminal, run `gh auth login`, then check again.").into_owned()),
                )
                .into_any_element()
        } else {
            v_flex()
                .gap_1()
                .children(accounts.iter().map(|account| {
                    h_flex()
                        .gap_2()
                        .child(format!("{} @ {}", account.login, account.host))
                        .child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child(account.forge.name()),
                        )
                }))
                .into_any_element()
        })
        .child(
            h_flex()
                .gap_2()
                .child(
                    Button::new("check")
                        .outline()
                        .loading(refreshing)
                        .label(t!("Check Again").into_owned())
                        .on_click(|_, _, cx| queue::refresh(cx)),
                )
                .child(
                    Button::new("settings")
                        .outline()
                        .label(t!("Add an Account in Settings…").into_owned())
                        .on_click(|_, _, cx| {
                            settings::open_at(Some(settings::Section::Accounts), cx);
                        }),
                ),
        )
        .when_some(step.filter(|_| refreshing), |this, step| {
            this.child(div().text_sm().text_color(muted).child(step))
        })
        .into_any_element()
}

fn keys() -> AnyElement {
    let lines = KEYS.iter().map(|(said, names)| {
        names
            .iter()
            .filter_map(|name| written_key_for(name))
            .fold(KeyLine::new(t!(*said).into_owned()), KeyLine::keys)
    });
    v_flex()
        .gap_4()
        .child(paragraph(t!(
            "Red Pen is made for the keyboard. These are the keys worth knowing first; the rest are in the menus. A tour on \
             made-up pull requests shows where things are, and is in the Help menu after."
        )))
        .child(KeyList::new().lines(lines))
        .child(
            h_flex().child(
                Button::new("examples")
                    .primary()
                    .label(t!("Take a Tour on Made-Up Pull Requests").into_owned())
                    .on_click(|_, _, cx| {
                        view::open_guide(crate::guides::Guide::Overview, cx);
                    }),
            ),
        )
        .into_any_element()
}

fn at_hand(cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let hotkey = hotkey_said(&settings::current(cx).hotkey);
    v_flex()
        .gap_4()
        .child(paragraph(t!(
            "Closing the window leaves Red Pen in the menu bar, counting what's waiting on you and asking again \
             every few minutes."
        )))
        .child(paragraph(t!(
            "%{keys} brings it forward from any app. Settings can change that, and how often it asks.",
            keys = hotkey
        )))
        .child(
            v_flex()
                .gap_1()
                .child(
                    Switch::new("login")
                        .label(t!("Open %{app} at login", app = "Red Pen").into_owned())
                        .checked(login_item::is_on())
                        .on_click(|on, window, _| {
                            if let Err(error) = login_item::set(*on) {
                                tracing::warn!("open at login not changed: {error:#}");
                            }
                            window.refresh();
                        }),
                )
                .when(login_item::needs_approval(), |this| {
                    this.child(div().text_sm().text_color(muted).child(
                        t!("Allow it in System Settings › General › Login Items.").into_owned(),
                    ))
                }),
        )
        .child(
            div()
                .text_sm()
                .text_color(muted)
                .child(t!("Welcome is in the Help menu, should you want it again.").into_owned()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{KEYS, hotkey_said, open_if_new};
    use crate::commands::COMMANDS;
    use crate::shortcuts::{key_for, written_key_for};
    use crate::{database, queue, restore, settings, theme};
    use gpui_kit::{Keystroke, TestAppContext};
    use redpen_core::{Forge, TokenSource};

    fn launch(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            settings::in_memory(cx);
            restore::in_memory(cx);
            database::init(cx);
            queue::init(cx);
        });
    }

    #[gpui_kit::test]
    fn welcome_opens_at_the_first_launch_and_not_again(cx: &mut TestAppContext) {
        launch(cx);
        cx.update(open_if_new);
        assert_eq!(cx.windows().len(), 1, "Welcome opened");
        assert!(cx.update(|cx| restore::welcomed(cx)));
        cx.update(|cx| cx.windows()[0].update(cx, |_, window, _| window.remove_window()))
            .unwrap();
        cx.run_until_parked();
        cx.update(open_if_new);
        assert_eq!(cx.windows().len(), 0, "not again");
    }

    #[gpui_kit::test]
    fn someone_with_accounts_already_is_not_welcomed_on_updating(cx: &mut TestAppContext) {
        launch(cx);
        cx.update(|cx| {
            database::add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh, cx);
            open_if_new(cx);
        });
        assert_eq!(cx.windows().len(), 0);
        assert!(
            cx.update(|cx| restore::welcomed(cx)),
            "nor at the launch after, if they remove them"
        );
    }

    #[test]
    fn every_key_welcome_shows_is_a_bound_command_gpui_can_read() {
        for (said, names) in KEYS {
            for name in names {
                assert!(
                    COMMANDS.contains(name),
                    "{name}, for {said}, isn't a Command"
                );
                assert!(key_for(name).is_some(), "{name}, for {said}, has no key");
                for stroke in written_key_for(name).unwrap().split_whitespace() {
                    assert!(
                        Keystroke::parse_with_os(stroke, gpui_kit::OperatingSystem::Mac).is_ok(),
                        "{name}'s {stroke} doesn't read as a key"
                    );
                }
            }
        }
    }

    #[test]
    fn the_shortcut_to_bring_red_pen_forward_reads_as_a_mac_writes_it() {
        assert_eq!(hotkey_said("ctrl+alt+super+Space"), "⌃⌥⌘Space");
        assert_eq!(hotkey_said("ctrl+alt+super+KeyN"), "⌃⌥⌘N");
        assert_eq!(hotkey_said("alt+Digit1"), "⌥1");
    }
}
