//! The strip beside the diff marking where every change is, as JetBrains' editor marks them by its scrollbar: added
//! lines green, removed red, changed blue, and a box over what's on screen. A click on a mark goes to that change,
//! and a click elsewhere on the strip to that part of the diff.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::{DiffChangeKind, DiffState};
use gpui_kit::*;
use typecase::shell;

/// How wide the strip is.
const STRIP_WIDTH: f32 = 0.7;
/// The least height a mark is drawn at, so a one-line change in a long diff can still be seen and clicked.
const LEAST_MARK: f32 = 3.;

/// The strip for `state`'s diff, `None` when there's nothing to mark.
pub(crate) fn strip(state: &Entity<DiffState>, cx: &App) -> Option<AnyElement> {
    let overview = state.read(cx).overview();
    if overview.rows == 0 || overview.changes.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let rows = overview.rows as f32;
    let bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::new(Cell::new(None));
    let measured = bounds.clone();
    let clicked = state.downgrade();
    let shown = &overview.shown;
    let marks = overview
        .changes
        .iter()
        .enumerate()
        .map(|(ix, (range, kind))| {
            let colour = match kind {
                DiffChangeKind::Added => theme.success,
                DiffChangeKind::Removed => theme.danger,
                DiffChangeKind::Modified => theme.info,
            };
            let start = range.start;
            let going = state.downgrade();
            div()
                .id(SharedString::from(format!("overview-{ix}")))
                .absolute()
                .left(px(2.))
                .right(px(2.))
                .top(relative(range.start as f32 / rows))
                .h(relative(range.len() as f32 / rows))
                .min_h(px(LEAST_MARK))
                .rounded_sm()
                .bg(colour.opacity(0.85))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = going.update(cx, |state, cx| state.scroll_to_row(start, cx));
                })
        });
    Some(
        div()
            .id("overview")
            .relative()
            .flex_none()
            .h_full()
            .w(rems(STRIP_WIDTH))
            .bg(shell::recessed_colour(theme))
            .border_l_1()
            .border_color(shell::hairline(theme))
            .cursor_pointer()
            .child(
                canvas(move |area, _, _| measured.set(Some(area)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            // What's on screen, under the marks.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(relative(shown.start as f32 / rows))
                    .h(relative(shown.len() as f32 / rows))
                    .min_h(px(LEAST_MARK * 2.))
                    .bg(theme.foreground.opacity(0.08))
                    .border_y_1()
                    .border_color(theme.foreground.opacity(0.15)),
            )
            .children(marks)
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                let Some(area) = bounds.get() else {
                    return;
                };
                let at = (event.position.y - area.top()) / area.size.height.max(px(1.));
                let row = (at.clamp(0., 1.) * rows) as usize;
                let _ = clicked.update(cx, |state, cx| state.scroll_to_row(row, cx));
            })
            .into_any_element(),
    )
}
