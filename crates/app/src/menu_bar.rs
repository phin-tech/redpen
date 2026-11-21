//! An icon in the menu bar, with a menu, and a shortcut that brings Red Pen forward from any app (`hotkey` in
//! the settings file, `ctrl+alt+super+Space` unless it says otherwise). Both run Commands, as the menus do.

use std::str::FromStr as _;

use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui_kit::*;
use rust_i18n::t;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::{commands, settings, view};

/// The icon, the menu and the shortcut, kept for as long as the app runs: dropping them takes them away.
struct Extra {
    icon: TrayIcon,
    _hotkeys: Option<GlobalHotKeyManager>,
}

impl Global for Extra {}

/// The icon: `packaging/menubar.png`, black on clear, which macOS shows white in a dark menu bar.
fn icon() -> anyhow::Result<Icon> {
    let image =
        image::load_from_memory(include_bytes!("../../../packaging/menubar.png"))?.into_rgba8();
    let (width, height) = image.dimensions();
    Ok(Icon::from_rgba(image.into_raw(), width, height)?)
}

/// Runs a Command from the menu bar extra without opening a window when the Command doesn't need one.
fn run(name: &str, cx: &mut App) {
    if name == "app.quit" || name == "queue.refresh" {
        commands::run_without_window(name, cx);
        return;
    }
    cx.activate(true);
    if name == "app.settings" {
        commands::run_without_window(name, cx);
        return;
    }
    let front = cx.active_window().or_else(|| cx.windows().first().copied());
    let front = front.or_else(|| view::open(false, cx));
    if let Some(front) = front {
        let _ = front.update(cx, |_, window, cx| commands::run(name, window, cx));
    }
}

/// Shows how many pull requests are waiting on you beside the icon, or nothing when none are.
pub fn set_count(count: usize, cx: &App) {
    if let Some(extra) = cx.try_global::<Extra>() {
        extra.icon.set_title((count > 0).then(|| count.to_string()));
    }
}

pub fn start(cx: &mut App) {
    if let Err(error) = try_start(cx) {
        tracing::warn!("no menu bar extra: {error:#}");
    }
}

fn try_start(cx: &mut App) -> anyhow::Result<()> {
    let items: Vec<(MenuItem, &'static str)> = vec![
        (
            MenuItem::new(t!("Open %{app}", app = "Red Pen"), true, None),
            "window.front",
        ),
        (MenuItem::new(t!("Refresh"), true, None), "queue.refresh"),
        (MenuItem::new(t!("Settings…"), true, None), "app.settings"),
        (
            MenuItem::new(t!("Quit %{app}", app = "Red Pen"), true, None),
            "app.quit",
        ),
    ];
    let separator = PredefinedMenuItem::separator();
    let menu = Menu::with_items(&[
        &items[0].0,
        &items[1].0,
        &separator,
        &items[2].0,
        &items[3].0,
    ])?;
    let commands: Vec<(MenuId, &'static str)> = items
        .iter()
        .map(|(item, name)| (item.id().clone(), *name))
        .collect();
    let icon = TrayIconBuilder::new()
        .with_icon_templated(icon()?)
        .with_tooltip("Red Pen")
        .with_menu(Box::new(menu))
        .build()?;

    let hotkeys = GlobalHotKeyManager::new().ok();
    let shortcut = settings::current(cx).hotkey;
    match (&hotkeys, HotKey::from_str(&shortcut)) {
        (Some(manager), Ok(hotkey)) => {
            if let Err(error) = manager.register(hotkey) {
                tracing::warn!("the shortcut {shortcut} isn't free: {error}");
            }
        }
        (_, Err(error)) => tracing::warn!("the shortcut {shortcut} isn't one: {error}"),
        (None, _) => {}
    }
    cx.set_global(Extra {
        icon,
        _hotkeys: hotkeys,
    });

    // Both arrive off GPUI's thread; a channel brings them to it.
    let (sender, mut asked) = unbounded::<&'static str>();
    let menu_sender = sender.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if let Some((_, name)) = commands.iter().find(|(id, _)| *id == event.id) {
            let _ = menu_sender.unbounded_send(*name);
        }
    }));
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state == HotKeyState::Pressed {
            let _ = sender.unbounded_send("window.front");
        }
    }));
    cx.spawn(async move |cx| {
        while let Some(name) = asked.next().await {
            cx.update(|cx| run(name, cx));
        }
    })
    .detach();
    Ok(())
}

