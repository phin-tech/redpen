//! The app's look. Colours and fonts live in `assets/theme.json`; views take them from `cx.theme()`.

use gpui_kit::{
    App, Global, Pixels, Window,
    component::{Theme, ThemeMode, ThemeRegistry},
};
use redpen_core::Appearance;

use crate::settings;

const THEMES: &str = include_str!("../assets/theme.json");
const LIGHT: &str = "Red Pen Light";
const DARK: &str = "Red Pen Dark";

/// Makes the bundled themes the light and dark defaults.
pub fn init(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    registry
        .load_themes_from_str(THEMES)
        .expect("the bundled theme is valid");
    let themes = registry.themes();
    let (light, dark) = (themes[LIGHT].clone(), themes[DARK].clone());
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    let theme = Theme::global(cx);
    let base = BaseSizes(theme.font_size, theme.mono_font_size);
    cx.set_global(base);
}

/// The theme's own text sizes, which the text size in Settings multiplies. Kept apart, so scaling never compounds.
struct BaseSizes(Pixels, Pixels);

impl Global for BaseSizes {}

/// Follows the appearance in Settings, which by default is the system's. `REDPEN_APPEARANCE` forces `light` or
/// `dark`, for checking both offscreen.
pub fn pick_mode(window: &mut Window, cx: &mut App) {
    let forced = match std::env::var("REDPEN_APPEARANCE").as_deref() {
        Ok("light") => Some(Appearance::Light),
        Ok("dark") => Some(Appearance::Dark),
        _ => None,
    };
    match forced.unwrap_or_else(|| settings::current(cx).appearance) {
        Appearance::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        Appearance::System => Theme::sync_system_appearance(Some(window), cx),
    }
    if let Some(&BaseSizes(text, mono)) = cx.try_global::<BaseSizes>() {
        let scale = settings::current(cx).text_scale;
        Theme::update(cx, |theme| {
            theme.font_size = text * scale;
            theme.mono_font_size = mono * scale;
        });
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
    use gpui_kit::{Hsla, Rgba, TestAppContext};

    fn rgb(color: Hsla) -> u32 {
        let color = Rgba::from(color);
        let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
        (channel(color.r) << 16) | (channel(color.g) << 8) | channel(color.b)
    }

    fn luminance(color: u32) -> f64 {
        let channel = |shift: u32| {
            let value = f64::from((color >> shift) & 0xff) / 255.;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    #[gpui_kit::test]
    fn both_appearances_use_microfiches_palette(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::init(cx);
            for (mode, expected) in [
                (
                    ThemeMode::Light,
                    [
                        0xf2e9d9, 0x302722, 0x6b6460, 0x96501c, 0xeee5ef, 0x6e5a85, 0x476c65,
                        0xa63d2a,
                    ],
                ),
                (
                    ThemeMode::Dark,
                    [
                        0x242225, 0xf2e4c8, 0xaaa2aa, 0xe4a136, 0x303244, 0xa08cb3, 0x99b5a0,
                        0xe07a5f,
                    ],
                ),
            ] {
                Theme::change(mode, None, cx);
                let theme = cx.theme();
                let actual = [
                    theme.background,
                    theme.foreground,
                    theme.muted_foreground,
                    theme.primary,
                    theme.list_active,
                    theme.list_active_border,
                    theme.success,
                    theme.danger,
                ]
                .map(rgb);
                assert_eq!(actual, expected, "{mode:?}");
            }
        });
    }

    #[gpui_kit::test]
    fn text_stays_readable_on_the_page_and_selected_rows(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::init(cx);
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                Theme::change(mode, None, cx);
                let theme = cx.theme();
                for background in [theme.background, theme.list_active] {
                    for foreground in [theme.foreground, theme.muted_foreground] {
                        let a = luminance(rgb(background));
                        let b = luminance(rgb(foreground));
                        let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                        assert!(ratio >= 4.5, "{mode:?}: text contrast is {ratio:.2}:1");
                    }
                }
            }
        });
    }
}
