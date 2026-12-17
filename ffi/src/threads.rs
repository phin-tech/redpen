//! Notes, finished: a reply under a note and a note's words changed, a note suggesting a change, and a draft Answer to
//! a review comment on the Forge, posted as you when you say so. Deleting a note takes its replies with it, as the
//! database does, so Undo brings back the whole thread.
//!
//! Posting an Answer is the only call here that reaches a Forge, and everything it decides is tested without one.

use std::collections::HashMap;

use jiff::Timestamp;
use redpen_core::notes::{self, Ink, Lines, NewNote, Note, Side};
use redpen_core::{Comment, CommentKind};

use crate::review::{NoteInk, RemovedNote};
use crate::{Core, FfiError};

/// What an Answer would say on the Forge, and which comment it goes to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AnswerDraft {
    /// The Forge's number for the comment answered: the first of its thread.
    pub comment: u64,
    pub path: String,
    pub body: String,
}

/// Each review comment's number, with the first comment of its thread, following what each one answers as far as the
/// comments kept go. A first comment that wasn't kept is still the one to answer; it just can't be shown.
pub(crate) fn roots(comments: &[Comment]) -> HashMap<u64, u64> {
    let parents: HashMap<u64, Option<u64>> = comments
        .iter()
        .filter_map(|comment| match &comment.kind {
            CommentKind::Inline {
                id: Some(id),
                reply_to,
                ..
            } => Some((*id, *reply_to)),
            _ => None,
        })
        .collect();
    parents
        .keys()
        .map(|&id| {
            let mut root = id;
            // A thread can't be longer than the comments in it; a loop in what the Forge said stops there.
            for _ in 0..=parents.len() {
                match parents.get(&root) {
                    Some(Some(parent)) => root = *parent,
                    _ => break,
                }
            }
            (id, root)
        })
        .collect()
}

fn side(old_side: bool) -> Side {
    if old_side { Side::Old } else { Side::New }
}

fn words(body: &str) -> Result<String, FfiError> {
    let body = body.trim();
    if body.is_empty() {
        return Err(FfiError::Other("Write something first.".into()));
    }
    Ok(body.to_string())
}

/// A note as Undo needs it to put it back.
fn removed(note: Note) -> RemovedNote {
    RemovedNote {
        repo: note.repo,
        pull: note.pull,
        head: note.head,
        path: note.path,
        old_side: note.lines.is_some_and(|lines| lines.side == Side::Old),
        start: note.lines.map(|lines| lines.start),
        end: note.lines.map(|lines| lines.end),
        code: note.code,
        ink: note.ink.into(),
        body: note.body,
        by: note.by,
        reply_to: note.reply_to,
        suggestion: note.suggestion,
        answers: note.answers,
        resolved: note.resolved.is_some(),
        promoted: note.promoted,
        edited: note.edited,
    }
}

impl Core {
    fn note_or_gone(&self, id: i64) -> Result<Note, FfiError> {
        self.database()
            .note(id)?
            .ok_or_else(|| FfiError::Other("That note has been deleted.".into()))
    }
}

#[uniffi::export]
impl Core {
    /// Keeps your reply to note `id`, under it on its lines, and says the reply's id.
    pub fn reply_to_note(&self, id: i64, head: String, body: String) -> Result<i64, FfiError> {
        let body = words(&body)?;
        let parent = self.note_or_gone(id)?;
        // A reply to a reply goes in the same thread, under the note that started it.
        let root = parent.reply_to.unwrap_or(parent.id);
        // The database puts a reply where its note is; these are only what it's kept with.
        Ok(self.database().add_note(&NewNote {
            repo: parent.repo,
            pull: parent.pull,
            head,
            path: parent.path,
            lines: parent.lines,
            code: parent.code,
            ink: Ink::Note,
            body,
            by: "you".to_string(),
            reply_to: Some(root),
            suggestion: None,
            answers: None,
        })?)
    }

