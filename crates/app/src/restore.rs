//! Where the main window was, put back at the next launch, unless the display it was on has gone, and whether
//! Welcome has been shown. Kept in `state.toml` beside the settings, and written when the app quits.

use std::path::PathBuf;

use gpui_kit::*;

use redpen_core::{Frame, OpenTab, Screen, State, Validator};

use crate::settings;

struct Remembered {
    state: State,
    path: Option<PathBuf>,
}

impl Global for Remembered {}

/// Reads where the window was, and saves where it is on quitting.
pub fn init(cx: &mut App) {
    let path = settings::file("state.toml");
    let state = path.as_deref().map(State::load).unwrap_or_default();
    cx.set_global(Remembered { state, path });
    cx.on_app_quit(|cx| {
        let remembered = cx.global::<Remembered>();
        if let Some(path) = &remembered.path
            && let Err(error) = remembered.state.save(path)
        {
            tracing::warn!("state not saved to {}: {error}", path.display());
        }
        async {}
    })
    .detach();
}

/// Nothing remembered, and kept nowhere, for a test.
#[cfg(test)]
pub fn in_memory(cx: &mut App) {
    cx.set_global(Remembered {
        state: State::default(),
        path: None,
    });
}

/// Whether Welcome has been shown, or wasn't needed.
pub fn welcomed(cx: &App) -> bool {
    cx.try_global::<Remembered>()
        .is_some_and(|remembered| remembered.state.welcomed)
}

/// Notes that Welcome has been shown, at once rather than on quitting, so a crash doesn't bring it back.
pub fn set_welcomed(cx: &mut App) {
    if !cx.has_global::<Remembered>() {
        return;
    }
    let remembered = cx.global_mut::<Remembered>();
    remembered.state.welcomed = true;
    if let Some(path) = &remembered.path
        && let Err(error) = remembered.state.save(path)
    {
        tracing::warn!("state not saved to {}: {error}", path.display());
    }
}

/// How wide the Agent panel was dragged to, if it was.
pub fn agent_width(cx: &App) -> Option<f32> {
    cx.try_global::<Remembered>()
        .and_then(|remembered| remembered.state.agent_width)
}

/// Remembers the Agent panel's width, or none for its own, to be saved on quitting with the rest.
pub fn set_agent_width(width: Option<f32>, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.agent_width = width;
    }
}

/// How wide the queue's column was dragged to, in rems, if it was.
pub fn queue_width(cx: &App) -> Option<f32> {
    cx.try_global::<Remembered>()
        .and_then(|remembered| remembered.state.queue_width)
}

/// Remembers the queue's column's width, or none for its own, to be saved on quitting with the rest.
pub fn set_queue_width(width: Option<f32>, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.queue_width = width;
    }
}

/// How wide the changes' file list was dragged to, in rems, if it was.
pub fn files_width(cx: &App) -> Option<f32> {
    cx.try_global::<Remembered>()
        .and_then(|remembered| remembered.state.files_width)
}

/// Remembers the file list's width, or none for its own, to be saved on quitting with the rest.
pub fn set_files_width(width: Option<f32>, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.files_width = width;
    }
}

/// Whether the queue's column was put away.
pub fn queue_hidden(cx: &App) -> bool {
    cx.try_global::<Remembered>()
        .is_some_and(|remembered| remembered.state.queue_hidden)
}

/// Remembers whether the queue's column is put away, to be saved on quitting with the rest.
pub fn set_queue_hidden(hidden: bool, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.queue_hidden = hidden;
    }
}

/// Whether the queue was asked for beside the open changes, which otherwise have the window to themselves.
pub fn queue_beside_changes(cx: &App) -> bool {
    cx.try_global::<Remembered>()
        .is_some_and(|remembered| remembered.state.queue_beside_changes)
}

/// Remembers whether the queue shows beside the open changes, to be saved on quitting with the rest.
pub fn set_queue_beside_changes(beside: bool, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.queue_beside_changes = beside;
    }
}

/// Whether the sidebar of places was put away.
pub fn sidebar_hidden(cx: &App) -> bool {
    cx.try_global::<Remembered>()
        .is_some_and(|remembered| remembered.state.sidebar_hidden)
}

/// Remembers whether the sidebar is put away, to be saved on quitting with the rest.
pub fn set_sidebar_hidden(hidden: bool, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.sidebar_hidden = hidden;
    }
}

/// Whether the changes' file list was put away.
pub fn files_hidden(cx: &App) -> bool {
    cx.try_global::<Remembered>()
        .is_some_and(|remembered| remembered.state.files_hidden)
}

