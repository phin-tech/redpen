//! The app's appearance, themes and text scaling, over Typecase's shared themes: light, dark or the system's, a theme
//! for each, chosen in Settings with Typecase's picker and kept in the settings file.

use gpui_kit::base::{TextViewDefaults, TextViewStyle};
use gpui_kit::{
    App, FontStyle, Global, HighlightStyle, Pixels, StyleRefinement, Styled as _, Window,
    component::{ActiveTheme as _, Theme, ThemeMode, highlighter::HighlightTheme},
    rems,
};
use redpen_core::Appearance;
use std::cell::Cell;
use std::rc::Rc;

use crate::settings;

/// Installs the shared themes and remembers their base text sizes, and keeps a theme chosen in Typecase's picker in
/// the settings.
pub fn init(cx: &mut App) {
    // Typecase shows a theme again from its file whenever one's hovered in the picker or the system's appearance
    // changes, and the file's text size comes with it. Scaling each theme as Typecase shows it keeps the size chosen.
    let scale = Scale::default();
    let refining = scale.clone();
    typecase::theme::init_with(cx, move |theme| {
        let scale = refining.0.get();
        theme.font_size = theme.font_size.map(|size| size * scale);
        theme.mono_font_size = theme.mono_font_size.map(|size| size * scale);
    });
    cx.set_global(scale);
    let theme = Theme::global(cx);
    let base = BaseSizes(theme.font_size, theme.mono_font_size);
    cx.set_global(base);
    typecase::theme::on_change(cx, |chosen, cx| {
        // A forced appearance is for this run alone, so the one saved stays.
        let appearance = match forced() {
            Some(_) => settings::current(cx).appearance,
            None => appearance_from(chosen.appearance),
        };
        settings::keep_theme(
            appearance,
            chosen.light.to_string(),
            chosen.dark.to_string(),
            cx,
        );
        finish(cx);
        cx.refresh_windows();
    });
}

/// The appearance `REDPEN_APPEARANCE` forces, if it does.
fn forced() -> Option<Appearance> {
    match std::env::var("REDPEN_APPEARANCE").as_deref() {
        Ok("light") => Some(Appearance::Light),
        Ok("dark") => Some(Appearance::Dark),
        _ => None,
    }
}

/// What Typecase shows for `settings`, with `appearance` in place of theirs when one's forced.
fn typecase_settings(
    settings: &redpen_core::Settings,
    appearance: Appearance,
) -> typecase::theme::ThemeSettings {
    typecase::theme::ThemeSettings::new(
        match appearance {
            Appearance::System => typecase::theme::Appearance::System,
            Appearance::Light => typecase::theme::Appearance::Light,
            Appearance::Dark => typecase::theme::Appearance::Dark,
        },
        settings.light_theme.clone(),
        settings.dark_theme.clone(),
    )
}

fn appearance_from(appearance: typecase::theme::Appearance) -> Appearance {
    match appearance {
        typecase::theme::Appearance::System => Appearance::System,
        typecase::theme::Appearance::Light => Appearance::Light,
        typecase::theme::Appearance::Dark => Appearance::Dark,
    }
}

/// The theme's own text sizes, which the text size in Settings multiplies. Kept apart, so scaling never compounds.
struct BaseSizes(Pixels, Pixels);

impl Global for BaseSizes {}

/// The text size in Settings, shared with the refinement Typecase runs on each theme it shows, which has no `App` to
/// read the settings from.
#[derive(Clone)]
struct Scale(Rc<Cell<f32>>);

impl Default for Scale {
    fn default() -> Self {
        Self(Rc::new(Cell::new(1.0)))
    }
}

impl Global for Scale {}

/// Follows the appearance in Settings, which by default is the system's. `REDPEN_APPEARANCE` forces `light` or
/// `dark`, for checking both offscreen.
pub fn pick_mode(window: &mut Window, cx: &mut App) {
    let settings = settings::current(cx);
    let appearance = forced().unwrap_or(settings.appearance);
    // Typecase installs each mode's theme; the window's own appearance then says which mode a System one shows.
    typecase::theme::apply(typecase_settings(&settings, appearance), cx);
    match appearance {
        Appearance::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        Appearance::System => Theme::sync_system_appearance(Some(window), cx),
    }
    finish(cx);
}

