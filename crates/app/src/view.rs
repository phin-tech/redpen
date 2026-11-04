//! The window: the Review Queue and Your Pulls, a section at a time, driven from the keyboard.

use gpui_kit::component::{ActiveTheme, StyledExt as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::{Timestamp, Zoned};
use redpen_core::{Item, Lists, Section, SnoozeFor};
use rust_i18n::t;

use crate::commands::{self, COMMANDS};
use crate::shortcuts::{CONTEXT, RunAction};
use crate::{queue, restore, theme};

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
    /// The selected pull request, by `Pull::key`, so it stays selected when a refresh reorders the lists.
    selected: Option<String>,
    scroll: ScrollHandle,
    _appearance: Subscription,
    _bounds: Subscription,
    _queue: Option<Subscription>,
}

impl MainView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        theme::pick_mode(window, cx);
        let appearance =
            cx.observe_window_appearance(window, |_, window, cx| theme::pick_mode(window, cx));
        let bounds =
            cx.observe_window_bounds(window, |_, window, cx| restore::remember(window, cx));
        let queue = queue::get(cx).map(|queue| cx.observe(&queue, |_, _, cx| cx.notify()));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            selected: None,
            scroll: ScrollHandle::new(),
            _appearance: appearance,
            _bounds: bounds,
            _queue: queue,
        }
    }

    fn lists(&self, cx: &App) -> Lists {
        queue::get(cx)
            .map(|queue| queue.read(cx).lists.clone())
            .unwrap_or_default()
    }

    /// Where the selection is among every row, the first row if it's on none.
    fn position(&self, lists: &Lists) -> Option<usize> {
        let rows: Vec<&Item> = lists.rows().collect();
        if rows.is_empty() {
            return None;
        }
        let found = self
            .selected
            .as_ref()
            .and_then(|key| rows.iter().position(|item| item.pull.key() == *key));
        Some(found.unwrap_or(0))
    }

    pub fn selected_item(&self, cx: &App) -> Option<Item> {
        let lists = self.lists(cx);
        let at = self.position(&lists)?;
        lists.rows().nth(at).cloned()
    }

    /// Moves the selection to row `to`, kept within the rows.
    fn select(&mut self, to: isize, cx: &mut Context<Self>) {
        let lists = self.lists(cx);
        let count = lists.rows().count();
        if count == 0 {
            return;
        }
        let to = to.clamp(0, count as isize - 1) as usize;
        self.selected = lists.rows().nth(to).map(|item| item.pull.key());
        // Each section's heading is a child of the list too, before its rows.
        let headings = Section::ALL
            .iter()
            .scan(0, |before, section| {
                let rows = lists.section(*section).len();
                let start = *before;
                *before += rows;
                Some((start, rows))
            })
            .filter(|(start, rows)| *rows > 0 && *start <= to)
            .count();
        self.scroll.scroll_to_item(to + headings);
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let lists = self.lists(cx);
        let at = self.position(&lists).map_or(0, |at| at as isize);
        // Nothing selected yet: the first step lands on the first row.
        let by = if self.selected.is_none() { 0 } else { by };
        self.select(at + by, cx);
    }

    /// Holds the selected pull request, keeping the selection where it was in the list.
    fn hold(&mut self, until: Option<SnoozeFor>, cx: &mut Context<Self>) {
        let (Some(item), Some(queue)) = (self.selected_item(cx), queue::get(cx)) else {
            return;
        };
        let at = self.position(&self.lists(cx)).unwrap_or(0) as isize;
        let until = until.map(|choice| choice.until(&Zoned::now()));
        queue.update(cx, |queue, cx| queue.hold(&item, until, cx));
        self.selected = None;
        self.select(at, cx);
    }

    /// Does what a menu item or a shortcut named: the Commands that are this view's own, then the rest.
    fn run(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match name {
            "queue.down" => self.step(1, cx),
            "queue.up" => self.step(-1, cx),
            "queue.top" => self.select(0, cx),
            "queue.bottom" => self.select(isize::MAX, cx),
            "queue.open" => {
                if let Some(item) = self.selected_item(cx) {
                    cx.open_url(&item.pull.url);
                }
            }
            "queue.copy" => {
                if let Some(item) = self.selected_item(cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(item.pull.url));
                }
            }
            "queue.snooze-later" => self.hold(Some(SnoozeFor::Later), cx),
            "queue.snooze-tomorrow" => self.hold(Some(SnoozeFor::Tomorrow), cx),
            "queue.snooze-monday" => self.hold(Some(SnoozeFor::Monday), cx),
            "queue.dismiss" => self.hold(None, cx),
            "queue.undo" => {
                if let Some(queue) = queue::get(cx) {
                    queue.update(cx, |queue, cx| queue.undo(cx));
                }
            }
            _ => {
                let ran = commands::run(name, window, cx);
                debug_assert!(ran || !COMMANDS.contains(&name), "{name} has no case here");
            }
        }
    }

    fn row(&self, item: &Item, selected: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let pull = &item.pull;
        let url = pull.url.clone();
        h_flex()
            .id(SharedString::from(pull.key()))
            .debug_selector({
                let key = pull.key();
                move || key
            })
            .w_full()
            .gap_3()
            .px_3()
            .py_1p5()
            .rounded_md()
            .when(selected, |row| {
                row.bg(theme.list_active)
                    .border_1()
                    .border_color(theme.list_active_border)
            })
            .hover(|row| row.bg(theme.list_hover))
            .on_click(move |_, _, cx| cx.open_url(&url))
            .child(
                div()
                    .w(px(220.))
                    .flex_none()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(format!("{}#{}", pull.repo, pull.number)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(pull.title.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(item.status()),
            )
            .child(
                div()
                    .w(px(36.))
                    .flex_none()
                    .text_sm()
                    .text_right()
                    .text_color(theme.muted_foreground)
                    .child(age(pull.activity)),
            )
            .into_any_element()
    }

    fn footer(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let (refreshing, refreshed, errors, held) = match queue::get(cx) {
            Some(queue) => {
                let queue = queue.read(cx);
                (
                    queue.refreshing,
                    queue.refreshed,
                    queue.errors.clone(),
                    queue.lists.held,
                )
            }
            None => (false, None, vec![], 0),
        };
        let mut said = vec![];
        if refreshing {
            said.push(t!("Refreshing…").into_owned());
        } else if let Some(at) = refreshed {
            said.push(match age(at).as_str() {
                "now" => t!("Refreshed just now").into_owned(),
                ago => t!("Refreshed %{age} ago", age = ago).into_owned(),
            });
        }
        if held > 0 {
            said.push(t!("%{count} snoozed or dismissed (u to undo)", count = held).into_owned());
        }
        v_flex()
            .px_3()
            .py_1()
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(said.join(" · "))
            .children(
                errors
                    .into_iter()
                    .map(|error| div().text_color(theme.danger).child(error)),
            )
    }
}

/// How long ago `at` was, shortly: `5m`, `3h`, `2d`.
fn age(at: Timestamp) -> String {
    let seconds = Timestamp::now().as_second() - at.as_second();
    match seconds.max(0) {
        s if s < 60 => "now".to_string(),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

impl Render for MainView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lists = self.lists(cx);
        let at = self.selected.as_ref().and(self.position(&lists));
        let accounts = queue::get(cx).map_or(0, |queue| queue.read(cx).accounts.len());
        let theme = cx.theme();
        let mut children: Vec<AnyElement> = vec![];
        let mut index = 0;
        for section in Section::ALL {
            let items = lists.section(section);
            if items.is_empty() {
                continue;
            }
            children.push(
                div()
                    .px_3()
                    .pt_3()
                    .pb_1()
                    .text_xs()
                    .font_semibold()
                    .text_color(theme.muted_foreground)
                    .child(format!("{} · {}", t!(section.title()), items.len()))
                    .into_any_element(),
            );
            for item in items {
                children.push(self.row(item, at == Some(index), cx));
                index += 1;
            }
        }
        let empty = if accounts == 0 && children.is_empty() {
            Some(t!("No accounts yet. Sign in with `gh auth login`, then press r.").into_owned())
        } else if children.is_empty() {
            Some(t!("Nothing's waiting on you.").into_owned())
        } else {
            None
        };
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
            .child(match empty {
                Some(empty) => v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_foreground)
                    .child(empty)
                    .into_any_element(),
                None => v_flex()
                    .id("rows")
                    .flex_1()
                    .px_2()
                    .pb_2()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(children)
                    .into_any_element(),
            })
            .child(self.footer(cx))
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: the kit's `test` macro would shadow the `#[test]` it expands to.
    use super::MainView;
    use crate::commands::COMMANDS;
    use crate::shortcuts::SHORTCUTS;
    use crate::{database, palette, queue, shortcuts, theme};
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext as _, Context, Entity, TestAppContext, VisualTestContext};
    use jiff::Timestamp;
    use redpen_core::{Checks, Pull, Reviewer};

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

    /// Someone else's pull request, number `number`, asking you to review it.
    fn asked(number: u64) -> Pull {
        let at: Timestamp = format!("2026-11-0{number}T09:00:00Z").parse().unwrap();
        Pull {
            account: 1,
            viewer: "me".to_string(),
            repo: "phin-tech/redpen".to_string(),
            number,
            title: format!("Pull {number}"),
            url: format!("https://github.com/phin-tech/redpen/pull/{number}"),
            author: "ana".to_string(),
            draft: false,
            opened: at,
            activity: at,
            head: "b".to_string(),
            last_commit_at: None,
            last_reply: None,
            requested: vec![Reviewer::User("me".to_string())],
            reviews: vec![],
            checks: Checks::Passing,
            conflicts: false,
        }
    }

    /// The window, showing three Direct Requests.
    fn showing_three(cx: &mut TestAppContext) -> (Entity<MainView>, &mut VisualTestContext) {
        cx.update(|cx| {
            database::init(cx);
            queue::init(cx);
            let queue = queue::get(cx).unwrap();
            queue.update(cx, |queue, cx| {
                queue.show(vec![asked(1), asked(2), asked(3)], cx)
            });
        });
        open(cx)
    }

    fn selected(view: &Entity<MainView>, cx: &mut VisualTestContext) -> Option<u64> {
        view.read_with(cx, |view, cx| {
            view.selected_item(cx).map(|item| item.pull.number)
        })
    }

    #[gpui_kit::test]
    fn j_and_k_move_and_gg_and_shift_g_jump(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j j");
        assert_eq!(selected(&view, cx), Some(2));
        cx.simulate_keystrokes("shift-g");
        assert_eq!(selected(&view, cx), Some(3));
        cx.simulate_keystrokes("j");
        assert_eq!(selected(&view, cx), Some(3), "the last row stays the last");
        cx.simulate_keystrokes("k g g");
        assert_eq!(selected(&view, cx), Some(1));
    }

    #[gpui_kit::test]
    fn d_dismisses_and_u_brings_it_back(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j j d");
        let held = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| queue::get(cx).unwrap().read(cx).lists.held)
        };
        assert_eq!(held(cx), 1);
        assert_eq!(
            selected(&view, cx),
            Some(3),
            "the selection stays where it was"
        );
        cx.simulate_keystrokes("s t");
        assert_eq!(held(cx), 2);
        cx.simulate_keystrokes("u u");
        assert_eq!(held(cx), 0);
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
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j cmd-k");
        cx.simulate_input("jump to bottom");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(selected(&view, cx), Some(3));
    }

    #[gpui_kit::test]
    fn the_bundled_themes_load_as_light_and_dark(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
        });
    }
}
