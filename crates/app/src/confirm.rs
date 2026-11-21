//! One way to ask before something that can't be taken back: a themed alert over the window, its commit button red when
//! what it does is destructive. Every confirmation in the app goes through here, so they look and answer alike.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::*;
use rust_i18n::t;

/// Asks `title`, with `detail` under it, and runs `yes` if `ok` is chosen. Escape and Cancel put it away and do
/// nothing. `danger` makes `ok` red, for a delete or an abort.
pub fn confirm(
    title: String,
    detail: String,
    ok: String,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    yes: impl Fn(&mut Window, &mut App) + 'static,
) {
    let yes = Rc::new(yes);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let yes = yes.clone();
        alert
            .confirm()
            .title(title.clone())
            .description(detail.clone())
            .ok_text(ok.clone())
            .ok_variant(if danger {
                ButtonVariant::Danger
            } else {
                ButtonVariant::Primary
            })
            .cancel_text(t!("Cancel").into_owned())
            .on_ok(move |_, window, cx| {
                yes(window, cx);
                true
            })
    });
}
