//! How a note's words are set on the diff, from the settings file the GPUI app shares: slanted or upright, in which
//! font, how big beside the code, and whether in their ink's colour. Notes stay blocks under their lines here; the
//! GPUI app's floating cards (`cards`) and wavy rule (`wavy_notes`) aren't read.

use redpen_core::{NoteFont, NoteSize, Settings};

use crate::{Core, FfiError};

/// How big a note's words are beside the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NoteSizeChoice {
    Smaller,
    Same,
    Larger,
}

/// How a note's words are set.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoteStyle {
    /// Slanted, as handwriting is.
    pub italic: bool,
    /// `app`, `code` or `serif`, or the name of a font family installed.
    pub font: String,
    pub size: NoteSizeChoice,
    /// In their ink's colour, rather than the text's own.
    pub in_ink: bool,
}

#[uniffi::export]
impl Core {
    /// How notes are set, as the settings file says, or the defaults.
    pub fn note_style(&self) -> NoteStyle {
        let settings = Settings::load(&self.settings_file());
        NoteStyle {
            italic: settings.note_italic,
            font: settings.note_font.key().to_string(),
            size: match settings.note_size {
                NoteSize::Smaller => NoteSizeChoice::Smaller,
                NoteSize::Same => NoteSizeChoice::Same,
                NoteSize::Larger => NoteSizeChoice::Larger,
            },
            in_ink: settings.note_in_ink,
        }
    }

    /// Keeps `style`; the rest of the file stays as it is. An empty font is the app's.
    pub fn set_note_style(&self, style: NoteStyle) -> Result<(), FfiError> {
        let mut settings = Settings::load(&self.settings_file());
        settings.note_italic = style.italic;
        let font = style.font.trim();
        settings.note_font = NoteFont::from(if font.is_empty() { "app" } else { font }.to_string());
        settings.note_size = match style.size {
            NoteSizeChoice::Smaller => NoteSize::Smaller,
            NoteSizeChoice::Same => NoteSize::Same,
            NoteSizeChoice::Larger => NoteSize::Larger,
        };
        settings.note_in_ink = style.in_ink;
        self.write_settings(&settings)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use redpen_core::database::Database;

    use super::*;

    fn core_with(settings: &str) -> Core {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let folder = std::env::temp_dir().join(format!(
            "redpen-ffi-note-style-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("settings.toml"), settings).unwrap();
        Core::over(Database::in_memory().unwrap(), folder)
    }

    #[test]
    fn notes_are_slanted_in_the_apps_font_unless_the_file_says_otherwise() {
        let style = core_with("").note_style();
        assert_eq!(
            style,
            NoteStyle {
                italic: true,
                font: "app".into(),
                size: NoteSizeChoice::Same,
                in_ink: false,
            }
        );
        let said = core_with("note_italic = false\nnote_font = \"Charter\"\nnote_size = \"larger\"\nnote_in_ink = true\n")
            .note_style();
        assert_eq!((said.italic, said.font.as_str()), (false, "Charter"));
        assert_eq!((said.size, said.in_ink), (NoteSizeChoice::Larger, true));
    }

    #[test]
    fn a_note_style_is_kept_and_the_rest_of_the_file_with_it() {
        let core = core_with("refresh_minutes = 10\nhotkey = \"ctrl+F12\"\n");
        core.set_note_style(NoteStyle {
            italic: false,
            font: "serif".into(),
            size: NoteSizeChoice::Smaller,
            in_ink: true,
        })
        .unwrap();
        let style = core.note_style();
        assert_eq!(
            (style.italic, style.font.as_str(), style.size),
            (false, "serif", NoteSizeChoice::Smaller)
        );
        let text = std::fs::read_to_string(core.settings_file()).unwrap();
        assert!(text.contains("refresh_minutes = 10"));
        assert!(text.contains("ctrl+F12"));
    }
}
