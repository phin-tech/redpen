//! The command palette (⌘K): every Command in the menus, found by typing. It reads the menus rather than a list of
//! its own, so a new menu item is in it without anything else to change, and a test holds every Command to being in a
//! menu.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::*;
use rust_i18n::t;

use crate::shortcuts::RunAction;
use crate::{menus, settings};
use redpen_core::SavedSearch;

/// The palette's own Command, which it doesn't list.
pub const NAME: &str = "app.palette";

/// A Command in a menu.
pub struct Entry {
    /// The top-level menu it's in: File, View…
    pub menu: SharedString,
    /// Its label, without the ellipsis.
    pub label: String,
    pub name: &'static str,
}

/// Each Command in the menus, with `searches` in View › Saved Searches, in menu order: the palette lists them, and
/// Keys shows their keys.
pub fn entries(searches: &[SavedSearch]) -> Vec<Entry> {
    fn walk(menu: &SharedString, items: Vec<MenuItem>, into: &mut Vec<Entry>) {
        for item in items {
            match item {
                MenuItem::Submenu(submenu) => walk(menu, submenu.items, into),
                MenuItem::Action { name, action, .. } => {
                    if let Some(run) = action.as_any().downcast_ref::<RunAction>() {
                        into.push(Entry {
                            menu: menu.clone(),
                            label: name.trim_end_matches('…').to_string(),
                            name: run.name,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    let mut entries = vec![];
    for menu in menus::menus(searches) {
        walk(&menu.name, menu.items, &mut entries);
    }
    entries
}

/// Opens the palette over `window`. The chosen Command goes to whatever had focus before, as if from its menu.
pub fn open(window: &mut Window, cx: &mut App) {
    let entries: Vec<Entry> = entries(&settings::current(cx).searches)
        .into_iter()
        .filter(|entry| entry.name != NAME)
        .collect();
    let items: Vec<CommandItem> = entries
        .iter()
        .map(|entry| {
            CommandItem::new()
                .label(entry.label.clone())
                .keywords([entry.name, &*entry.menu])
        })
        .collect();
    let names: Rc<Vec<&'static str>> =
        Rc::new(entries.into_iter().map(|entry| entry.name).collect());
    let state = cx.new(|cx| CommandState::new(window, cx));
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            state.update(cx, |state, cx| state.focus(window, cx));
        }
        let names = names.clone();
        dialog.w(px(480.)).p_0().close_button(false).child(
            Command::new(&state)
                .items(items.clone())
                .placeholder(t!("Run a command").into_owned())
                .max_h(px(320.))
                .bordered(false)
                .on_confirm(move |path, window, cx| {
                    // Closing first puts focus back, so the Command reaches the view it's for.
                    window.close_dialog(cx);
                    if let Some(&name) = names.get(path.row) {
                        window.dispatch_action(Box::new(RunAction { name }), cx);
                    }
                }),
        )
    });
}
