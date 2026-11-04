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
