//! The Settings window (⌘,) and the settings behind it, which `redpen_core::Settings` keeps in
//! `~/Library/Application Support/tech.phin.redpen/settings.toml`. `REDPEN_SETTINGS` points somewhere else.

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme, StyledExt as _, TitleBar, button::Button, h_flex, radio::RadioGroup,
    switch::Switch, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::{Appearance, Settings, step_text_scale};
use rust_i18n::t;

use crate::login_item;
use crate::shortcuts::RunAction;
use crate::{commands, theme};

/// The settings, where they're kept, and the Settings window if it's open.
struct Prefs {
    settings: Settings,
    path: Option<PathBuf>,
    window: Option<AnyWindowHandle>,
}

impl Global for Prefs {}

/// A file the app keeps between runs, `name` in Application Support: `settings.toml`, `state.toml`. They go beside
/// `REDPEN_SETTINGS` when that's set. Captures keep none otherwise, so a frame never depends on, or changes,
/// what's kept.
pub fn file(name: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("REDPEN_SETTINGS") {
        let path = PathBuf::from(path);
        return Some(match name {
            "settings.toml" => path,
            _ => path.with_file_name(name),
        });
    }
    if cfg!(feature = "screenshot") {
        return None;
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(
        home.join("Library/Application Support/tech.phin.redpen")
            .join(name),
    )
}

/// Reads the settings. Before any window opens, since the theme follows them.
pub fn init(cx: &mut App) {
    let path = file("settings.toml");
    let settings = path.as_deref().map(Settings::load).unwrap_or_default();
    cx.set_global(Prefs {
        settings,
        path,
        window: None,
    });
}

/// The settings as they stand, or the defaults before [`init`].
pub fn current(cx: &App) -> Settings {
    cx.try_global::<Prefs>()
        .map(|prefs| prefs.settings.clone())
        .unwrap_or_default()
}

/// Changes the settings, saves them, and redraws every window with them.
fn change(window: &mut Window, cx: &mut App, edit: impl FnOnce(&mut Settings)) {
    let mut settings = current(cx);
    edit(&mut settings);
    if let Some(prefs) = cx.try_global::<Prefs>()
        && prefs.settings == settings
    {
        return;
    }
    if cx.has_global::<Prefs>() {
        let prefs = cx.global_mut::<Prefs>();
        prefs.settings = settings;
        if let Some(path) = &prefs.path
            && let Err(error) = prefs.settings.save(path)
        {
            tracing::warn!("settings not saved to {}: {error}", path.display());
        }
    }
    // The theme is the app's, so setting it from this window changes every one; the others only need drawing.
    theme::pick_mode(window, cx);
    cx.refresh_windows();
}

pub fn set_appearance(appearance: Appearance, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.appearance = appearance);
}
/// Makes text a step bigger (1), smaller (-1), or with 0, its actual size.
pub fn step_text(steps: isize, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| {
        settings.text_scale = if steps == 0 {
            1.0
        } else {
            step_text_scale(settings.text_scale, steps)
        };
    });
}

/// Opens the Settings window, or brings it forward if it's open.
pub fn open(cx: &mut App) {
    let open = cx.try_global::<Prefs>().and_then(|prefs| prefs.window);
    if let Some(handle) = open
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let bounds = Bounds::centered(None, size(px(480.), px(390.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        is_resizable: false,
        is_minimizable: false,
        titlebar: Some(TitlebarOptions {
            title: Some(t!("%{app} Settings", app = "Red Pen").into_owned().into()),
            ..TitleBar::title_bar_options()
        }),
        show: !cfg!(feature = "screenshot"),
        focus: !cfg!(feature = "screenshot"),
        ..TitleBar::window_options()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| SettingsView::new(window, cx))
    }) {
        Ok((handle, _)) => {
            if cx.has_global::<Prefs>() {
                cx.global_mut::<Prefs>().window = Some(handle);
            }
        }
        Err(error) => tracing::error!("the Settings window didn't open: {error}"),
    }
}

