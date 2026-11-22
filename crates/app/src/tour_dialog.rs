//! Build / Rebuild Tour… dialog: lets you add per-run focus instructions (or click quick focus chips) and override
//! the diagram setting for this tour, while keeping Return as an instant 1-keystroke submit.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::TourDiagrams;
use rust_i18n::t;
use typecase::settings::Choice;

/// Quick one-click focus presets that append cleanly into the focus box.
const PRESETS: [(&str, &str); 6] = [
    ("risks", "Risks & edge cases"),
    ("flow", "Data flow & state"),
    ("api", "API & contract changes"),
    ("errors", "Error handling"),
    ("concurrency", "Concurrency & locking"),
    ("tests", "Tests & coverage"),
];

/// Opens a focused dialog to customize a tour before building (or rebuilding) it: optional focus instructions,
/// quick focus chips, and a per-run diagram mode override.
pub fn ask(
    rebuilding: bool,
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(String, TourDiagrams, &mut Window, &mut App) + 'static,
) {
    let settings = crate::settings::current(cx);
    let default_diagrams = settings.tour_diagrams;
    let has_standing = !settings.tour_instructions.trim().is_empty();

    let focus = cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(2, 5)
            .submit_on_enter(true)
            .placeholder(
                t!("e.g. auth flow, error handling, database migrations, skip tests…").into_owned(),
            )
    });
    let diagrams = Rc::new(Cell::new(default_diagrams));
    let build = Rc::new(build);
    let done = Rc::new(Cell::new(false));
    let submit = {
        let focus = focus.clone();
        let diagrams = diagrams.clone();
        let build = build.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            if done.get() {
                return true;
            }
            done.set(true);
            let text = focus.read(cx).value().trim().to_string();
            build(text, diagrams.get(), window, cx);
            true
        })
    };
    {
        let submit = submit.clone();
        window
            .subscribe(
                &focus,
                cx,
                move |_, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } if submit(window, cx) => {
                        window.close_dialog(cx)
                    }
                    InputEvent::Change => window.refresh(),
                    _ => {}
                },
            )
            .detach();
    }

    let first_build = Cell::new(true);
    let title = if rebuilding {
        t!("Rebuild Tour")
    } else {
        t!("Build a Tour")
    }
    .into_owned();
    let commit = if rebuilding {
        t!("Rebuild Tour")
    } else {
        t!("Build Tour")
    }
    .into_owned();

    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            focus.read(cx).focus_handle(cx).focus(window, cx);
        }
        let submit = submit.clone();
        let chosen_diagrams = diagrams.get();
        let diagrams_choice = diagrams.clone();
        let options = TourDiagrams::ALL.map(|mode| match mode {
            TourDiagrams::Always => t!("Always").into_owned(),
            TourDiagrams::WhenHelpful => t!("When helpful").into_owned(),
            TourDiagrams::Off => t!("Never").into_owned(),
        });
        let current_text = focus.read(cx).value().to_string();
        let preset_chips = h_flex().flex_wrap().gap_1p5().children(
            PRESETS.iter().map(|(id, label)| {
                let phrase = t!(*label).into_owned();
                let active = current_text
                    .to_lowercase()
                    .contains(&phrase.to_lowercase());
                let focus = focus.clone();
                let phrase_click = phrase.clone();
                Button::new(SharedString::from(format!("tour-preset-{id}")))
                    .xsmall()
                    .when_else(
                        active,
                        |b| b.outline().selected(true).toggled(true),
                        |b| b.outline(),
                    )
                    .label(phrase)
                    .on_click(move |_, window, cx| {
                        focus.update(cx, |state, cx| {
                            let now = state.value().trim().to_string();
                            let next = if now.is_empty() {
                                phrase_click.clone()
                            } else if now
                                .to_lowercase()
                                .contains(&phrase_click.to_lowercase())
                            {
                                now
                            } else {
                                format!("{now}; {phrase_click}")
                            };
                            state.set_value(next, window, cx);
                        });
                    })
            }),
        );
        dialog
            .w(rems(28.).to_pixels(window.rem_size()))
            .title(title.clone())
            .child(
                v_flex()
                    .gap_3()
                    .child(crate::form::field(
                        t!("What to focus on (optional)").into_owned(),
                        Textarea::new(&focus),
                        cx,
                    ))
                    .child(preset_chips)
                    .child(crate::form::field(
                        t!("Flow diagram").into_owned(),
                        Choice::new(
                            "tour-dialog-diagrams",
                            options,
                            TourDiagrams::ALL
                                .iter()
                                .position(|mode| *mode == chosen_diagrams),
                        )
                        .on_choose(move |ix, window, _| {
                            diagrams_choice.set(TourDiagrams::ALL[ix]);
                            window.refresh();
                        }),
                        cx,
                    ))
                    .when(has_standing, |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    t!(
                                        "Your extra tour instructions from Settings will also be included."
                                    )
                                    .into_owned(),
                                ),
                        )
                    }),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new()
                            .trigger(|button| button.label(t!("Cancel").into_owned())),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("tour-dialog-build")
                                .primary()
                                .label(commit.clone()),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| submit(window, cx))
    });
}