/// Remembers whether the file list is put away, to be saved on quitting with the rest.
pub fn set_files_hidden(hidden: bool, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.files_hidden = hidden;
    }
}

/// Whether the changes leave out what only changes whitespace.
pub fn whitespace_hidden(cx: &App) -> bool {
    cx.try_global::<Remembered>()
        .is_some_and(|remembered| remembered.state.whitespace_hidden)
}

/// Remembers whether the changes leave out what only changes whitespace, to be saved on quitting with the rest.
pub fn set_whitespace_hidden(hidden: bool, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.whitespace_hidden = hidden;
    }
}

/// Whether Resolve Conflicts shows the common Base ancestor in the focused view.
pub fn conflict_show_base(cx: &App) -> bool {
    cx.try_global::<Remembered>()
        .is_some_and(|remembered| remembered.state.conflict_show_base)
}

/// Remembers whether Resolve Conflicts shows the common Base ancestor.
pub fn set_conflict_show_base(show: bool, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.conflict_show_base = show;
    }
}

/// Whether Resolve Conflicts shows the full-file Diff instead of the focused conflict-by-conflict view.
pub fn conflict_file_view(cx: &App) -> bool {
    cx.try_global::<Remembered>()
        .is_some_and(|remembered| remembered.state.conflict_file_view)
}

/// Remembers whether Resolve Conflicts uses the full-file Diff view.
pub fn set_conflict_file_view(file_view: bool, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.conflict_file_view = file_view;
    }
}

/// The PR conflict resolution strategy last chosen (`"merge"` or `"rebase"`).
pub fn conflict_strategy(cx: &App) -> Option<String> {
    cx.try_global::<Remembered>()
        .and_then(|remembered| remembered.state.conflict_strategy.clone())
}

/// Remembers the PR conflict resolution strategy last chosen.
pub fn set_conflict_strategy(strategy: &str, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.conflict_strategy = Some(strategy.to_string());
    }
}

/// The tabs kept open when the app last quit, and which of them was showing.
pub fn tabs(cx: &App) -> (Vec<OpenTab>, Option<usize>) {
    cx.try_global::<Remembered>()
        .map(|remembered| (remembered.state.tabs.clone(), remembered.state.active_tab))
        .unwrap_or_default()
}

/// Remembers the tabs kept open and which of them shows, to be saved on quitting with the rest.
pub fn set_tabs(tabs: Vec<OpenTab>, active: Option<usize>, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        let state = &mut cx.global_mut::<Remembered>().state;
        state.tabs = tabs;
        state.active_tab = active;
    }
}

/// The key of the section of Settings shown last.
pub fn settings_section(cx: &App) -> Option<String> {
    cx.try_global::<Remembered>()
        .and_then(|remembered| remembered.state.settings_section.clone())
}

/// Remembers the section of Settings shown, to open on again, saved on quitting with the rest.
pub fn set_settings_section(key: &str, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.settings_section = Some(key.to_string());
    }
}

/// Where to put the first window: where it was, if that can still be reached.
pub fn bounds(cx: &App) -> Option<WindowBounds> {
    let frame = cx.try_global::<Remembered>()?.state.window?;
    let screens: Vec<Screen> = cx
        .displays()
        .iter()
        .map(|display| {
            let bounds = display.bounds();
            Screen {
                x: bounds.origin.x.into(),
                y: bounds.origin.y.into(),
                width: bounds.size.width.into(),
                height: bounds.size.height.into(),
            }
        })
        .collect();
    if !frame.reachable_on(&screens) {
        return None;
    }
    let bounds = Bounds::new(
        point(px(frame.x), px(frame.y)),
        size(px(frame.width), px(frame.height)),
    );
    Some(if frame.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    })
}

/// Notes where `window` is now, for the next launch. Full screen keeps the place it had before.
pub fn remember(window: &Window, cx: &mut App) {
    let (bounds, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) => (bounds, false),
        WindowBounds::Maximized(bounds) => (bounds, true),
        WindowBounds::Fullscreen(_) => return,
    };
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.window = Some(Frame {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
            maximized,
        });
    }
}

/// The agent last chosen to validate a comment with, if one has been.
pub fn validator(cx: &App) -> Option<Validator> {
    cx.try_global::<Remembered>()
        .and_then(|remembered| remembered.state.validator.clone())
}

/// Remembers the agent chosen to validate with, to offer first the next time.
pub fn set_validator(validator: Validator, cx: &mut App) {
    if cx.has_global::<Remembered>() {
        cx.global_mut::<Remembered>().state.validator = Some(validator);
    }
}
