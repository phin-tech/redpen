//! The About box and the Keys panel, as dialogs over the window that asked. Either closes with Escape or a click
//! outside it.

use std::sync::{Arc, LazyLock};

use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use redpen_core::{Settings, prompts, version};
use rust_i18n::t;

use crate::palette;
use crate::searches::SLOTS;
use crate::shortcuts::{self, SHORTCUTS};

/// The logo, from `packaging/logo.png`, compiled in since a release carries only the binary.
static LOGO: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../../packaging/logo.png").to_vec(),
    ))
});

pub fn about(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        let muted = cx.theme().muted_foreground;
        dialog.w(px(340.)).child(
            v_flex()
                .items_center()
                .gap_2()
                .py_4()
                .child(img(LOGO.clone()).size(px(96.)))
                .child(div().pt_2().text_xl().font_semibold().child("Red Pen"))
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(t!("Version %{version}", version = version()).into_owned()),
                )
                .child(
                    div().text_sm().text_color(muted).child(
                        t!("Pull requests waiting on your review, and yours waiting on others")
                            .into_owned(),
                    ),
                ),
        )
    });
}

/// The Commands that have keys, grouped by the menu they're in, with any that are in no menu at the end.
/// A Saved Search's key is listed with it under its menu, and a key with no Saved Search behind it not at all.
pub fn key_groups(settings: &Settings) -> Vec<(SharedString, Vec<(String, String)>)> {
    let mut groups: Vec<(SharedString, Vec<(String, String)>)> = vec![];
    let entries = palette::entries(settings);
    for entry in &entries {
        let Some(key) = shortcuts::key_for(entry.name) else {
            continue;
        };
        match groups.last_mut() {
            Some((menu, rows)) if *menu == entry.menu => rows.push((entry.label.clone(), key)),
            _ => groups.push((entry.menu.clone(), vec![(entry.label.clone(), key)])),
        }
    }
    let mut others = vec![];
    for (shortcut, name, _) in SHORTCUTS {
        let listed = entries.iter().any(|entry| entry.name == *name);
        let first = SHORTCUTS
            .iter()
            .find(|(_, bound, _)| bound == name)
            .map(|(keys, _, _)| keys);
        let slot = SLOTS.contains(name) || prompts::OWN_SLOTS.contains(name);
        if !listed && first == Some(shortcut) && !slot {
            others.push((name.to_string(), shortcuts::symbols(shortcut)));
        }
    }
    if !others.is_empty() {
        groups.push((t!("Other").into_owned().into(), others));
    }
    groups
}

pub fn keys(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        let muted = cx.theme().muted_foreground;
        let groups = key_groups(&crate::settings::current(cx));
        // Taller than a small window, so it scrolls.
        dialog.w(px(420.)).title(t!("Keys").into_owned()).child(
            v_flex()
                .id("keys")
                .max_h(px(420.))
                .overflow_y_scroll()
                .gap_4()
                .pb_2()
                .children(groups.into_iter().map(|(menu, rows)| {
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().font_semibold().child(menu))
                        .children(rows.into_iter().map(|(label, key)| {
                            h_flex()
                                .justify_between()
                                .text_sm()
                                .child(label)
                                .child(div().text_color(muted).child(key))
                        }))
                })),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::key_groups;

    #[test]
    fn keys_are_grouped_by_their_menu() {
        let groups = key_groups(&redpen_core::Settings::default());
        let file = groups
            .iter()
            .find(|(menu, _)| menu == "File")
            .expect("a File group");
        let new = "New Window";
        assert!(
            file.1.contains(&(new.to_string(), "⌘N".to_string())),
            "{:?}",
            file.1
        );
        let other = groups
            .iter()
            .find(|(menu, _)| menu == "Other")
            .expect("an Other group");
        assert!(
            other.1.iter().any(|(name, _)| name == "window.fullscreen"),
            "{:?}",
            other.1
        );
    }
}
