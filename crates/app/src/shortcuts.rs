//! Keyboard shortcuts. Each one names a Command from [`crate::view`], so anything the menus can reach can be bound here
//! too. Write `primary` for this platform's main modifier, so each shortcut is written once.

use gpui_kit::*;

/// The main shortcut modifier on this platform.
const PRIMARY: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

/// Runs a named Command.
#[derive(Action, Clone, PartialEq, Eq)]
#[action(namespace = redpen, no_json)]
pub struct RunAction {
    pub name: &'static str,
}

/// The key context of the main view.
pub const CONTEXT: &str = "MainView";

/// The main view's lists, but not a text field in it, such as the filter bar: keys there are typing.
const LIST: &str = "MainView && !Input";

/// The changes, but not the note being written in them.
const CHANGES: &str = "Changes && !Input";

/// Resolve Conflicts mode in the changes, outside a text field.
const CONFLICTS: &str = "Conflicts && !Input";

/// Compare with the Base in the changes, outside a text field: `]` and `[` step through its files.
const COMPARING: &str = "BaseCompare && !Input";

/// A menu shows the first key bound to its Command, so list the one to show first: `primary-=` before `primary-+`.
pub const SHORTCUTS: &[(&str, &str, Option<&str>)] = &[
    ("primary-q", "app.quit", None),
    ("primary-,", "app.settings", None),
    ("primary-h", "app.hide", None),
    ("primary-alt-h", "app.hide-others", None),
    ("primary-n", "file.new", None),
    ("primary-o", "local.open", None),
    ("primary-shift-o", "queue.pick", None),
    // ⌘W closes a tab, and the window once there are none; ⇧⌘W the window, tabs and all.
    ("primary-w", "tab.close", None),
    ("primary-shift-w", "file.close", None),
    ("ctrl-tab", "tab.next", None),
    ("primary-shift-]", "tab.next", None),
    ("ctrl-shift-tab", "tab.previous", None),
    ("primary-shift-[", "tab.previous", None),
    ("primary-m", "window.minimize", None),
    ("ctrl-primary-f", "window.fullscreen", None),
    ("primary-shift-d", "view.dark", None),
    ("primary-k", "app.palette", None),
    ("primary-/", "app.keys", None),
    // The Mac's Help key, which opens Help; here that is the list of keys.
    ("primary-shift-/", "app.keys", None),
    ("primary-shift-p", "app.palette", None),
    ("primary-=", "view.bigger-text", None),
    ("primary-+", "view.bigger-text", None),
    ("primary--", "view.smaller-text", None),
    ("primary-0", "view.actual-text", None),
    ("primary-r", "queue.refresh", None),
    // The first nine Saved Searches, from the filter bar too.
    ("primary-1", "search.1", None),
    ("primary-2", "search.2", None),
    ("primary-3", "search.3", None),
    ("primary-4", "search.4", None),
    ("primary-5", "search.5", None),
    ("primary-6", "search.6", None),
    ("primary-7", "search.7", None),
    ("primary-8", "search.8", None),
    ("primary-9", "search.9", None),
    ("primary-alt-1", "ask.own-1", None),
    ("primary-alt-2", "ask.own-2", None),
    ("primary-alt-3", "ask.own-3", None),
    ("primary-alt-4", "ask.own-4", None),
    ("primary-alt-5", "ask.own-5", None),
    ("primary-alt-6", "ask.own-6", None),
    ("primary-alt-7", "ask.own-7", None),
    ("primary-alt-8", "ask.own-8", None),
    ("primary-alt-9", "ask.own-9", None),
    ("primary-shift-s", "search.save", None),
    ("primary-j", "search.jump", None),
    ("primary-shift-a", "agent.toggle", None),
    // The columns at either side, as a code editor's sidebars: ⌘B the queue, ⌥⌘B the Agent panel.
    ("primary-alt-b", "agent.toggle", None),
    ("primary-b", "queue.toggle", None),
    ("primary-alt-s", "view.sidebar", None),
    ("primary-.", "agent.stop", None),
    // The kit's Input takes Escape for itself, so leaving the panel's needs a binding on it.
    ("escape", "agent.leave", Some("AgentPanel > Input")),
    // Vim's keys for the lists, which a text field inside them never sees.
    ("j", "queue.down", Some(LIST)),
    ("down", "queue.down", Some(LIST)),
    ("k", "queue.up", Some(LIST)),
    ("up", "queue.up", Some(LIST)),
    // The Mac's keys for the top and bottom of a list come first, so the menu shows them; Vim's still work.
    ("primary-up", "queue.top", Some(LIST)),
    ("home", "queue.top", Some(LIST)),
    ("g g", "queue.top", Some(LIST)),
    ("primary-down", "queue.bottom", Some(LIST)),
    ("end", "queue.bottom", Some(LIST)),
    ("shift-g", "queue.bottom", Some(LIST)),
    ("o", "queue.open", Some(LIST)),
    ("enter", "queue.preview", Some(LIST)),
    ("primary-enter", "tab.keep", Some(LIST)),
    ("g o", "queue.open", Some(LIST)),
    ("g r", "queue.repo", Some(LIST)),
    ("g 1", "open.with-1", Some(LIST)),
    ("g 2", "open.with-2", Some(LIST)),
    ("g 3", "open.with-3", Some(LIST)),
    ("g 4", "open.with-4", Some(LIST)),
    ("g 5", "open.with-5", Some(LIST)),
    ("g 6", "open.with-6", Some(LIST)),
    ("g 7", "open.with-7", Some(LIST)),
    ("g 8", "open.with-8", Some(LIST)),
    ("g 9", "open.with-9", Some(LIST)),
    ("y", "queue.copy", Some(LIST)),
    ("s l", "queue.snooze-later", Some(LIST)),
    ("s t", "queue.snooze-tomorrow", Some(LIST)),
    ("s m", "queue.snooze-monday", Some(LIST)),
    ("s s", "queue.snooze-until", Some(LIST)),
    ("d", "queue.dismiss", Some(LIST)),
    ("x d", "queue.exclude-day", Some(LIST)),
    ("x w", "queue.exclude-week", Some(LIST)),
    ("x m", "queue.exclude-month", Some(LIST)),
    ("x x", "queue.exclude-good", Some(LIST)),
    ("x t", "queue.exclude-until", Some(LIST)),
    ("tab", "queue.switch-pane", Some(LIST)),
    ("f", "queue.full", Some(LIST)),
    ("b", "queue.bots", Some(LIST)),
    ("space", "app.leader", Some(LIST)),
    // Comma was the leader before Space, and still opens it.
    (",", "app.leader", Some(LIST)),
    ("g s", "stack.open", Some(LIST)),
    ("m w", "queue.mark-waiting", Some(LIST)),
    ("m o", "queue.mark-waiting-review", Some(LIST)),
    ("m b", "queue.mark-blocked", Some(LIST)),
    ("m t", "queue.mark-testing", Some(LIST)),
    ("m r", "queue.mark-reviewed", Some(LIST)),
    ("m m", "queue.mark-other", Some(LIST)),
    ("m x", "queue.unmark", Some(LIST)),
    ("shift-j", "queue.next", Some(LIST)),
    ("shift-k", "queue.previous", Some(LIST)),
    ("ctrl-d", "queue.preview-down", Some(LIST)),
    ("ctrl-u", "queue.preview-up", Some(LIST)),
    ("u", "queue.undo", Some(LIST)),
    ("r", "queue.refresh-one", Some(LIST)),
    ("primary-f", "queue.filter", None),
    ("/", "queue.filter", Some(LIST)),
    // Away until the shortcut or the menu bar brings it back.
    ("a", "agent.toggle", Some(LIST)),
    ("c", "queue.changes", Some(LIST)),
    ("i", "queue.description", Some(LIST)),
    ("shift-c", "queue.checks", Some(LIST)),
    ("v", "changes.split", Some(LIST)),
    ("w", "changes.whitespace", Some(LIST)),
    ("shift-b", "changes.compare-base", Some(CHANGES)),
    ("shift-a", "changes.annotate", Some(CHANGES)),
    ("shift-l", "changes.log", Some(CHANGES)),
    ("x", "changes.viewed", Some(CHANGES)),
    ("z", "changes.folder", Some(CHANGES)),
    ("n", "changes.note", Some(LIST)),
    ("alt-i", "changes.ink", Some("Composer")),
    // In the changes, on the note or review comment last moved to.
    ("]", "changes.next-note", Some(CHANGES)),
    ("[", "changes.previous-note", Some(CHANGES)),
    ("r", "changes.reply", Some(CHANGES)),
    ("e", "changes.resolve", Some(CHANGES)),
    ("shift-v", "changes.validate", Some(CHANGES)),
    ("shift-e", "changes.edit-note", Some(CHANGES)),
    ("shift-d", "changes.delete-note", Some(CHANGES)),
    ("p", "changes.promote", Some(CHANGES)),
    ("shift-p", "changes.propose", Some(CHANGES)),
    ("a", "changes.ask", Some(CHANGES)),
    ("shift-s", "changes.since", Some(CHANGES)),
    // ⌃⌘S is the Mac's key for a sidebar, which the changed files are, and works with a note being written too.
    ("ctrl-primary-s", "changes.files", Some("Changes")),
    ("shift-f", "changes.files", Some(CHANGES)),
    // The tour an agent made: start it or go on, back, and jump to its overview. Escape puts it away.
    ("t", "changes.tour", Some(CHANGES)),
    ("shift-t", "changes.tour-back", Some(CHANGES)),
    ("0", "changes.tour-overview", Some(CHANGES)),
    ("primary-enter", "changes.review", Some(CHANGES)),
    // In the review being written, the same key posts it.
    (
        "primary-enter",
        "changes.post-review",
        Some("Composer > Input"),
    ),
    // The kit's Input takes Escape for itself, so putting a note away needs a binding on it.
    ("escape", "changes.cancel-note", Some("Composer > Input")),
    // Compare with the Base: `]` and `[` step through the files both sides changed, over the notes' keys.
    ("]", "queue.next", Some(COMPARING)),
    ("[", "queue.previous", Some(COMPARING)),
    // Resolve Conflicts mode: stepping through conflicts, choosing a side, editing inline, staging and continuing.
    ("]", "conflicts.next", Some(CONFLICTS)),
    ("[", "conflicts.previous", Some(CONFLICTS)),
    ("shift-]", "conflicts.next-unresolved", Some(CONFLICTS)),
    ("shift-[", "conflicts.previous-unresolved", Some(CONFLICTS)),
    ("1", "conflicts.accept-current", Some(CONFLICTS)),
    ("2", "conflicts.accept-incoming", Some(CONFLICTS)),
    ("3", "conflicts.accept-both", Some(CONFLICTS)),
    ("e", "conflicts.edit", Some(CONFLICTS)),
    ("u", "conflicts.undo", Some(CONFLICTS)),
    ("b", "conflicts.toggle-base", Some(CONFLICTS)),
    ("v", "conflicts.toggle-view", Some(CONFLICTS)),
    ("o", "conflicts.toggle-commit-diff", Some(CONFLICTS)),
    ("a", "conflicts.ask", Some(CONFLICTS)),
    ("shift-a", "conflicts.ask-all", Some(CONFLICTS)),
    ("p", "conflicts.plan", Some(CONFLICTS)),
    ("enter", "conflicts.apply-proposal", Some(CONFLICTS)),
    (
        "shift-enter",
        "conflicts.apply-all-proposals",
        Some(CONFLICTS),
    ),
    ("primary-s", "conflicts.stage-file", Some(CONFLICTS)),
    ("primary-enter", "conflicts.continue", Some(CONFLICTS)),
    (
        "primary-enter",
        "conflicts.apply-edit",
        Some("ConflictEditor > Input"),
    ),
    (
        "escape",
        "conflicts.cancel-edit",
        Some("ConflictEditor > Input"),
    ),
    // Steps back out of what's open; with nothing open, nothing. Hiding the app is ⌘H.
    ("q", "view.back", Some(LIST)),
    ("escape", "view.back", Some(LIST)),
];

