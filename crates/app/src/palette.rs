//! The command palette (⌘K): every Command in the menus, found by typing. It reads the menus rather than a list of
//! its own, so a new menu item is in it without anything else to change, and a test holds every Command to being in a
//! menu. In the main window, `#` first lists its pull requests instead, which the main view gives it.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use rust_i18n::t;
use typecase::palette::{Command, CommandPalette, PaletteEvent, Source};

use crate::shortcuts::{self, RunAction};
use crate::{menus, settings};
use redpen_core::Settings;

/// The palette's own Command, which it doesn't list.
pub const NAME: &str = "app.palette";

/// What `#` first lists.
pub const PULLS: char = '#';

/// A Command in a menu.
pub struct Entry {
    /// The top-level menu it's in: File, View…
    pub menu: SharedString,
    /// Its label as the menu has it, with the ellipsis that says it asks for more before it's done.
    pub label: String,
    pub name: &'static str,
}

/// Each Command in the menus, with `searches` in View › Saved Searches, in menu order: the palette lists them, and
/// Keys shows their keys.
pub fn entries(settings: &Settings) -> Vec<Entry> {
    fn walk(menu: &SharedString, items: Vec<MenuItem>, into: &mut Vec<Entry>) {
        for item in items {
            match item {
                MenuItem::Submenu(submenu) => walk(menu, submenu.items, into),
                MenuItem::Action { name, action, .. } => {
                    if let Some(run) = action.as_any().downcast_ref::<RunAction>() {
                        into.push(Entry {
                            menu: menu.clone(),
                            label: name.to_string(),
                            name: run.name,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    let mut entries = vec![];
    for menu in menus::menus(settings) {
        walk(&menu.name, menu.items, &mut entries);
    }
    entries
}

/// What a line in the palette stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A Command, by its name.
    Command(&'static str),
    /// A pull request, by its `Pull::key`.
    Pull(String),
}

pub type Palette = CommandPalette<Target>;

/// Hears what the palette says beyond running a Command or being dismissed, which it handles itself: a pull request
/// chosen, a key pressed on one, the selection moving.
pub type Listener = Rc<dyn Fn(&Entity<Palette>, &PaletteEvent<Target>, &mut Window, &mut App)>;

/// The keys the pull request list has of its own, each running a Command on the selected pull request: the key,
/// what the line under the list calls it, and the Command.
fn pull_keys() -> [(&'static str, String, &'static str); 4] {
    [
        ("ctrl-o", t!("open").into_owned(), "queue.open"),
        ("ctrl-y", t!("copy link").into_owned(), "queue.copy"),
        ("ctrl-s", t!("snooze").into_owned(), "queue.snooze-later"),
        ("ctrl-d", t!("dismiss").into_owned(), "queue.dismiss"),
    ]
}

/// Each Command in the menus but the palette's own, with its keys and menu beside it.
fn commands(cx: &App) -> Vec<Command<Target>> {
    let mut entries: Vec<_> = entries(&settings::current(cx))
        .into_iter()
        .filter(|entry| entry.name != NAME)
        .collect();
    // The app menu's housekeeping (Hide Others, About) goes last, under what's done to pull requests.
    entries.sort_by_key(|entry| entry.menu == "Red Pen");
    entries
        .into_iter()
        .map(|entry| {
            let command = Command::new(entry.label, Target::Command(entry.name))
                .group(entry.menu.to_string());
            match shortcuts::key_for(entry.name) {
                Some(key) => command.shortcut(key),
                None => command,
            }
        })
        .collect()
}

/// The source `#` chooses, listing `pulls` with keys of its own.
pub fn pull_source(pulls: Vec<Command<Target>>) -> Source<Target> {
    pull_keys().into_iter().fold(
        Source::new(PULLS, t!("pull requests").into_owned(), pulls),
        |source, (keys, label, action)| source.key(keys, &label, action),
    )
}

/// Opens the palette over `window`. A chosen Command goes to whatever had focus before, as if from its menu.
/// `pulls`, from the main view, adds its pull requests under `#`, with `listen` hearing what's done with them.
pub fn open(window: &mut Window, cx: &mut App, pulls: Option<(Source<Target>, Listener)>) {
    let commands = commands(cx);
    // The palette focuses itself when it's made, so it's made once the dialog is up, which would take focus first.
    let made: Rc<RefCell<Option<Entity<Palette>>>> = Rc::default();
    let pulls = RefCell::new(pulls);
    window.open_dialog(cx, move |dialog, window, cx| {
        let palette = made
            .borrow_mut()
            .get_or_insert_with(|| make(commands.clone(), pulls.take(), window, cx))
            .clone();
        // The palette draws its own card, so the dialog only places it and gives it a backdrop.
        dialog
            // Base rem is 13px, so 43rem (~559px) keeps room for right-aligned shortcuts.
            .w(rems(43.).to_pixels(window.rem_size()))
            .p_0()
            .min_h(px(0.))
            .bg(transparent_black())
            .border_0()
            .close_button(false)
            .child(palette)
    });
}

fn make(
    commands: Vec<Command<Target>>,
    pulls: Option<(Source<Target>, Listener)>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Palette> {
    let (source, listen) = pulls.unzip();
    // `#` only lists pull requests where the window has a queue to list.
    let placeholder = if source.is_some() {
        t!("Type a command, or # for pull requests…")
    } else {
        t!("Type a command…")
    };
    let palette = cx.new(|cx| {
        let palette = CommandPalette::new(&placeholder, commands, window, cx);
        match source {
            Some(source) => palette.source(source),
            None => palette,
        }
    });
    window
        .subscribe(
            &palette,
            cx,
            move |palette, event, window, cx| match event {
                PaletteEvent::Run(Target::Command(name)) => {
                    // Closing first puts focus back, so the Command reaches the view it's for.
                    window.close_dialog(cx);
                    window.dispatch_action(Box::new(RunAction { name }), cx);
                }
                PaletteEvent::Dismissed => window.close_dialog(cx),
                PaletteEvent::Run(Target::Pull(_)) => {
                    window.close_dialog(cx);
                    if let Some(listen) = &listen {
                        listen(&palette, event, window, cx);
                    }
                }
                _ => {
                    if let Some(listen) = &listen {
                        listen(&palette, event, window, cx);
                    }
                }
            },
        )
        .detach();
    palette
}
