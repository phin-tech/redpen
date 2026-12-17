//! House note files: what the team knows about some code, kept in the repository's `docs/house-notes/`
//! (`redpen_core::house`), shown on the lines of the diff whose code they're on. Local Changes' are read from their
//! folder as it is; a pull request's from a clone of yours with its head commit, else from its Forge. Each is placed
//! by its code, so it follows the code wherever the pull request moves it.
//!
//! A House note written in Red Pen is a draft until it's proposed, which opens a pull request adding its file: the
//! only call here that writes to a Forge, and everything it decides is tested without one.

use std::path::Path;
use std::process::Command;

use redpen_core::house::{self, FOLDER, HouseNote};
use redpen_core::notes::{self, Ink, Note, Side};
use redpen_core::{clones, diffs};

use crate::{Core, FfiError};

/// A House note file, and where it is on the diff once placed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HouseFile {
    /// Its file, as `docs/house-notes/name.md`.
    pub file: String,
    /// The file it's about.
    pub path: String,
    /// The code it's on; empty for the whole file.
    pub code: String,
    pub by: String,
    pub body: String,
    /// The line of the diff, on the new side, it's shown under once placed; none for a note on the whole file.
    pub line: Option<u32>,
}

/// The file a House note would be proposed as.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HouseNoteFile {
    pub file: String,
    pub text: String,
}

impl From<HouseNote> for HouseFile {
    fn from(note: HouseNote) -> Self {
        Self {
            file: note.file,
            path: note.path,
            code: note.code,
            by: note.by,
            body: note.body,
            line: None,
        }
    }
}

/// The House note files in the folder at `root` as they are on the disk, written or not, committed or not.
fn read_folder(root: &Path) -> Vec<HouseNote> {
    let Ok(entries) = std::fs::read_dir(root.join(FOLDER)) else {
        return vec![];
    };
    let mut notes: Vec<HouseNote> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "md"))
        .filter_map(|entry| {
            let file = format!("{FOLDER}/{}", entry.file_name().to_string_lossy());
            house::read(&file, &std::fs::read_to_string(entry.path()).ok()?)
        })
        .collect();
    notes.sort_by(|a, b| a.file.cmp(&b.file));
    notes
}

/// The House note files at commit `head` of the clone at `root`, read with git, nothing checked out.
fn read_commit(root: &Path, head: &str) -> Vec<HouseNote> {
    let Ok(listed) = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-tree", "-z", "--name-only", head, "--"])
        .arg(format!("{FOLDER}/"))
        .output()
    else {
        return vec![];
    };
    if !listed.status.success() {
        return vec![];
    }
    let mut notes: Vec<HouseNote> = listed
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|name| std::str::from_utf8(name).ok())
        .filter(|name| name.ends_with(".md"))
        .filter_map(|file| house::read(file, &clones::read_at(root, head, file)?))
        .collect();
    notes.sort_by(|a, b| a.file.cmp(&b.file));
    notes
}

/// The House note files of Local Changes in the clone at `folder`, as the folder has them now, not yet placed.
#[uniffi::export]
pub fn house_files_local(folder: &str) -> Vec<HouseFile> {
    read_folder(Path::new(folder))
        .into_iter()
        .map(HouseFile::from)
        .collect()
}

/// `files` placed on `patch`: each on the line of the new side its code is on now, or on its file, if that's in the
/// patch. One whose file isn't changed, or whose code the patch doesn't show, is left out.
#[uniffi::export]
pub fn place_house_files(files: Vec<HouseFile>, patch: &str) -> Vec<HouseFile> {
    let changed: Vec<String> = diffs::sections(patch)
        .into_iter()
        .map(|section| section.path)
        .collect();
    files
        .into_iter()
        .filter(|file| changed.contains(&file.path))
        .filter_map(|mut file| {
            if file.code.trim().is_empty() {
                file.line = None;
                return Some(file);
            }
            let lines = notes::lines_of(patch, &file.path, Side::New);
            file.line = Some(notes::find(&file.code, None, Side::New, &lines)?.end);
            Some(file)
        })
        .collect()
}

