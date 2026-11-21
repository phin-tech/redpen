//! Pieces the dialogs that ask for something share, so their fields are labelled and look alike.

use gpui_kit::component::{ActiveTheme as _, StyledExt as _, v_flex};
use gpui_kit::*;

/// A field under its name, small and muted above the box, as every form in the app shows one.
pub fn field(name: String, input: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().muted_foreground)
                .child(name),
        )
        .child(input)
}
