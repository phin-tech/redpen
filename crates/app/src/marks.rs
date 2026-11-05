//! Mark… (`m m`): asks for a word of your own to mark the selected pull request with, beside the usual ones `m w`,
//! `m b`, `m t` and `m r` put on. A word it has already is taken off, as those keys do.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::*;
use redpen_core::{mark_said, mark_word};
use rust_i18n::t;

/// Asks for a mark, saying which are on the pull request (`on`) and which others are in use (`used`), and gives
/// `toggle` the word as it's kept.
pub fn ask(
    on: Vec<String>,
    used: Vec<String>,
    window: &mut Window,
    cx: &mut App,
    toggle: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let word = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t!("A word of your own, or one in use").into_owned())
    });
    let toggle = Rc::new(toggle);
    // Return reaches both the box and the dialog, and a mark toggled twice is no mark, so only the first counts.
    let done = Rc::new(Cell::new(false));
    let keep = {
        let word = word.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            if done.get() {
                return true;
            }
            let Some(typed) = mark_word(&word.read(cx).value()) else {
                return false;
            };
            done.set(true);
            toggle(typed, window, cx);
            true
        })
    };
    // Return in the box marks it, as the button does.
    {
        let keep = keep.clone();
        window
            .subscribe(&word, cx, move |_, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && keep(window, cx) {
                    window.close_dialog(cx);
                }
            })
            .detach();
    }
    let said = |marks: &[String]| {
        marks
            .iter()
            .map(|mark| mark_said(mark))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let others: Vec<String> = used.into_iter().filter(|mark| !on.contains(mark)).collect();
    let on_said = (!on.is_empty()).then(|| t!("On it: %{marks}", marks = said(&on)).into_owned());
    let others_said =
        (!others.is_empty()).then(|| t!("In use: %{marks}", marks = said(&others)).into_owned());
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            word.read(cx).focus_handle(cx).focus(window, cx);
        }
        let keep = keep.clone();
        let muted = cx.theme().muted_foreground;
        dialog
            // In rems, so it grows with the text size in Settings.
            .w(rems(24.).to_pixels(window.rem_size()))
            .title(t!("Mark").into_owned())
            .child(
                v_flex()
                    .gap_2()
                    .child(Input::new(&word).h(px(32.)))
                    .children(
                        [on_said.clone(), others_said.clone()]
                            .into_iter()
                            .flatten()
                            .map(|line| div().text_sm().text_color(muted).child(line)),
                    ),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new()
                            .trigger(|button| button.label(t!("Cancel").into_owned())),
                    )
                    .child(
                        DialogAction::new()
                            .child(Button::new("mark").primary().label(t!("Mark").into_owned())),
                    ),
            )
            .on_ok(move |_, window, cx| keep(window, cx))
    });
}