/// The House note `note` would be as a file, said by `viewer` when it's yours.
fn as_file(note: &Note, viewer: &str) -> Result<HouseNote, FfiError> {
    if note.ink != Ink::House {
        return Err(FfiError::Other(
            "Only a House note can be proposed as a file.".into(),
        ));
    }
    if note.posted.is_some() {
        return Err(FfiError::Other(
            "That House note has been proposed already.".into(),
        ));
    }
    Ok(HouseNote {
        file: house::file_name(&note.body),
        path: note.path.clone(),
        code: note.code.clone(),
        // You, as the Forge knows you; an agent's note keeps its name.
        by: if note.by == "you" {
            viewer.to_string()
        } else {
            note.by.clone()
        },
        body: note.body.clone(),
    })
}

#[uniffi::export]
impl Core {
    /// The House note files at commit `head` of `repo`, read from a clone of yours that has it, not yet placed; none
    /// when there's no such clone. `folders` are where clones are looked for, or with none, Settings'.
    pub fn house_files_in_clone(
        &self,
        repo: String,
        head: String,
        folders: Option<Vec<String>>,
    ) -> Option<Vec<HouseFile>> {
        let root = self.clone_with(&repo, &[&head], folders)?;
        Some(
            read_commit(&root, &head)
                .into_iter()
                .map(HouseFile::from)
                .collect(),
        )
    }

    /// The House note files at the head of the pull request `key` names, asked of its Forge, not yet placed.
    pub fn house_files_from_forge(&self, key: String) -> Result<Vec<HouseFile>, FfiError> {
        let (pull, account) = self.pull_and_account(&key)?;
        let notes = redpen_forges::house_notes(&account, &pull)
            .map_err(|error| FfiError::Other(format!("{error:#}")))?;
        Ok(notes.into_iter().map(HouseFile::from).collect())
    }

    /// The file House note `id` would be proposed as, said by `viewer` if it's yours.
    pub fn house_note_file(&self, id: i64, viewer: String) -> Result<HouseNoteFile, FfiError> {
        let note = self
            .database()
            .note(id)?
            .ok_or_else(|| FfiError::Other("That note has been deleted.".into()))?;
        let file = as_file(&note, &viewer)?;
        Ok(HouseNoteFile {
            text: house::write(&file),
            file: file.file,
        })
    }

