//! Notes in ink on a diff's lines.

use redpen_core::notes::{self, Ink, Lines, NewNote, Side};

use crate::review::NoteInk;
use crate::{Core, FfiError};

#[derive(Debug, uniffi::Record)]
pub struct DiffNote {
    pub id: i64,
    pub path: String,
    /// The line it's shown under, on the old side or the new.
    pub line: u32,
    pub old_side: bool,
    pub ink: String,
    pub kind: NoteInk,
    pub body: String,
    pub by: String,
    pub resolved: bool,
    /// Waiting to go in your next review.
    pub promoted: bool,
    /// Gone to the Forge in a review, or to the agent in a Round.
    pub posted: bool,
    /// On Local Changes, so it goes to their agent in a Round rather than to a Forge.
    pub local: bool,
    /// The note this answers, which it's shown under.
    pub reply_to: Option<i64>,
    /// The Forge's number for the review comment this is a draft answer to.
    pub answers: Option<u64>,
    /// The code it suggests putting in place of its lines; empty suggests removing them.
    pub suggestion: Option<String>,
    /// The code on its lines when it was written, which a suggestion is shown against.
    pub code: String,
    /// Its words have been changed since it was written.
    pub edited: bool,
}

#[uniffi::export]
impl Core {
    /// The notes on `subject` that still have their code in `patch`, each where that code is now.
    pub fn load_notes(
        &self,
        subject: String,
        repo: String,
        patch: String,
    ) -> Result<Vec<DiffNote>, FfiError> {
        let local = redpen_core::local::is_local(&subject);
        Ok(self
            .database()
            .notes(&subject, &repo)?
            .into_iter()
            .filter_map(|note| {
                let side = note.lines.map_or(Side::New, |lines| lines.side);
                let lines = notes::place(&note, &notes::lines_of(&patch, &note.path, side))?;
                Some(DiffNote {
                    id: note.id,
                    path: note.path,
                    line: lines.end,
                    old_side: lines.side == Side::Old,
                    ink: note.ink.label().to_string(),
                    kind: note.ink.into(),
                    body: note.body,
                    by: note.by,
                    resolved: note.resolved.is_some(),
                    promoted: note.promoted,
                    posted: note.posted.is_some(),
                    local,
                    reply_to: note.reply_to,
                    answers: note.answers,
                    suggestion: note.suggestion,
                    code: note.code,
                    edited: note.edited,
                })
            })
            .collect())
    }

    /// Keeps a note of yours on one line, and says its id.
    #[expect(
        clippy::too_many_arguments,
        reason = "UniFFI hands Swift these as named arguments"
    )]
    pub fn add_note(
        &self,
        subject: String,
        repo: String,
        head: String,
        path: String,
        line: u32,
        old_side: bool,
        code: String,
        body: String,
    ) -> Result<i64, FfiError> {
        let side = if old_side { Side::Old } else { Side::New };
        Ok(self.database().add_note(&NewNote {
            repo,
            pull: Some(subject),
            head,
            path,
            lines: Some(Lines {
                side,
                start: line,
                end: line,
            }),
            code,
            ink: Ink::Note,
            body,
            by: "you".to_string(),
            reply_to: None,
            suggestion: None,
            answers: None,
        })?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,2 +1,3 @@
 fn a() {}
+fn b() {}
 fn c() {}
";

    #[test]
    fn a_note_added_on_a_line_is_found_on_it_again() {
        let core = Core::in_memory();
        let (subject, repo) = ("local:/clone#topic".to_string(), "o/r".to_string());
        core.add_note(
            subject.clone(),
            repo.clone(),
            "abc".into(),
            "src/a.rs".into(),
            2,
            false,
            "fn b() {}".into(),
            "Why b?".into(),
        )
        .unwrap();
        let notes = core.load_notes(subject, repo, PATCH.into()).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].line, notes[0].old_side), (2, false));
        assert_eq!(notes[0].body, "Why b?");
    }
}
