//! Marks: your own words on a pull request, several to one, kept in the database by its key. The usual ones are the
//! core's `MARKS`; any other word typed is kept as `mark_word` writes it, so `mark:` in the filter finds it.

use redpen_core::{Event, MARKS, mark_said, mark_word};

use crate::queue::PullMark;
use crate::{Core, FfiError};

/// A word typed as a mark, as it's kept: lowercase, a dash for each run of spaces. None if nothing's left of it.
#[uniffi::export]
pub fn read_mark(typed: String) -> Option<String> {
    mark_word(&typed)
}

fn shown(word: &str) -> PullMark {
    PullMark {
        word: word.to_string(),
        said: mark_said(word),
    }
}

#[uniffi::export]
impl Core {
    /// The marks there are to choose from: the usual ones, then every other word on a pull request now.
    pub fn marks_offered(&self) -> Result<Vec<PullMark>, FfiError> {
        let mut offered: Vec<PullMark> = MARKS.iter().map(|(word, _)| shown(word)).collect();
        let mut used: Vec<String> = self.database().marks()?.into_values().flatten().collect();
        used.sort();
        for word in used {
            if !offered.iter().any(|known| known.word == word) {
                offered.push(shown(&word));
            }
        }
        Ok(offered)
    }

    /// Puts `mark` on the pull request `key` names, or takes it off if it's on already, as the GPUI app's mark keys
    /// do, and runs the `marked` or `unmarked` hooks. Says whether it's on now.
    pub fn toggle_mark(&self, key: String, mark: String) -> Result<bool, FfiError> {
        let mark =
            mark_word(&mark).ok_or_else(|| FfiError::Other("A mark needs a word.".into()))?;
        let database = self.database();
        let on = database
            .marks()?
            .get(&key)
            .is_some_and(|marks| marks.contains(&mark));
        if on {
            database.unmark(&key, Some(&mark))?;
        } else {
            database.mark(&key, &mark)?;
        }
        // The hooks read the marks too, so the database is let go first.
        drop(database);
        let event = if on {
            Event::Unmarked(mark)
        } else {
            Event::Marked(mark)
        };
        self.hooks_for(&event, &key);
        Ok(!on)
    }

    /// Takes every mark off the pull request `key` names, giving those it had, in order, for Undo to put back. The
    /// `unmarked` hooks run once for each, as `docs/hooks.md` says.
    pub fn unmark_all(&self, key: String) -> Result<Vec<String>, FfiError> {
        let database = self.database();
        let had = database.marks()?.remove(&key).unwrap_or_default();
        database.unmark(&key, None)?;
        drop(database);
        for mark in &had {
            self.hooks_for(&Event::Unmarked(mark.clone()), &key);
        }
        Ok(had)
    }

    /// Puts `marks` on the pull request `key` names, in order, beside any it has, running the `marked` hooks for each:
    /// Undo putting them back is marking them again.
    pub fn put_marks(&self, key: String, marks: Vec<String>) -> Result<(), FfiError> {
        let database = self.database();
        for mark in &marks {
            database.mark(&key, mark)?;
        }
        drop(database);
        for mark in marks {
            self.hooks_for(&Event::Marked(mark), &key);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks_on(core: &Core, key: &str) -> Vec<String> {
        core.database()
            .marks()
            .unwrap()
            .remove(key)
            .unwrap_or_default()
    }

    #[test]
    fn a_mark_toggled_goes_on_and_toggled_again_comes_off() {
        let core = Core::in_memory();
        assert!(
            core.toggle_mark("1:o/r#2".into(), "blocked".into())
                .unwrap()
        );
        assert_eq!(marks_on(&core, "1:o/r#2"), ["blocked"]);
        assert!(
            !core
                .toggle_mark("1:o/r#2".into(), "blocked".into())
                .unwrap()
        );
        assert!(marks_on(&core, "1:o/r#2").is_empty());
    }

    #[test]
    fn a_word_of_your_own_is_kept_as_the_filter_reads_it_beside_the_others() {
        let core = Core::in_memory();
        core.toggle_mark("1:o/r#2".into(), "reviewed".into())
            .unwrap();
        core.toggle_mark("1:o/r#2".into(), " Ask Ana ".into())
            .unwrap();
        assert_eq!(marks_on(&core, "1:o/r#2"), ["reviewed", "ask-ana"]);
        assert!(core.toggle_mark("1:o/r#2".into(), "  ".into()).is_err());
    }

    #[test]
    fn taking_every_mark_off_gives_them_back_for_undo_in_order() {
        let core = Core::in_memory();
        core.toggle_mark("1:o/r#2".into(), "blocked".into())
            .unwrap();
        core.toggle_mark("1:o/r#2".into(), "needs-testing".into())
            .unwrap();
        let had = core.unmark_all("1:o/r#2".into()).unwrap();
        assert_eq!(had, ["blocked", "needs-testing"]);
        assert!(marks_on(&core, "1:o/r#2").is_empty());
        core.put_marks("1:o/r#2".into(), had).unwrap();
        assert_eq!(marks_on(&core, "1:o/r#2"), ["blocked", "needs-testing"]);
    }

    #[test]
    fn the_marks_offered_are_the_usual_ones_then_your_own_words_in_use() {
        let core = Core::in_memory();
        core.toggle_mark("1:o/r#2".into(), "ask ana".into())
            .unwrap();
        core.toggle_mark("1:o/r#3".into(), "blocked".into())
            .unwrap();
        let offered = core.marks_offered().unwrap();
        assert_eq!(offered.len(), MARKS.len() + 1);
        assert_eq!(offered[0].said, "waiting for author");
        assert_eq!(offered.last().unwrap().word, "ask-ana");
    }

    #[test]
    fn a_typed_mark_is_read_as_it_would_be_kept() {
        assert_eq!(
            read_mark("Needs  Design".into()).as_deref(),
            Some("needs-design")
        );
        assert_eq!(read_mark("  ".into()), None);
    }
}