    /// Opens a pull request on the Forge of the pull request `key` names adding House note `id` as a file, as you,
    /// and marks the note proposed there, so it's proposed once. Says the new pull request's address.
    pub fn propose_house_note(&self, key: String, id: i64) -> Result<String, FfiError> {
        let note = self
            .database()
            .note(id)?
            .ok_or_else(|| FfiError::Other("That note has been deleted.".into()))?;
        let (pull, account) = self.pull_and_account(&key)?;
        let file = as_file(&note, &pull.viewer)?;
        // The database isn't held while the Forge is asked.
        let url = redpen_forges::propose_house_note(&account, &pull, &file)
            .map_err(|error| FfiError::Other(format!("{error:#}")))?;
        self.database().posted_notes(&[id], &url)?;
        Ok(url)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::review::NoteInk;

    const PATCH: &str = include_str!("../fixtures/pull.patch");
    const NOTES: &str = "crates/core/src/notes.rs";
    const EDITED: &str = "    pub edited: bool,";

    /// A folder of the test's own, since tests run at once.
    fn scratch(name: &str) -> PathBuf {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let folder = std::env::temp_dir().join(format!(
            "redpen-ffi-house-{name}-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join(FOLDER)).unwrap();
        folder
    }

    fn file(code: &str, body: &str) -> String {
        house::write(&HouseNote {
            file: String::new(),
            path: NOTES.into(),
            code: code.into(),
            by: "Sam".into(),
            body: body.into(),
        })
    }

    fn git(folder: &Path, args: &[&str]) {
        let done = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "git {args:?}: {done:?}");
    }

    #[test]
    fn house_files_are_read_from_local_changes_folder_as_it_is() {
        let folder = scratch("local");
        fs::write(
            folder.join(FOLDER).join("edited.md"),
            file(EDITED, "Kept for the mark."),
        )
        .unwrap();
        fs::write(folder.join(FOLDER).join("not-a-note.txt"), "no").unwrap();
        fs::write(folder.join(FOLDER).join("no-header.md"), "Just words.").unwrap();
        let found = house_files_local(folder.to_str().unwrap());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file, "docs/house-notes/edited.md");
        assert_eq!(
            (found[0].by.as_str(), found[0].body.as_str()),
            ("Sam", "Kept for the mark.")
        );
    }

    #[test]
    fn a_house_file_is_placed_on_the_line_its_code_is_on_now() {
        let placed = place_house_files(
            vec![
                HouseFile::from(
                    house::read("docs/house-notes/a.md", &file(EDITED, "On the line.")).unwrap(),
                ),
                HouseFile::from(
                    house::read("docs/house-notes/b.md", &file("", "On the file.")).unwrap(),
                ),
                HouseFile::from(
                    house::read("docs/house-notes/c.md", &file("fn nowhere() {}", "Gone."))
                        .unwrap(),
                ),
            ],
            PATCH,
        );
        let lines: Vec<(&str, Option<u32>)> = placed
            .iter()
            .map(|file| (file.body.as_str(), file.line))
            .collect();
        assert_eq!(lines, [("On the line.", Some(118)), ("On the file.", None)]);
    }

    #[test]
    fn a_house_file_on_a_file_the_changes_leave_alone_isnt_placed() {
        let mut note = house::read("docs/house-notes/a.md", &file("", "Elsewhere.")).unwrap();
        note.path = "src/untouched.rs".into();
        assert!(place_house_files(vec![note.into()], PATCH).is_empty());
    }

    #[test]
    fn a_pull_requests_house_files_are_read_at_its_head_in_a_clone() {
        let parent = scratch("clone");
        let folder = parent.join("r");
        fs::create_dir_all(folder.join(FOLDER)).unwrap();
        git(&folder, &["init", "-q"]);
        git(
            &folder,
            &["remote", "add", "origin", "https://github.com/o/r.git"],
        );
        fs::write(
            folder.join(FOLDER).join("edited.md"),
            file(EDITED, "At the head."),
        )
        .unwrap();
        git(&folder, &["add", "-A"]);
        git(&folder, &["commit", "-qm", "A note"]);
        // Written after the head, so not the pull request's.
        fs::write(
            folder.join(FOLDER).join("later.md"),
            file("", "Not committed."),
        )
        .unwrap();
        let head = String::from_utf8(
            Command::new("git")
                .arg("-C")
                .arg(&folder)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        let found = Core::in_memory()
            .house_files_in_clone(
                "o/r".into(),
                head,
                Some(vec![parent.to_string_lossy().into()]),
            )
            .unwrap();
        let bodies: Vec<&str> = found.iter().map(|file| file.body.as_str()).collect();
        assert_eq!(bodies, ["At the head."]);
    }

    #[test]
    fn a_house_note_is_proposed_as_a_file_named_by_its_words_said_by_you() {
        let core = Core::in_memory();
        let id = core
            .write_note(
                "1:o/r#7".into(),
                "o/r".into(),
                "abc".into(),
                NOTES.into(),
                118,
                false,
                EDITED.into(),
                NoteInk::House,
                "Edited marks a note changed after it was written.".into(),
            )
            .unwrap();
        let made = core.house_note_file(id, "sam".into()).unwrap();
        assert_eq!(
            made.file,
            "docs/house-notes/edited-marks-a-note-changed-after.md"
        );
        assert_eq!(
            made.text,
            format!(
                "---\npath: {NOTES}\ncode: |\n  {EDITED}\nby: sam\n---\nEdited marks a note changed after it was written.\n"
            )
        );
    }

    #[test]
    fn only_a_house_note_not_yet_proposed_can_be_proposed() {
        let core = Core::in_memory();
        let write = |ink| {
            core.write_note(
                "1:o/r#7".into(),
                "o/r".into(),
                "abc".into(),
                NOTES.into(),
                118,
                false,
                EDITED.into(),
                ink,
                "Words.".into(),
            )
            .unwrap()
        };
        let finding = write(NoteInk::Wrong);
        assert!(core.house_note_file(finding, "sam".into()).is_err());
        let house = write(NoteInk::House);
        core.database()
            .posted_notes(&[house], "https://example.com/pull/9")
            .unwrap();
        assert!(core.house_note_file(house, "sam".into()).is_err());
    }

    #[test]
    fn proposing_on_a_pull_request_not_in_the_lists_asks_no_forge() {
        let core = Core::in_memory();
        let id = core
            .write_note(
                "1:o/r#7".into(),
                "o/r".into(),
                "abc".into(),
                NOTES.into(),
                118,
                false,
                EDITED.into(),
                NoteInk::House,
                "Words.".into(),
            )
            .unwrap();
        let error = core.propose_house_note("1:o/r#7".into(), id).unwrap_err();
        assert!(error.to_string().contains("isn't in the lists"));
    }
}