/// Keys a shortcut from any app can end on: GPUI's name for each, and the name `global_hotkey` reads, the character
/// itself where it reads one, so it shows as the Mac writes it. Minus is spelt out, since `-` joins keys there. Letters,
/// digits and F-keys are worked out instead of listed. Escape isn't here, since it cancels recording one.
const KEYS: &[(&str, &str)] = &[
    ("space", "Space"),
    ("tab", "Tab"),
    ("enter", "Enter"),
    ("backspace", "Backspace"),
    ("delete", "Delete"),
    ("up", "Up"),
    ("down", "Down"),
    ("left", "Left"),
    ("right", "Right"),
    ("home", "Home"),
    ("end", "End"),
    ("pageup", "PageUp"),
    ("pagedown", "PageDown"),
    (",", ","),
    (".", "."),
    ("/", "/"),
    (";", ";"),
    ("'", "'"),
    ("[", "["),
    ("]", "]"),
    ("\\", "Backslash"),
    ("`", "`"),
    ("-", "Minus"),
    ("=", "="),
];

/// A key's name in a shortcut `global_hotkey` reads, from GPUI's name for it.
fn hotkey_key(key: &str) -> Option<String> {
    if let Some((_, name)) = KEYS.iter().find(|(gpui, _)| *gpui == key) {
        return Some((*name).to_string());
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase().to_string()),
        _ if key.len() <= 3
            && key.starts_with('f')
            && key[1..].parse::<u8>().is_ok_and(|n| (1..=20).contains(&n)) =>
        {
            Some(key.to_ascii_uppercase())
        }
        _ => None,
    }
}

/// The shortcut from any app that `keystroke` makes, as the settings file keeps it (`ctrl+alt+super+Space`). None
/// when it has no Control, Option or Command, since a key on its own, or with Shift alone, is one people type, or
/// when it ends on a key a shortcut can't.
pub fn hotkey_from(keystroke: &Keystroke) -> Option<String> {
    let modifiers = &keystroke.modifiers;
    if !(modifiers.control || modifiers.alt || modifiers.platform) {
        return None;
    }
    let key = hotkey_key(&keystroke.key)?;
    let mut parts = vec![];
    for (held, name) in [
        (modifiers.control, "ctrl"),
        (modifiers.alt, "alt"),
        (modifiers.shift, "shift"),
        (modifiers.platform, "super"),
    ] {
        if held {
            parts.push(name.to_string());
        }
    }
    parts.push(key);
    Some(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use std::str::FromStr as _;

    use global_hotkey::hotkey::HotKey;
    use gpui_kit::Keystroke;
    use redpen_core::Settings;

    fn typed(text: &'static str) -> Keystroke {
        Keystroke::parse(text).unwrap()
    }

    #[test]
    fn a_shortcut_typed_is_kept_as_one_any_app_can_use() {
        for (text, kept) in [
            ("ctrl-alt-cmd-space", "ctrl+alt+super+Space"),
            ("cmd-,", "super+,"),
            ("ctrl-shift-r", "ctrl+shift+R"),
            ("alt-f5", "alt+F5"),
            ("cmd-1", "super+1"),
        ] {
            let shortcut = super::hotkey_from(&typed(text));
            assert_eq!(shortcut.as_deref(), Some(kept), "{text}");
            assert!(HotKey::from_str(kept).is_ok(), "{kept}");
            assert!(
                !crate::welcome::hotkey_said(kept).contains('+'),
                "{kept} reads as a Mac writes it"
            );
        }
    }

    #[test]
    fn a_key_with_no_modifier_or_shift_alone_is_not_a_shortcut() {
        assert_eq!(super::hotkey_from(&typed("a")), None);
        assert_eq!(super::hotkey_from(&typed("shift-a")), None);
        assert_eq!(super::hotkey_from(&typed("cmd-escape")), None);
    }

    #[test]
    fn the_shortcut_in_new_settings_is_one() {
        let shortcut = Settings::default().hotkey;
        assert!(HotKey::from_str(&shortcut).is_ok(), "{shortcut}");
    }
}