    /// Puts `body` and `ink` in place of note `id`'s words and ink, keeping who wrote it, so an agent's note can be
    /// promoted as you'd put it. One that's gone to the Forge stays as it went.
    pub fn edit_note_words(
        &self,
        id: i64,
        body: String,
        ink: NoteInk,
        subject: String,
    ) -> Result<(), FfiError> {
        let body = words(&body)?;
        let note = self.note_or_gone(id)?;
        if note.posted.is_some() {
            return Err(FfiError::Other(
                "That note has gone to the Forge, so it stays as it went.".into(),
            ));
        }
        Ok(self.database().edit_note(id, &body, ink.into(), &subject)?)
    }

    /// Keeps a note of yours on one line suggesting `suggestion` in place of its code, and says its id. Only a line the
    /// pull request keeps or adds can be, since that's all a suggested change on the Forge can replace; and a House
    /// note never goes there.
    #[expect(
        clippy::too_many_arguments,
        reason = "UniFFI hands Swift these as named arguments"
    )]
    pub fn write_suggestion(
        &self,
        subject: String,
        repo: String,
        head: String,
        path: String,
        line: u32,
        old_side: bool,
        code: String,
        ink: NoteInk,
        body: String,
        suggestion: String,
    ) -> Result<i64, FfiError> {
        if old_side {
            return Err(FfiError::Other(
                "A change can only be suggested on a line the pull request keeps or adds.".into(),
            ));
        }
        if ink == NoteInk::House {
            return Err(FfiError::Other(
                "A House note stays in Red Pen, so it can't suggest a change.".into(),
            ));
        }
        Ok(self.database().add_note(&NewNote {
            repo,
            pull: Some(subject),
            head,
            path,
            lines: Some(Lines {
                side: Side::New,
                start: line,
                end: line,
            }),
            code,
            ink: ink.into(),
            body: body.trim().to_string(),
            by: "you".to_string(),
            reply_to: None,
            suggestion: Some(suggestion.trim_end_matches('\n').to_string()),
            answers: None,
        })?)
    }

    /// Keeps a draft Answer of yours to the review comment numbered `comment` (the first of its thread), on that
    /// comment's line, and says its id. Nothing reaches the Forge until it's posted.
    #[expect(
        clippy::too_many_arguments,
        reason = "UniFFI hands Swift these as named arguments"
    )]
    pub fn draft_answer(
        &self,
        key: String,
        repo: String,
        head: String,
        path: String,
        line: u32,
        old_side: bool,
        code: String,
        comment: u64,
        body: String,
    ) -> Result<i64, FfiError> {
        let body = words(&body)?;
        Ok(self.database().add_note(&NewNote {
            repo,
            pull: Some(key),
            head,
            path,
            lines: Some(Lines {
                side: side(old_side),
                start: line,
                end: line,
            }),
            code,
            ink: Ink::Note,
            body,
            by: "you".to_string(),
            reply_to: None,
            suggestion: None,
            answers: Some(comment),
        })?)
    }

    /// What note `id` would say as an Answer on the Forge, and to which comment; none if it isn't an Answer.
    pub fn answer_draft(&self, id: i64) -> Result<Option<AnswerDraft>, FfiError> {
        let note = self.note_or_gone(id)?;
        Ok(notes::answer(&note).map(|answer| AnswerDraft {
            comment: answer.comment,
            path: answer.path,
            body: answer.body,
        }))
    }

    /// Posts the draft Answer `id` on the pull request `key` names to the comment it answers, as you, then marks it
    /// posted. Says where it is.
    pub fn post_answer(&self, key: String, id: i64) -> Result<String, FfiError> {
        let note = self.note_or_gone(id)?;
        if note.posted.is_some() {
            return Err(FfiError::Other(
                "That Answer has been posted already.".into(),
            ));
        }
        let answer = notes::answer(&note)
            .ok_or_else(|| FfiError::Other("That note isn't an Answer to a comment.".into()))?;
        let (pull, account) = self.pull_and_account(&key)?;
        // The database isn't held while the Forge is asked.
        let url = redpen_forges::post_answer(&account, &pull, &answer)
            .map_err(|error| FfiError::Other(format!("{error:#}")))?;
        self.database().posted_notes(&[id], &url)?;
        Ok(url)
    }

    /// Deletes note `id` and every reply in its thread, and says what they were, the note first, so Undo can put them
    /// all back.
    pub fn delete_note_thread(&self, id: i64) -> Result<Vec<RemovedNote>, FfiError> {
        let root = self.note_or_gone(id)?;
        let database = self.database();
        let kept = database.notes(root.pull.as_deref().unwrap_or(""), &root.repo)?;
        // Every note whose chain of replies leads to this one.
        let in_thread = |note: &Note| {
            let mut parent = note.reply_to;
            for _ in 0..=kept.len() {
                match parent {
                    Some(above) if above == id => return true,
                    Some(above) => {
                        parent = kept
                            .iter()
                            .find(|other| other.id == above)
                            .and_then(|other| other.reply_to);
                    }
                    None => return false,
                }
            }
            false
        };
        let replies: Vec<RemovedNote> = kept
            .iter()
            .filter(|note| in_thread(note))
            .cloned()
            .map(removed)
            .collect();
        // Replies go with their note.
        database.delete_note(id)?;
        Ok(std::iter::once(removed(root)).chain(replies).collect())
    }

    /// Puts back a thread [`Core::delete_note_thread`] deleted, its replies under the note again, and says the note's
    /// new id.
    pub fn restore_note_thread(&self, notes: Vec<RemovedNote>) -> Result<i64, FfiError> {
        let mut notes = notes.into_iter();
        let root = notes
            .next()
            .ok_or_else(|| FfiError::Other("There's no note to put back.".into()))?;
        let id = self.restore_note(root)?;
        for mut reply in notes {
            reply.reply_to = Some(id);
            self.restore_note(reply)?;
        }
        Ok(id)
    }

    /// Keeps `comments` (JSON, as the Forge's are kept) as what was said on the pull request `key` names when it was
    /// last active at `activity`, as fetching it would, and says how many. A driven run's comments come this way.
    pub fn keep_conversation(
        &self,
        key: String,
        activity: i64,
        comments: String,
    ) -> Result<u32, FfiError> {
        let comments: Vec<Comment> = serde_json::from_str(&comments)
            .map_err(|error| FfiError::Other(format!("Those comments can't be read: {error}")))?;
        let activity = Timestamp::from_second(activity)
            .map_err(|error| FfiError::Other(format!("{error}")))?;
        self.database()
            .cache_conversation(&key, activity, &comments)?;
        Ok(u32::try_from(comments.len()).unwrap_or(u32::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::ReviewVerdict;

    const PATCH: &str = include_str!("../fixtures/pull.patch");
    const SUBJECT: &str = "1:o/r#7";
    const REPO: &str = "o/r";
    const NOTES: &str = "crates/core/src/notes.rs";
    const EDITED: &str = "    pub edited: bool,";

    fn core_with_note() -> (Core, i64) {
        let core = Core::in_memory();
        let id = core
            .write_note(
                SUBJECT.into(),
                REPO.into(),
                "abc".into(),
                NOTES.into(),
                118,
                false,
                EDITED.into(),
                NoteInk::Wrong,
                "Is this kept?".into(),
            )
            .unwrap();
        (core, id)
    }

    fn notes(core: &Core) -> Vec<crate::DiffNote> {
        core.load_notes(SUBJECT.into(), REPO.into(), PATCH.into())
            .unwrap()
    }

    #[test]
    fn a_reply_is_kept_under_its_note_on_the_same_line_in_pencil() {
        let (core, id) = core_with_note();
        let reply = core
            .reply_to_note(id, "def".into(), " It is. ".into())
            .unwrap();
        let found = notes(&core);
        let kept = found.iter().find(|note| note.id == reply).unwrap();
        assert_eq!(kept.reply_to, Some(id));
        assert_eq!((kept.path.as_str(), kept.line), (NOTES, 118));
        assert_eq!((kept.kind, kept.body.as_str()), (NoteInk::Note, "It is."));
    }

    #[test]
    fn a_reply_to_a_reply_goes_under_the_note_that_started_the_thread() {
        let (core, id) = core_with_note();
        let first = core.reply_to_note(id, "abc".into(), "Yes.".into()).unwrap();
        let second = core
            .reply_to_note(first, "abc".into(), "Sure?".into())
            .unwrap();
        let found = notes(&core);
        assert_eq!(
            found
                .iter()
                .find(|note| note.id == second)
                .unwrap()
                .reply_to,
            Some(id)
        );
    }

    #[test]
    fn an_empty_reply_is_refused() {
        let (core, id) = core_with_note();
        assert!(core.reply_to_note(id, "abc".into(), "  ".into()).is_err());
    }

    #[test]
    fn editing_a_notes_words_keeps_its_place_and_says_it_was_edited() {
        let (core, id) = core_with_note();
        core.edit_note_words(id, "Why a bool?".into(), NoteInk::Consider, SUBJECT.into())
            .unwrap();
        let found = &notes(&core)[0];
        assert_eq!(
            (found.body.as_str(), found.kind),
            ("Why a bool?", NoteInk::Consider)
        );
        assert!(found.edited);
        assert_eq!(found.line, 118);
    }

    #[test]
    fn a_note_gone_to_the_forge_cant_be_edited() {
        let (core, id) = core_with_note();
        core.database()
            .posted_notes(&[id], "https://example.com/r")
            .unwrap();
        assert!(
            core.edit_note_words(id, "New.".into(), NoteInk::Wrong, SUBJECT.into())
                .is_err()
        );
    }

    #[test]
    fn a_suggestion_is_shown_against_its_code_and_goes_in_the_review_as_one() {
        let core = Core::in_memory();
        let id = core
            .write_suggestion(
                SUBJECT.into(),
                REPO.into(),
                "abc".into(),
                NOTES.into(),
                118,
                false,
                EDITED.into(),
                NoteInk::Consider,
                "Say how many.".into(),
                "    pub edits: u32,\n".into(),
            )
            .unwrap();
        let found = &notes(&core)[0];
        assert_eq!(found.suggestion.as_deref(), Some("    pub edits: u32,"));
        assert_eq!(found.code, EDITED);
        core.promote_note(id, true).unwrap();
        let draft = core
            .review_draft(
                SUBJECT.into(),
                REPO.into(),
                PATCH.into(),
                String::new(),
                ReviewVerdict::Comment,
            )
            .unwrap();
        assert_eq!(
            draft.comments[0].body,
            "Say how many.\n\n```suggestion\n    pub edits: u32,\n```"
        );
    }

    #[test]
    fn a_change_cant_be_suggested_on_a_removed_line_or_in_a_house_note() {
        let core = Core::in_memory();
        let suggest = |old_side, ink| {
            core.write_suggestion(
                SUBJECT.into(),
                REPO.into(),
                "abc".into(),
                NOTES.into(),
                118,
                old_side,
                EDITED.into(),
                ink,
                String::new(),
                "x".into(),
            )
        };
        assert!(suggest(true, NoteInk::Wrong).is_err());
        assert!(suggest(false, NoteInk::House).is_err());
    }

    fn inline(id: u64, reply_to: Option<u64>) -> Comment {
        Comment {
            author: "ana".into(),
            at: Timestamp::from_second(1_700_000_000).unwrap(),
            body: format!("Comment {id}"),
            kind: CommentKind::Inline {
                path: NOTES.into(),
                line: Some(118),
                code: format!("+{EDITED}"),
                id: Some(id),
                reply_to,
            },
            bot: false,
        }
    }

    #[test]
    fn each_review_comment_knows_the_first_of_its_thread() {
        let roots = roots(&[
            inline(1, None),
            inline(2, Some(1)),
            inline(3, Some(2)),
            inline(9, Some(8)),
        ]);
        assert_eq!(roots[&1], 1);
        assert_eq!(roots[&3], 1);
        // Its first comment wasn't kept, and is still the one to answer.
        assert_eq!(roots[&9], 8);
    }

    #[test]
    fn a_kept_conversation_gives_comments_with_their_numbers_and_threads() {
        let core = Core::in_memory();
        let json = serde_json::to_string(&[inline(1, None), inline(2, Some(1))]).unwrap();
        let kept = core
            .keep_conversation(SUBJECT.into(), 1_700_000_000, json)
            .unwrap();
        assert_eq!(kept, 2);
        let comments = core
            .forge_comments(SUBJECT.into(), 1_700_000_000, PATCH.into())
            .unwrap();
        assert_eq!(comments.len(), 2);
        assert_eq!((comments[1].id, comments[1].root), (Some(2), Some(1)));
    }

    #[test]
    fn a_draft_answer_sits_on_its_comments_line_and_stays_out_of_the_review() {
        let core = Core::in_memory();
        let id = core
            .draft_answer(
                SUBJECT.into(),
                REPO.into(),
                "abc".into(),
                NOTES.into(),
                118,
                false,
                EDITED.into(),
                1,
                "It's kept for the edit mark.".into(),
            )
            .unwrap();
        let found = &notes(&core)[0];
        assert_eq!((found.answers, found.line), (Some(1), 118));
        assert_eq!(
            core.answer_draft(id).unwrap(),
            Some(AnswerDraft {
                comment: 1,
                path: NOTES.into(),
                body: "It's kept for the edit mark.".into(),
            })
        );
        core.promote_note(id, true).unwrap();
        let draft = core
            .review_draft(
                SUBJECT.into(),
                REPO.into(),
                PATCH.into(),
                "Fine.".into(),
                ReviewVerdict::Comment,
            )
            .unwrap();
        assert!(draft.comments.is_empty());
    }

    #[test]
    fn a_note_thats_no_answer_has_no_answer_draft() {
        let (core, id) = core_with_note();
        assert_eq!(core.answer_draft(id).unwrap(), None);
    }

    #[test]
    fn posting_an_answer_on_a_pull_request_not_in_the_lists_asks_no_forge() {
        let core = Core::in_memory();
        let id = core
            .draft_answer(
                SUBJECT.into(),
                REPO.into(),
                "abc".into(),
                NOTES.into(),
                118,
                false,
                EDITED.into(),
                1,
                "Yes.".into(),
            )
            .unwrap();
        let error = core.post_answer(SUBJECT.into(), id).unwrap_err();
        assert!(error.to_string().contains("isn't in the lists"));
    }

    #[test]
    fn posting_a_note_thats_no_answer_is_refused_before_any_forge() {
        let (core, id) = core_with_note();
        let error = core.post_answer(SUBJECT.into(), id).unwrap_err();
        assert!(error.to_string().contains("isn't an Answer"));
    }

    #[test]
    fn an_edited_note_deleted_and_put_back_still_says_it_was_edited() {
        let (core, id) = core_with_note();
        core.edit_note_words(id, "Why a bool?".into(), NoteInk::Consider, SUBJECT.into())
            .unwrap();
        let removed = core.delete_note_thread(id).unwrap();
        let again = core.restore_note_thread(removed).unwrap();
        let found = notes(&core);
        let note = found.iter().find(|note| note.id == again).unwrap();
        assert!(note.edited);
        assert_eq!(note.body, "Why a bool?");
        assert_eq!(note.ink, "Consider");
    }

    #[test]
    fn deleting_a_note_takes_its_thread_and_undo_brings_all_of_it_back() {
        let (core, id) = core_with_note();
        core.reply_to_note(id, "abc".into(), "One.".into()).unwrap();
        core.reply_to_note(id, "abc".into(), "Two.".into()).unwrap();
        core.resolve_note(id, true).unwrap();
        let removed = core.delete_note_thread(id).unwrap();
        assert_eq!(removed.len(), 3);
        assert!(notes(&core).is_empty());
        let again = core.restore_note_thread(removed).unwrap();
        let found = notes(&core);
        assert_eq!(found.len(), 3);
        assert!(found.iter().find(|note| note.id == again).unwrap().resolved);
        assert_eq!(
            found
                .iter()
                .filter(|note| note.reply_to == Some(again))
                .count(),
            2
        );
    }
}