/// What the app adds to whichever theme is shown: syntax colours for its mode, the text size, and how Markdown reads.
fn finish(cx: &mut App) {
    // Syntax colours for the mode, from the palette if it has them, or else the kit's own for that mode. Without
    // this, a palette with none keeps the kit's light ones in the dark, where they can't be read.
    Theme::update(cx, |theme| {
        let dark = theme.is_dark();
        let config = if dark {
            &theme.dark_theme
        } else {
            &theme.light_theme
        };
        if config.highlight.is_none() {
            theme.highlight_theme = if dark {
                HighlightTheme::default_dark()
            } else {
                HighlightTheme::default_light()
            };
        }
    });
    if let Some(&BaseSizes(text, mono)) = cx.try_global::<BaseSizes>() {
        let scale = settings::current(cx).text_scale;
        if let Some(Scale(shared)) = cx.try_global::<Scale>() {
            shared.set(scale);
        }
        // The themes kept for each mode were scaled when they were shown, so a change of size takes them again, or
        // the next change of mode would put the old size back.
        let light = typecase::theme::config(&cx.theme().light_theme.name, cx);
        let dark = typecase::theme::config(&cx.theme().dark_theme.name, cx);
        Theme::update(cx, |theme| {
            if let Some(light) = light {
                theme.light_theme = light;
            }
            if let Some(dark) = dark {
                theme.dark_theme = dark;
            }
            theme.font_size = text * scale;
            theme.mono_font_size = mono * scale;
        });
    }
    // After the kit's own, which every change of theme installs again.
    install_text_style(cx);
}

/// How Markdown reads everywhere in the app: descriptions, comments and the agent's answers. Over the kit's own
/// defaults, which are built from the same theme: code set apart in the palette's blue, inline and in blocks, and
/// more room between paragraphs. Installed for the whole app, so no text view has a style of its own, which would
/// lay it out again on every frame.
fn install_text_style(cx: &mut App) {
    let theme = cx.theme();
    let radius = theme.radius;
    let mut rounded = StyleRefinement::default();
    rounded.corner_radii.top_left = Some(radius.into());
    rounded.corner_radii.top_right = Some(radius.into());
    rounded.corner_radii.bottom_left = Some(radius.into());
    rounded.corner_radii.bottom_right = Some(radius.into());
    let style = TextViewStyle::default()
        .with_foreground(theme.foreground)
        .with_muted_foreground(theme.muted_foreground)
        .with_link(theme.link)
        .with_selection(theme.selection)
        // A wash of the blue, so a block of output stands apart from the page around it.
        .with_code_background(theme.info.opacity(0.1))
        .with_border(theme.border)
        .with_paragraph_gap(rems(1.))
        .with_code_block(rounded.clone())
        .with_table(rounded)
        .with_table_head(
            StyleRefinement::default()
                .bg(theme.table_head)
                .text_color(theme.table_head_foreground),
        )
        .with_inline_code(code_style(theme))
        .with_dark(theme.is_dark());
    TextViewDefaults::global(cx).with_style(style).install(cx);
}

/// Inline code: the palette's blue, on a chip a step lighter than the page.
fn code_style(theme: &Theme) -> HighlightStyle {
    HighlightStyle {
        color: Some(theme.info),
        background_color: Some(theme.secondary_hover),
        // Upright even inside slanted text, as a note's handwriting is, so code stays code.
        font_style: Some(FontStyle::Normal),
        ..Default::default()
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
                        0xf2e9d9, 0x302722, 0x655e5a, 0x96501c, 0xeee5ef, 0x6e5a85, 0x476c65,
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

    fn contrast(one: Hsla, other: Hsla) -> f64 {
        let (a, b) = (luminance(rgb(one)), luminance(rgb(other)));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[gpui_kit::test]
    fn inline_code_stands_out_and_stays_readable(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::init(cx);
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                Theme::change(mode, None, cx);
                let code = super::code_style(cx.theme());
                let (text, chip) = (code.color.unwrap(), code.background_color.unwrap());
                let ratio = contrast(text, chip);
                assert!(
                    ratio >= 4.5,
                    "{mode:?}: inline code contrast is {ratio:.2}:1"
                );
                assert_ne!(
                    rgb(text),
                    rgb(cx.theme().foreground),
                    "{mode:?}: code is coloured"
                );
            }
        });
    }

    #[gpui_kit::test]
    fn bigger_text_stays_bigger_when_the_theme_is_shown_again(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::settings::in_memory(cx);
            super::init(cx);
        });
        let before = cx.update(|cx| cx.theme().font_size);
        let cx = cx.add_empty_window();
        cx.update(|window, cx| crate::settings::step_text(1, window, cx));
        let bigger = cx.update(|_, cx| cx.theme().font_size);
        assert!(bigger > before, "{bigger:?} isn't bigger than {before:?}");
        // Each of these shows the theme again, as hovering a theme in Settings, or the system's appearance changing
        // under a window, does.
        cx.update(|_, cx| {
            let other = typecase::theme::themes(ThemeMode::Dark, cx)[0].clone();
            typecase::theme::preview(Some(other), cx);
        });
        assert_eq!(
            cx.update(|_, cx| cx.theme().font_size),
            bigger,
            "previewing"
        );
        cx.update(|_, cx| typecase::theme::preview(None, cx));
        assert_eq!(
            cx.update(|_, cx| cx.theme().font_size),
            bigger,
            "after the preview"
        );
        cx.update(|_, cx| {
            let mode = cx.theme().mode;
            Theme::change(mode, None, cx);
        });
        assert_eq!(
            cx.update(|_, cx| cx.theme().font_size),
            bigger,
            "changed again"
        );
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
