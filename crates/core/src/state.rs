//! What the app remembers between runs that isn't a choice in Settings: where the main window was, and whether
//! Welcome has been shown. Kept apart from
//! the settings, in `state.toml` beside them, since it changes all the time and nobody edits it.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::files::write_atomically;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub window: Option<Frame>,
    /// Welcome has been shown, or wasn't needed, so a launch needn't show it.
    pub welcomed: bool,
    /// How wide the Agent panel was dragged to, in points; none for its own width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_width: Option<f32>,
    /// How wide the queue's column was dragged to, in rems so it keeps up with the text size; none for its own.
    /// It was a share of the width once (`lists_share`), which is no longer read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_width: Option<f32>,
    /// How wide the changes' file list was dragged to, in rems so it keeps up with the text size; none for its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_width: Option<f32>,
    /// The queue's column was put away (⌘B), leaving the window to the pull request and the Agent panel.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queue_hidden: bool,
    /// The queue was asked for beside the open changes (⌘B), which otherwise have the window to themselves.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queue_beside_changes: bool,
    /// The sidebar of places was put away (⌥⌘S), leaving the window to the queue and the pull request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sidebar_hidden: bool,
    /// The changes' file list was put away, leaving the diff the whole width.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files_hidden: bool,
    /// The changes leave out what only changes whitespace, as `git diff -w` does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whitespace_hidden: bool,
    /// The section of Settings shown last, by its key, which Settings opens on again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_section: Option<String>,
    /// The tabs kept open in the main window, in order, to open again at the next launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<OpenTab>,
    /// Which of `tabs` was showing, by its place among them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab: Option<usize>,
    /// The agent, model and effort last chosen to validate a comment with, offered first the next time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validator: Option<Validator>,
    /// Whether Resolve Conflicts shows the common Base ancestor in the focused view (sticky across conflicts).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conflict_show_base: bool,
    /// Whether Resolve Conflicts opens in the full-file Diff view instead of the focused conflict-by-conflict view.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conflict_file_view: bool,
    /// The PR conflict resolution strategy last chosen (`"merge"` or `"rebase"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_strategy: Option<String>,
}

/// An agent chosen to validate comments: which, and its model and effort.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validator {
    pub agent: typecase_agent::AgentKind,
    #[serde(default, flatten)]
    pub chosen: typecase_agent::Chosen,
}

/// A tab kept open in the main window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum OpenTab {
    /// A pull request, by `Pull::key`, and whether its changes were open rather than its description.
    Pull {
        key: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        changes: bool,
    },
    /// Local Changes, by the clone's folder, read again as they are then.
    Local { folder: std::path::PathBuf },
}

/// A window's place on the screen, in points from the top left of the main display.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

/// A display's area, in the same points as a [`Frame`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl OpenTab {
    /// Whether `other` is the same tab, whatever it showed.
    pub fn same_tab(&self, other: &OpenTab) -> bool {
        match (self, other) {
            (OpenTab::Pull { key, .. }, OpenTab::Pull { key: other, .. }) => key == other,
            (OpenTab::Local { folder }, OpenTab::Local { folder: other }) => folder == other,
            _ => false,
        }
    }
}

impl Frame {
    /// Whether enough of the title bar is on one of `screens` to drag the window by, so a window saved on a display
    /// that's gone doesn't come back where it can't be reached.
    pub fn reachable_on(&self, screens: &[Screen]) -> bool {
        const GRIP: f32 = 40.0;
        screens.iter().any(|screen| {
            let left = self.x.max(screen.x);
            let right = (self.x + self.width).min(screen.x + screen.width);
            let top_inside = self.y >= screen.y && self.y + GRIP <= screen.y + screen.height;
            right - left >= GRIP * 2.0 && top_inside
        })
    }
}

impl State {
    /// The state in `path`, or none remembered if there's no file there or it doesn't parse.
    pub fn load(path: &Path) -> State {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        write_atomically(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, OpenTab, Screen, State, Validator};

    const LAPTOP: Screen = Screen {
        x: 0.0,
        y: 0.0,
        width: 1512.0,
        height: 982.0,
    };

    fn frame(x: f32, y: f32) -> Frame {
        Frame {
            x,
            y,
            width: 900.0,
            height: 640.0,
            maximized: false,
        }
    }

    #[test]
    fn a_window_comes_back_where_it_was() {
        let path = std::env::temp_dir().join(format!("state-{}/state.toml", std::process::id()));
        let state = State {
            window: Some(frame(120.0, 80.0)),
            welcomed: true,
            agent_width: Some(420.0),
            queue_width: Some(24.0),
            files_width: Some(14.0),
            queue_hidden: true,
            queue_beside_changes: true,
            sidebar_hidden: true,
            files_hidden: true,
            whitespace_hidden: true,
            settings_section: Some("accounts".to_string()),
            tabs: vec![
                OpenTab::Pull {
                    key: "1:phin-tech/redpen#12".to_string(),
                    changes: true,
                },
                OpenTab::Local {
                    folder: "/Users/me/src/redpen".into(),
                },
            ],
            active_tab: Some(1),
            validator: Some(Validator {
                agent: typecase_agent::AgentKind::Pi,
                chosen: typecase_agent::Chosen::new(
                    Some("openai/gpt-5".into()),
                    Some("high".into()),
                ),
            }),
            conflict_show_base: true,
            conflict_file_view: true,
            conflict_strategy: Some("rebase".to_string()),
        };
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), state);
    }

    #[test]
    fn kept_tabs_are_written_in_order_each_saying_what_it_is() {
        let state = State {
            tabs: vec![
                OpenTab::Pull {
                    key: "1:phin-tech/redpen#12".to_string(),
                    changes: true,
                },
                OpenTab::Pull {
                    key: "1:phin-tech/redpen#14".to_string(),
                    changes: false,
                },
                OpenTab::Local {
                    folder: "/Users/me/src/redpen".into(),
                },
            ],
            active_tab: Some(0),
            ..State::default()
        };
        insta::assert_snapshot!(toml::to_string(&state).unwrap());
    }

    #[test]
    fn a_window_left_on_a_missing_display_is_not_restored_there() {
        assert!(frame(120.0, 80.0).reachable_on(&[LAPTOP]));
        // On a second display, to the right, that's been unplugged.
        assert!(!frame(1800.0, 80.0).reachable_on(&[LAPTOP]));
        // Title bar above the top of the screen.
        assert!(!frame(120.0, -300.0).reachable_on(&[LAPTOP]));
        // Mostly off the left edge, but the title bar's end is still there to grab.
        assert!(frame(-800.0, 80.0).reachable_on(&[LAPTOP]));
    }
}
