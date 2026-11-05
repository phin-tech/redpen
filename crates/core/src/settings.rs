//! What a person has set in the Settings window, kept as a small TOML file. Every setting has a default, a file that's
//! missing or can't be read gives the defaults, and a setting this version doesn't know is left alone.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::files::write_atomically;

/// The light or dark look: following the system, or fixed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    /// Every choice, in the order the Settings window lists them.
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }
}

/// A filter kept under a name, to jump back to: the name it's listed by, and the filter as the filter bar writes it,
/// such as `is:failing -label:wip`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub name: String,
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    /// How much bigger than the theme's sizes text is drawn: one of [`TEXT_SCALES`].
    pub text_scale: f32,
    /// The shortcut that brings the app forward from any app, as `global-hotkey` reads it: `ctrl+alt+super+Space`.
    pub hotkey: String,
    /// How often every Account is asked again, in minutes.
    pub refresh_minutes: u32,
    /// Whether Sparkle offers betas, which come before a release. A beta starts with them on, so it keeps getting
    /// them until they're switched off; a tester moves on to the release that follows, since builds only go up.
    pub beta_updates: bool,
    /// The Saved Searches, in the order they're listed and numbered for ⌘1 to ⌘9. Last, since TOML puts tables
    /// after plain values.
    pub searches: Vec<SavedSearch>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            appearance: Appearance::default(),
            text_scale: 1.0,
            hotkey: "ctrl+alt+super+Space".to_string(),
            refresh_minutes: 3,
            beta_updates: crate::VERSION.contains("-beta"),
            searches: vec![],
        }
    }
}

/// The text sizes on offer, as multiples of the theme's own.
pub const TEXT_SCALES: [f32; 7] = [0.85, 1.0, 1.15, 1.3, 1.5, 1.75, 2.0];

/// The scale `steps` along from `current`, staying inside the range. A saved scale that isn't one of the steps moves
/// to the nearest.
pub fn step_text_scale(current: f32, steps: isize) -> f32 {
    let nearest = TEXT_SCALES
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - current).abs().total_cmp(&(*b - current).abs()))
        .map_or(1, |(index, _)| index);
    let index = (nearest as isize + steps).clamp(0, TEXT_SCALES.len() as isize - 1);
    TEXT_SCALES[index as usize]
}

impl Settings {
    /// Keeps `query` as a Saved Search called `name`, in place of one already called that (in any case), or else
    /// after the rest.
    pub fn save_search(&mut self, name: &str, query: &str) {
        let search = SavedSearch {
            name: name.trim().to_string(),
            query: query.trim().to_string(),
        };
        match self
            .searches
            .iter_mut()
            .find(|kept| kept.name.eq_ignore_ascii_case(&search.name))
        {
            Some(kept) => *kept = search,
            None => self.searches.push(search),
        }
    }

    /// The settings in `path`, or the defaults if there's no file there or it doesn't parse.
    pub fn load(path: &Path) -> Settings {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the settings to `path`, making its folder if need be. Settings the file has that this version doesn't
    /// know are kept, so going back and forth between versions loses nothing.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut table: toml::Table = fs::read_to_string(path)
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or_default();
        let ours = toml::Table::try_from(self).map_err(io::Error::other)?;
        table.extend(ours);
        let text = toml::to_string(&table).map_err(io::Error::other)?;
        write_atomically(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::{Appearance, SavedSearch, Settings, TEXT_SCALES, step_text_scale};
    use std::fs;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder.join("settings.toml")
    }

    #[test]
    fn settings_come_back_as_they_were_saved() {
        let path = scratch("round-trip");
        let settings = Settings {
            appearance: Appearance::Dark,
            text_scale: 1.3,
            hotkey: "ctrl+alt+super+KeyN".to_string(),
            refresh_minutes: 10,
            beta_updates: true,
            searches: vec![SavedSearch {
                name: "Failing".to_string(),
                query: "is:failing -label:\"good first issue\"".to_string(),
            }],
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
    }

    #[test]
    fn a_settings_file_reads_plainly() {
        let settings = Settings {
            appearance: Appearance::System,
            text_scale: 1.0,
            hotkey: "ctrl+alt+super+Space".to_string(),
            refresh_minutes: 3,
            beta_updates: false,
            searches: vec![SavedSearch {
                name: "Platform".to_string(),
                query: "repo:acme/api repo:acme/web".to_string(),
            }],
        };
        let text = toml::to_string(&settings).unwrap();
        insta::assert_snapshot!(text, @r#"
        appearance = "system"
        text_scale = 1.0
        hotkey = "ctrl+alt+super+Space"
        refresh_minutes = 3
        beta_updates = false

        [[searches]]
        name = "Platform"
        query = "repo:acme/api repo:acme/web"
        "#);
    }

    #[test]
    fn saving_a_search_under_a_name_it_has_replaces_it() {
        let mut settings = Settings::default();
        settings.save_search("Failing", "is:failing");
        settings.save_search(" Mine ", "is:mine ");
        settings.save_search("failing", "is:failing -is:draft");
        let kept: Vec<_> = settings
            .searches
            .iter()
            .map(|search| (search.name.as_str(), search.query.as_str()))
            .collect();
        assert_eq!(
            kept,
            [("failing", "is:failing -is:draft"), ("Mine", "is:mine")]
        );
    }

    #[test]
    fn a_missing_or_broken_file_gives_the_defaults() {
        let path = scratch("broken");
        assert_eq!(Settings::load(&path), Settings::default());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "appearance = [").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn saving_keeps_settings_from_another_version() {
        let path = scratch("unknown");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "appearance = \"light\"\nfrom_the_future = 3\n").unwrap();
        let mut settings = Settings::load(&path);
        assert_eq!(settings.appearance, Appearance::Light);
        settings.appearance = Appearance::System;
        settings.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("from_the_future = 3"), "{text}");
        assert!(text.contains("appearance = \"system\""), "{text}");
    }

    #[test]
    fn text_size_steps_stop_at_both_ends() {
        let last = TEXT_SCALES[TEXT_SCALES.len() - 1];
        assert_eq!(step_text_scale(1.0, 1), 1.15);
        assert_eq!(step_text_scale(1.0, -5), TEXT_SCALES[0]);
        assert_eq!(step_text_scale(last, 1), last);
    }

    #[test]
    fn an_odd_saved_text_size_steps_from_the_nearest() {
        assert_eq!(step_text_scale(1.2, 0), 1.15);
        assert_eq!(step_text_scale(9.0, -1), 1.75);
    }
}
