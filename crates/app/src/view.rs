//! The window's content. Replace the Tally with the app's own; the title bar, Commands and focus are the parts worth
//! keeping.

use gpui_kit::component::{
    ActiveTheme, TitleBar,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::*;
use redpen_core::Tally;
use rust_i18n::t;

use crate::commands::{self, COMMANDS};
use crate::shortcuts::{CONTEXT, RunAction};
use crate::{restore, theme};

/// Opens a window on the app; with `remembered`, where the last one was when the app quit.
pub fn open(remembered: bool, cx: &mut App) -> Option<AnyWindowHandle> {
    open_with(remembered, cx, MainView::new)
}

/// Opens a window on the view `build` makes.
pub fn open_with(
    remembered: bool,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<MainView>) -> MainView,
) -> Option<AnyWindowHandle> {
    // `REDPEN_WIDTH` narrows a capture, for checking a layout at a width of its own.
    let width = std::env::var("REDPEN_WIDTH")
        .ok()
        .filter(|_| cfg!(feature = "screenshot"))
        .and_then(|width| width.parse().ok())
        .unwrap_or(900.);
    let centered = WindowBounds::Windowed(Bounds::centered(None, size(px(width), px(640.)), cx));
    let restored = remembered && !cfg!(feature = "screenshot");
    let bounds = restored.then(|| restore::bounds(cx)).flatten();
    let options = WindowOptions {
        window_bounds: Some(bounds.unwrap_or(centered)),
        window_min_size: Some(size(px(480.), px(320.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Red Pen".into()),
            ..TitleBar::title_bar_options()
        }),
        // Captures run hidden, so they never take over the screen.
        show: !cfg!(feature = "screenshot"),
        focus: !cfg!(feature = "screenshot"),
        ..TitleBar::window_options()
    };
    match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| build(window, cx))) {
        Ok((handle, _view)) => Some(handle),
        Err(error) => {
            tracing::error!("no window: {error}");
            None
        }
    }
}

pub struct MainView {
    focus: FocusHandle,
    pub tally: Tally,
    _appearance: Subscription,
    _bounds: Subscription,
}

impl MainView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        theme::pick_mode(window, cx);
        let appearance =
            cx.observe_window_appearance(window, |_, window, cx| theme::pick_mode(window, cx));
        let bounds =
            cx.observe_window_bounds(window, |_, window, cx| restore::remember(window, cx));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            tally: Tally::default(),
            _appearance: appearance,
            _bounds: bounds,
        }
    }

    /// Does what a menu item or a shortcut named: the Commands that are this view's own, then the rest.
    fn run(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match name {
            "tally.add" => {
                self.tally.add();
                crate::database::record(self.tally.count(), cx);
                cx.notify();
            }
            "tally.clear" => {
                self.tally.clear();
                crate::database::record(self.tally.count(), cx);
                cx.notify();
            }
            _ => {
                let ran = commands::run(name, window, cx);
                debug_assert!(ran || !COMMANDS.contains(&name), "{name} has no case here");
            }
        }
    }
}

impl Render for MainView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, action: &RunAction, window, cx| {
                this.run(action.name, window, cx);
            }))
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(TitleBar::new().child("Red Pen"))
            .child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .child(div().text_3xl().child(self.tally.count().to_string()))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div().debug_selector(|| "add".into()).child(
                                    Button::new("add")
                                        .primary()
                                        .label(t!("Add one").into_owned())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.run("tally.add", window, cx);
                                        })),
                                ),
                            )
                            .child(
                                Button::new("clear")
                                    .outline()
                                    .label(t!("Clear").into_owned())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run("tally.clear", window, cx);
                                    })),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: the kit's `test` macro would shadow the `#[test]` it expands to.
    use super::MainView;
    use crate::commands::COMMANDS;
    use crate::shortcuts::SHORTCUTS;
    use crate::{palette, shortcuts, theme};
    use gpui_kit::base::Root;
    use gpui_kit::{
        AppContext as _, Context, Entity, Modifiers, TestAppContext, VisualTestContext,
    };

    /// Opens a window under the Root the app runs in, whose own bindings are part of what keys do.
    fn open(cx: &mut TestAppContext) -> (Entity<MainView>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            cx.bind_keys(shortcuts::bindings());
        });
        let view = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (_, cx) = cx.add_window_view(|window, cx: &mut Context<Root>| {
            let main = cx.new(|cx| MainView::new(window, cx));
            *view.borrow_mut() = Some(main.clone());
            Root::new(main, window, cx)
        });
        let view = view.borrow_mut().take().unwrap();
        (view, cx)
    }

    #[gpui_kit::test]
    fn the_keyboard_adds_to_the_tally_and_clears_it(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        cx.simulate_keystrokes("space space");
        view.read_with(cx, |view, _| assert_eq!(view.tally.count(), 2));
        cx.simulate_keystrokes("cmd-backspace");
        view.read_with(cx, |view, _| assert_eq!(view.tally.count(), 0));
    }

    #[gpui_kit::test]
    fn clicking_add_one_adds_one(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        cx.run_until_parked();
        let button = cx.debug_bounds("add").expect("the Add one button is drawn");
        cx.simulate_click(button.center(), Modifiers::default());
        view.read_with(cx, |view, _| assert_eq!(view.tally.count(), 1));
    }

    #[gpui_kit::test]
    fn every_menu_item_and_shortcut_names_a_known_command(_: &mut TestAppContext) {
        for (_, name, _) in SHORTCUTS {
            assert!(COMMANDS.contains(name), "{name}");
        }
        for entry in palette::entries() {
            assert!(
                COMMANDS.contains(&entry.name),
                "{}: {}",
                entry.label,
                entry.name
            );
        }
    }

    #[gpui_kit::test]
    fn every_command_runs_and_can_be_reached(_: &mut TestAppContext) {
        // A debug_assert in `run` only catches a missing case when it's tried; this catches it in `cargo test`.
        let source = [include_str!("view.rs"), include_str!("commands.rs")].concat();
        let in_menus: Vec<_> = palette::entries()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        for name in COMMANDS {
            assert!(
                source.contains(&format!("\"{name}\" =>")),
                "{name} has no case in run"
            );
            let keyed = SHORTCUTS.iter().any(|(_, bound, _)| bound == name);
            assert!(
                in_menus.contains(name) || keyed,
                "{name} is in no menu and has no key"
            );
        }
    }

    #[gpui_kit::test]
    fn the_palette_runs_a_command_in_the_main_view(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        cx.simulate_keystrokes("cmd-k");
        cx.simulate_input("add one");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert_eq!(view.tally.count(), 1));
    }

    #[gpui_kit::test]
    fn the_bundled_themes_load_as_light_and_dark(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
        });
    }
}