/// A key sequence with this platform's modifier in place of `primary`. Bindings want a static string, and they're only
/// made once, at startup.
fn keys(keys: &str) -> &'static str {
    keys.replace("primary", PRIMARY).leak()
}

pub fn bindings() -> Vec<KeyBinding> {
    SHORTCUTS
        .iter()
        .map(|&(shortcut, name, context)| {
            KeyBinding::new(keys(shortcut), RunAction { name }, context)
        })
        // The palette sits in a dialog, which takes Return for its own button, so Return is left to the palette.
        .chain([KeyBinding::new(
            "enter",
            NoAction,
            Some("Dialog > CommandPalette"),
        )])
        .collect()
}

/// A shortcut as a Mac shows it: `primary-shift-d` is ⇧⌘D, modifiers in the Mac's order.
pub fn symbols(shortcut: &str) -> String {
    let mut rest = shortcut;
    let mut held = [false; 4];
    // Modifiers can be written in any order, so each one found starts the search again.
    while let Some((modifier, after)) = ["ctrl-", "alt-", "shift-", "primary-", "cmd-"]
        .iter()
        .find_map(|modifier| Some((*modifier, rest.strip_prefix(modifier)?)))
        .filter(|(_, after)| !after.is_empty())
    {
        let slot = match modifier {
            "ctrl-" => 0,
            "alt-" => 1,
            "shift-" => 2,
            _ => 3,
        };
        held[slot] = true;
        rest = after;
    }
    let mut out: String = held
        .iter()
        .zip([
            "⌃",
            "⌥",
            "⇧",
            if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl+"
            },
        ])
        .filter(|(on, _)| **on)
        .map(|(_, symbol)| symbol)
        .collect();
    out.push_str(&match rest {
        "space" => "Space".to_string(),
        // A sequence: `g g` reads as G G, `shift-g` as ⇧G above.
        key if key.contains(' ') => key.to_uppercase(),
        "backspace" => "⌫".to_string(),
        "delete" => "⌦".to_string(),
        "enter" => "↩".to_string(),
        "escape" => "⎋".to_string(),
        "tab" => "⇥".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        key => key.to_uppercase(),
    });
    out
}

/// The first key bound to a Command, as a Mac shows it.
pub fn key_for(name: &str) -> Option<String> {
    SHORTCUTS
        .iter()
        .find(|(_, bound, _)| *bound == name)
        .map(|(shortcut, _, _)| symbols(shortcut))
}

/// The first key bound to a Command, as the keymap writes it, with GPUI's `secondary` for `primary`: what
/// gpui-kit's `Kbd` reads, as Welcome's key list does.
pub fn written_key_for(name: &str) -> Option<String> {
    SHORTCUTS
        .iter()
        .find(|(_, bound, _)| *bound == name)
        .map(|(shortcut, _, _)| shortcut.replace("primary", "secondary"))
}

#[cfg(test)]
mod tests {
    use super::symbols;

    #[test]
    fn shortcuts_read_as_a_mac_writes_them() {
        assert_eq!(symbols("primary-shift-d"), "⇧⌘D");
        assert_eq!(symbols("ctrl-primary-f"), "⌃⌘F");
        assert_eq!(symbols("primary--"), "⌘-");
        assert_eq!(symbols("primary-,"), "⌘,");
        assert_eq!(symbols("space"), "Space");
        assert_eq!(symbols("primary-backspace"), "⌘⌫");
    }
}