pub struct SettingsView {
    focus: FocusHandle,
}

impl SettingsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self { focus }
    }
}

/// A titled part of the window.
fn section(title: std::borrow::Cow<str>, body: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().text_sm().font_semibold().child(title.into_owned()))
        .child(body)
}

fn text_button(id: &'static str, label: std::borrow::Cow<str>, steps: isize) -> Button {
    Button::new(id)
        .outline()
        .label(label.into_owned())
        .on_click(move |_, window, cx| step_text(steps, window, cx))
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let settings = current(cx);
        let appearance = settings.appearance;
        let chosen = Appearance::ALL.iter().position(|a| *a == appearance);
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Settings")
            .on_action(cx.listener(|_, action: &RunAction, window, cx| {
                commands::run(action.name, window, cx);
            }))
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(TitleBar::new().child(t!("Settings").into_owned()))
            .child(
                v_flex()
                    .flex_1()
                    .p_6()
                    .gap_6()
                    .child(section(
                        t!("Startup"),
                        v_flex()
                            .gap_2()
                            .child(
                                Switch::new("login")
                                    .label(t!("Open %{app} at login", app = "Red Pen").into_owned())
                                    .checked(login_item::is_on())
                                    .on_click(|on, window, _| {
                                        if let Err(error) = login_item::set(*on) {
                                            tracing::warn!("open at login not changed: {error:#}");
                                        }
                                        window.refresh();
                                    }),
                            )
                            .when(login_item::needs_approval(), |this| {
                                this.child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(theme.muted_foreground)
                                                .child(
                                                    t!("macOS asks you to allow it first.")
                                                        .into_owned(),
                                                ),
                                        )
                                        .child(
                                            Button::new("login-items")
                                                .outline()
                                                .label(t!("Open Login Items").into_owned())
                                                .on_click(|_, _, _| {
                                                    login_item::open_system_settings()
                                                }),
                                        ),
                                )
                            }),
                    ))
                    .child(section(
                        t!("Appearance"),
                        RadioGroup::horizontal("appearance")
                            .children(
                                Appearance::ALL
                                    .map(|appearance| t!(appearance.label()).into_owned()),
                            )
                            .selected_index(chosen)
                            .on_click(|ix, window, cx| {
                                set_appearance(Appearance::ALL[*ix], window, cx);
                            }),
                    ))
                    .child(section(
                        t!("Text Size"),
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(text_button("smaller", t!("Smaller"), -1))
                            .child(text_button("actual", t!("Actual Size"), 0))
                            .child(text_button("bigger", t!("Bigger"), 1))
                            .child(
                                div()
                                    .pl_2()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{:.0}%", settings.text_scale * 100.)),
                            ),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Prefs, current, set_appearance};
    use crate::theme;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use redpen_core::{Appearance, Settings};

    #[gpui_kit::test]
    fn choosing_an_appearance_saves_it_and_changes_the_theme(cx: &mut TestAppContext) {
        let path =
            std::env::temp_dir().join(format!("redpen-settings-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            cx.set_global(Prefs {
                settings: Settings::default(),
                path: Some(path.clone()),
                window: None,
            });
        });
        let window = cx.add_window(|_, _| gpui_kit::Empty);
        let cx = &mut VisualTestContext::from_window(*window, cx);
        cx.update(|window, cx| set_appearance(Appearance::Dark, window, cx));
        cx.update(|_, cx| {
            assert_eq!(current(cx).appearance, Appearance::Dark);
            assert!(cx.theme().mode.is_dark());
        });
        assert_eq!(Settings::load(&path).appearance, Appearance::Dark);
        cx.update(|window, cx| set_appearance(Appearance::Light, window, cx));
        cx.update(|_, cx| assert!(!cx.theme().mode.is_dark()));
        let _ = std::fs::remove_file(&path);
    }
}
