//! Saved Searches: filters kept under a name in the settings, to jump back to from View › Saved Searches, ⌘1 to ⌘9,
//! the leader menu or the picker. The filter is kept as the text the filter bar reads (`Filters::query`), so the
//! settings file stays readable and editable by hand.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use rust_i18n::t;

use crate::settings;

/// The Commands that show the first nine Saved Searches, in order; ⌘1 to ⌘9 run them.
pub const SLOTS: [&str; 9] = [
    "search.1", "search.2", "search.3", "search.4", "search.5", "search.6", "search.7", "search.8",
    "search.9",
];

/// Asks for a name and keeps `query` under it. The name of a Saved Search that already has this query is offered,
/// so saving it again renames it rather than making a second.
pub fn save(query: String, window: &mut Window, cx: &mut App) {
    let offered = settings::current(cx)
        .searches
        .into_iter()
        .find(|search| search.query == query)
        .map(|search| search.name)
        .unwrap_or_default();
    let name = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t!("Name").into_owned())
            .default_value(offered)
    });
    // Return reaches both the box and the dialog, so only the first counts.
    let done = Rc::new(Cell::new(false));
    let keep = {
        let name = name.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            if done.get() {
                return true;
            }
            let typed = name.read(cx).value().trim().to_string();
            if typed.is_empty() {
                return false;
            }
            done.set(true);
            settings::save_search(&typed, &query, window, cx);
            true
        })
    };
    // Return in the box keeps it, as the Save button does.
    {
        let keep = keep.clone();
        window
            .subscribe(
                &name,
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
            name.read(cx).focus_handle(cx).focus(window, cx);
        }
        let keep = keep.clone();
        let empty = name.read(cx).value().trim().is_empty();
        dialog
            .w(rems(28.).to_pixels(window.rem_size()))
            .title(t!("Save Search").into_owned())
            .child(crate::form::field(
                t!("Name").into_owned(),
                Input::new(&name).h(rems(2.5)),
                cx,
            ))
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new()
                            .trigger(|button| button.label(t!("Cancel").into_owned())),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("save")
                                .primary()
                                .disabled(empty)
                                .label(t!("Save").into_owned()),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| keep(window, cx))
    });
}

/// Lists the Saved Searches over `window`, found by typing their name or filter; `show` gets the one chosen, by its
/// place in the list.
pub fn pick(
    window: &mut Window,
    cx: &mut App,
    show: impl Fn(usize, &mut Window, &mut App) + 'static,
) {
    let items: Vec<CommandItem> = settings::current(cx)
        .searches
        .iter()
        .map(|search| {
            CommandItem::new()
                .label(search.name.clone())
                .keywords([search.query.as_str()])
        })
        .collect();
    let show = Rc::new(show);
    let state = cx.new(|cx| CommandState::new(window, cx));
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            state.update(cx, |state, cx| state.focus(window, cx));
        }
        let show = show.clone();
        dialog
            .w(rems(37.).to_pixels(window.rem_size()))
            .p_0()
            .close_button(false)
            .child(
                Command::new(&state)
                    .items(items.clone())
                    .placeholder(t!("Jump to a saved search").into_owned())
                    .max_h(rems(24.))
                    .bordered(false)
                    .on_confirm(move |path, window, cx| {
                        // Closing first puts focus back on the view the search is for.
                        window.close_dialog(cx);
                        show(path.row, window, cx);
                    }),
            )
    });
}
