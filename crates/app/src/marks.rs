//! Mark… (`m m`): asks for a word of your own to mark the selected pull request with, beside the usual ones `m w`,
//! `m b`, `m t` and `m r` put on. A word it has already is taken off, as those keys do.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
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
        InputState::new(window, cx).placeholder(t!("Type a word, or choose one below").into_owned())
    });
    let toggle = Rc::new(toggle);
    let chosen = toggle.clone();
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
            .subscribe(
                &word,
                cx,
                move |_, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } if keep(window, cx) => window.close_dialog(cx),
                    InputEvent::Change => window.refresh(),
                    _ => {}
                },
            )
            .detach();
    }
    let others: Vec<String> = used.into_iter().filter(|mark| !on.contains(mark)).collect();
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            word.read(cx).focus_handle(cx).focus(window, cx);
        }
        let keep = keep.clone();
        let muted = cx.theme().muted_foreground;
        let empty = mark_word(&word.read(cx).value()).is_none();
        dialog
            // In rems, so it grows with the text size in Settings.
            .w(rems(24.).to_pixels(window.rem_size()))
            .title(t!("Mark").into_owned())
            .child(
                v_flex()
                    .gap_2()
                    .child(crate::form::field(
                        t!("A word of your own").into_owned(),
                        Input::new(&word).h(rems(2.5)),
                        cx,
                    ))
                    .child(chips(t!("On it").into_owned(), "on", &on, &chosen, muted))
                    .child(chips(
                        t!("In use").into_owned(),
                        "used",
                        &others,
                        &chosen,
                        muted,
                    )),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new()
                            .trigger(|button| button.label(t!("Cancel").into_owned())),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("mark")
                                .primary()
                                .disabled(empty)
                                .label(t!("Mark").into_owned()),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| keep(window, cx))
    });
}

/// A row of marks, each a chip that toggles it: those on the pull request come off, the others go on. Nothing is drawn
/// for an empty row.
fn chips(
    title: String,
    id: &'static str,
    marks: &[String],
    toggle: &Rc<impl Fn(String, &mut Window, &mut App) + 'static>,
    muted: Hsla,
) -> Div {
    if marks.is_empty() {
        return div();
    }
    v_flex()
        .gap_1()
        .child(div().text_xs().font_medium().text_color(muted).child(title))
        .child(
            h_flex()
                .gap_1()
                .flex_wrap()
                .children(marks.iter().enumerate().map(|(at, mark)| {
                    let (toggle, word) = (toggle.clone(), mark.clone());
                    Button::new(SharedString::from(format!("{id}-{at}")))
                        .outline()
                        .xsmall()
                        .label(mark_said(mark))
                        .on_click(move |_, window, cx| {
                            toggle(word.clone(), window, cx);
                            window.close_dialog(cx);
                        })
                })),
        )
}
