//! Review a Pull Request… (⌘⇧O): asks for a pull request that asks nothing of you, by `owner/name#12` or its
//! address, to pick to review. It's kept, and listed under Picked, until it's merged or closed or you dismiss it.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, v_flex};
use gpui_kit::*;
use rust_i18n::t;

/// Asks which pull request to review, and gives `pick` what was written. A pull request's address on the clipboard
/// is written in already, since that's where one copied from a browser or a chat is.
pub fn ask(
    window: &mut Window,
    cx: &mut App,
    pick: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let copied = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .filter(|text| redpen_core::pull_to_pick(text).is_some())
        .map(|text| text.trim().to_string());
    let address = cx.new(|cx| {
        let state = InputState::new(window, cx)
            .placeholder(t!("owner/name#12, or its address").into_owned());
        match copied {
            Some(copied) => state.default_value(copied),
            None => state,
        }
    });
    let pick = Rc::new(pick);
    // Return reaches both the box and the dialog, so only the first counts.
    let done = Rc::new(Cell::new(false));
    let keep = {
        let address = address.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            if done.get() {
                return true;
            }
            let typed = address.read(cx).value().trim().to_string();
            if typed.is_empty() {
                return false;
            }
            done.set(true);
            pick(typed, window, cx);
            true
        })
    };
    {
        let keep = keep.clone();
        window
            .subscribe(
                &address,
                cx,
                move |_, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } if keep(window, cx) => window.close_dialog(cx),
                    InputEvent::Change => window.refresh(),
                    _ => {}
                },
            )
            .detach();
    }
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            address.read(cx).focus_handle(cx).focus(window, cx);
        }
        let keep = keep.clone();
        let muted = cx.theme().muted_foreground;
        let empty = address.read(cx).value().trim().is_empty();
        dialog
            // In rems, so it grows with the text size in Settings.
            .w(rems(28.).to_pixels(window.rem_size()))
            .title(t!("Review a Pull Request").into_owned())
            .child(
                v_flex()
                    .gap_2()
                    .child(crate::form::field(
                        t!("Pull request").into_owned(),
                        Input::new(&address).h(rems(2.5)),
                        cx,
                    ))
                    .child(div().text_sm().text_color(muted).child(t!(
                        "One that hasn't asked you. It's listed under Picked until it's merged or closed, or you dismiss it."
                    ))),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new()
                            .trigger(|button| button.label(t!("Cancel").into_owned())),
                    )
                    .child(DialogAction::new().child(
                        Button::new("pick")
                            .primary()
                            .disabled(empty)
                            .label(t!("Review").into_owned()),
                    )),
            )
            .on_ok(move |_, window, cx| keep(window, cx))
    });
}
