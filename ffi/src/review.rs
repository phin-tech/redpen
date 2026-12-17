//! Reviewing changes: notes in each ink and what's done to them, files marked Viewed, the Forge's review comments on
//! their lines, and your review, built from the notes promoted into it and posted to the Forge.
//!
//! A subject is what the changes are of: a pull request by `Pull::key`, or Local Changes by their key. Posting is the
//! only call here that reaches a Forge, and it's built so that everything it decides is tested without one.

use std::collections::HashMap;

use jiff::Timestamp;
use redpen_core::notes::{self, Ink, Lines, NewNote, Note, Side};
use redpen_core::{CommentKind, diffs};

use crate::{Core, FfiError};

/// What a note is, which says how it's drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NoteInk {
    /// The code is broken or breaks a rule.
    Wrong,
    /// It could be better.
    Consider,
    /// A note that asks nothing.
    Note,
    /// What the team knows about this code, in any pull request that changes it. Never goes to the Forge.
    House,
}

impl From<Ink> for NoteInk {
    fn from(ink: Ink) -> Self {
        match ink {
            Ink::Wrong => Self::Wrong,
            Ink::Consider => Self::Consider,
            Ink::Note => Self::Note,
            Ink::House => Self::House,
        }
    }
}

impl From<NoteInk> for Ink {
    fn from(ink: NoteInk) -> Self {
        match ink {
            NoteInk::Wrong => Self::Wrong,
            NoteInk::Consider => Self::Consider,
            NoteInk::Note => Self::Note,
            NoteInk::House => Self::House,
        }
    }
}

/// What a review says of the pull request as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReviewVerdict {
    Approve,
    Comment,
    RequestChanges,
}

impl From<ReviewVerdict> for redpen_core::Verdict {
    fn from(verdict: ReviewVerdict) -> Self {
        match verdict {
            ReviewVerdict::Approve => Self::Approved,
            ReviewVerdict::Comment => Self::Commented,
            ReviewVerdict::RequestChanges => Self::ChangesRequested,
        }
    }
}

/// A note as it was before it was deleted, to put back on Undo.
#[derive(Debug, Clone, uniffi::Record)]
pub struct RemovedNote {
    pub repo: String,
    pub pull: Option<String>,
    pub head: String,
    pub path: String,
    pub old_side: bool,
    pub start: Option<u32>,
    pub end: Option<u32>,
    pub code: String,
    pub ink: NoteInk,
    pub body: String,
    pub by: String,
    pub reply_to: Option<i64>,
    pub suggestion: Option<String>,
    pub answers: Option<u64>,
    pub resolved: bool,
    pub promoted: bool,
    /// Whether its words had been edited, so it's put back saying Edited.
    pub edited: bool,
}

/// A comment of your review on lines of a file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReviewComment {
    pub path: String,
    pub start: u32,
    pub end: u32,
    pub old_side: bool,
    pub body: String,
}

/// Your review as it would be posted: its words, with the notes that can't go on lines said in them, and the comments
/// on lines.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReviewDraft {
    pub body: String,
    pub verdict: ReviewVerdict,
    pub comments: Vec<ReviewComment>,
    /// Promoted notes that aren't on lines the diff shows, so went in the words instead.
    pub folded: u32,
    /// Every note the review takes, which are marked posted once it is.
    pub notes: Vec<i64>,
}

/// A comment someone left on lines of the pull request on its Forge, where those lines are now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ForgeComment {
    pub path: String,
    pub line: u32,
    pub old_side: bool,
    pub author: String,
    pub body: String,
    /// Seconds since 1970.
    pub at: i64,
    pub bot: bool,
    /// The Forge's own number for it; none when it wasn't fetched with one, and then it can't be answered.
    pub id: Option<u64>,
    /// The first comment of its thread, which an answer goes to, since GitHub only takes an answer to that one.
    pub root: Option<u64>,
}

fn side(old_side: bool) -> Side {
    if old_side { Side::Old } else { Side::New }
}

/// The notes a review on `subject` would take: promoted, not yet posted, and neither replies nor draft answers to the
/// Forge's comments, which go to their own threads.
pub(crate) fn promoted(notes: Vec<Note>) -> Vec<Note> {
    notes
        .into_iter()
        .filter(|note| {
            note.promoted
                && note.posted.is_none()
                && note.reply_to.is_none()
                && note.answers.is_none()
        })
        .collect()
}

/// `subject`'s review, with each promoted note on its lines as `patch` now has them.
fn draft(
    notes: Vec<Note>,
    patch: &str,
    summary: &str,
    verdict: ReviewVerdict,
) -> Result<ReviewDraft, FfiError> {
    let placed: Vec<(Note, Option<Lines>)> = promoted(notes)
        .into_iter()
        .map(|note| {
            let now = note.lines.and_then(|lines| {
                notes::place(&note, &notes::lines_of(patch, &note.path, lines.side))
            });
            (note, now)
        })
        .collect();
    // Approving says enough on its own; anything else needs words or comments.
    if summary.trim().is_empty() && placed.is_empty() && verdict != ReviewVerdict::Approve {
        return Err(FfiError::Other(
            "Write a summary or promote a note into the review first.".into(),
        ));
    }
    let review = notes::review(summary, verdict.into(), &placed);
    Ok(ReviewDraft {
        body: review.body,
        verdict,
        comments: review
            .comments
            .into_iter()
            .map(|comment| ReviewComment {
                path: comment.path,
                start: comment.lines.start,
                end: comment.lines.end,
                old_side: comment.lines.side == Side::Old,
                body: comment.body,
            })
            .collect(),
        folded: u32::try_from(placed.iter().filter(|(_, lines)| lines.is_none()).count())
            .unwrap_or(u32::MAX),
        notes: placed.iter().map(|(note, _)| note.id).collect(),
    })
}

/// Each file of `patch`, by path, with the fingerprint of its part of it.
fn fingerprints(patch: &str) -> HashMap<String, String> {
    diffs::sections(patch)
        .into_iter()
        .map(|section| (section.path, diffs::fingerprint(section.text)))
        .collect()
}

#[uniffi::export]
impl Core {
    /// Keeps a note of yours in `ink` on lines `start` to `end`, and says its id. A House note belongs to the
    /// repository's code rather than to `subject`, so it shows in any changes to that code.
    #[expect(
        clippy::too_many_arguments,
        reason = "UniFFI hands Swift these as named arguments"
    )]
    pub fn write_note(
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
    ) -> Result<i64, FfiError> {
        Ok(self.database().add_note(&NewNote {
            repo,
            pull: (ink != NoteInk::House).then_some(subject),
            head,
            path,
            lines: Some(Lines {
                side: side(old_side),
                start: line,
                end: line,
            }),
            code,
            ink: ink.into(),
            body,
            by: "you".to_string(),
            reply_to: None,
            suggestion: None,
            answers: None,
        })?)
    }

    /// Resolves note `id`, or with `resolved` false, opens it again.
    pub fn resolve_note(&self, id: i64, resolved: bool) -> Result<(), FfiError> {
        Ok(self.database().resolve_note(id, resolved)?)
    }

    /// Puts note `id` in your next review, or takes it out. A House note stays in Red Pen and a posted one has gone,
    /// so neither can be.
    pub fn promote_note(&self, id: i64, promoted: bool) -> Result<(), FfiError> {
        let database = self.database();
        let note = database
            .note(id)?
            .ok_or_else(|| FfiError::Other("That note has been deleted.".into()))?;
        if promoted && note.ink == Ink::House {
            return Err(FfiError::Other(
                "A House note stays in Red Pen; it doesn't go in a review.".into(),
            ));
        }
        if note.posted.is_some() {
            return Err(FfiError::Other("That note has been posted already.".into()));
        }
        Ok(database.promote_note(id, promoted)?)
    }

    /// Puts note `id` in `ink`, keeping its words. Turning it into a House note, or out of one, moves it between
    /// `subject` and the repository's code.
    pub fn set_note_ink(&self, id: i64, ink: NoteInk, subject: String) -> Result<(), FfiError> {
        let database = self.database();
        let note = database
            .note(id)?
            .ok_or_else(|| FfiError::Other("That note has been deleted.".into()))?;
        Ok(database.edit_note(id, &note.body, ink.into(), &subject)?)
    }

    /// Deletes note `id`, and says what it was, so Undo can put it back.
    pub fn delete_note(&self, id: i64) -> Result<RemovedNote, FfiError> {
        let database = self.database();
        let note = database
            .note(id)?
            .ok_or_else(|| FfiError::Other("That note has been deleted already.".into()))?;
        database.delete_note(id)?;
        Ok(RemovedNote {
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
        })
    }

    /// Puts a deleted note back, resolved, promoted and edited as it was, and says its new id.
    pub fn restore_note(&self, note: RemovedNote) -> Result<i64, FfiError> {
        let database = self.database();
        let lines = match (note.start, note.end) {
            (Some(start), Some(end)) => Some(Lines {
                side: side(note.old_side),
                start,
                end,
            }),
            _ => None,
        };
        // The database counts edits, so one more puts back the word Edited. A note on no pull request's changes and
        // not House ink would be moved by it, so it's left as it is.
        let edited = note
            .edited
            .then(|| {
                note.pull
                    .clone()
                    .or((note.ink == NoteInk::House).then(String::new))
            })
            .flatten()
            .map(|subject| (subject, note.body.clone(), note.ink));
        let id = database.add_note(&NewNote {
            repo: note.repo,
            pull: note.pull,
            head: note.head,
            path: note.path,
            lines,
            code: note.code,
            ink: note.ink.into(),
            body: note.body,
            by: note.by,
            reply_to: note.reply_to,
            suggestion: note.suggestion,
            answers: note.answers,
        })?;
        if note.resolved {
            database.resolve_note(id, true)?;
        }
        if note.promoted {
            database.promote_note(id, true)?;
        }
        if let Some((subject, body, ink)) = edited {
            database.edit_note(id, &body, ink.into(), &subject)?;
        }
        Ok(id)
    }

    /// The files of `patch` marked Viewed on `subject` whose changes are still as they were when they were.
    pub fn viewed_paths(&self, subject: String, patch: String) -> Result<Vec<String>, FfiError> {
        let viewed = self.database().viewed(&subject)?;
        let mut paths: Vec<String> = fingerprints(&patch)
            .into_iter()
            .filter(|(path, now)| viewed.get(path) == Some(now))
            .map(|(path, _)| path)
            .collect();
        paths.sort();
        Ok(paths)
    }

    /// Marks `path` Viewed on `subject` with its changes as `patch` has them, or not Viewed.
    pub fn set_viewed(
        &self,
        subject: String,
        patch: String,
        path: String,
        viewed: bool,
    ) -> Result<(), FfiError> {
        let fingerprint = fingerprints(&patch).remove(&path);
        if viewed && fingerprint.is_none() {
            return Err(FfiError::Other(format!("{path} isn't in these changes.")));
        }
        Ok(self.database().set_viewed(
            &subject,
            &path,
            fingerprint.filter(|_| viewed).as_deref(),
        )?)
    }

    /// The review promoted notes on `subject` would make with `summary` and `verdict`, on `patch`'s lines.
    pub fn review_draft(
        &self,
        subject: String,
        repo: String,
        patch: String,
        summary: String,
        verdict: ReviewVerdict,
    ) -> Result<ReviewDraft, FfiError> {
        let notes = self.database().notes(&subject, &repo)?;
        draft(notes, &patch, &summary, verdict)
    }

    /// Posts your review of the pull request `key` names on its Forge, as you, with the notes promoted into it on
    /// `patch`'s lines, then marks them posted. Says the review's address.
    pub fn post_review(
        &self,
        key: String,
        patch: String,
        summary: String,
        verdict: ReviewVerdict,
    ) -> Result<String, FfiError> {
        self.refuse_made_up()?;
        let (pull, account) = self.pull_and_account(&key)?;
        let notes = self.database().notes(&key, &pull.repo)?;
        let draft = draft(notes, &patch, &summary, verdict)?;
        let review = notes::Review {
            body: draft.body,
            verdict: verdict.into(),
            comments: draft
                .comments
                .into_iter()
                .map(|comment| notes::LineComment {
                    path: comment.path,
                    lines: Lines {
                        side: side(comment.old_side),
                        start: comment.start,
                        end: comment.end,
                    },
                    body: comment.body,
                })
                .collect(),
        };
        // The database isn't held while the Forge is asked.
        let url = redpen_forges::post_review(&account, &pull, &review)
            .map_err(|error| FfiError::Other(format!("{error:#}")))?;
        self.database().posted_notes(&draft.notes, &url)?;
        Ok(url)
    }

    /// The comments on lines of the pull request `key` names, as its conversation was kept at `activity`, each where
    /// its line is in `patch`. A comment whose line has gone isn't shown.
    pub fn forge_comments(
        &self,
        key: String,
        activity: i64,
        patch: String,
    ) -> Result<Vec<ForgeComment>, FfiError> {
        let Ok(activity) = Timestamp::from_second(activity) else {
            return Ok(vec![]);
        };
        let comments = self
            .database()
            .conversation(&key, activity)?
            .unwrap_or_default();
        let roots = crate::threads::roots(&comments);
        Ok(comments
            .into_iter()
            .filter_map(|comment| {
                let CommentKind::Inline {
                    path,
                    line,
                    code,
                    id,
                    ..
                } = comment.kind
                else {
                    return None;
                };
                let (side, text) = notes::commented(&code);
                let near = line.map(|line| Lines {
                    side,
                    start: line,
                    end: line,
                });
                let lines = notes::find(text, near, side, &notes::lines_of(&patch, &path, side))?;
                Some(ForgeComment {
                    path,
                    line: lines.end,
                    old_side: side == Side::Old,
                    author: comment.author,
                    body: comment.body,
                    at: comment.at.as_second(),
                    bot: comment.bot,
                    root: id.map(|id| roots.get(&id).copied().unwrap_or(id)),
                    id,
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five files in three folders, from Red Pen's own history.
    const PATCH: &str = include_str!("../fixtures/pull.patch");
    const SUBJECT: &str = "1:o/r#7";
    const REPO: &str = "o/r";
    const NOTES: &str = "crates/core/src/notes.rs";
    const EDITED: &str = "    pub edited: bool,";

    fn core_with_note(ink: NoteInk) -> (Core, i64) {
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
                ink,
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
    fn a_note_is_kept_in_the_ink_it_was_written_in() {
        let (core, _) = core_with_note(NoteInk::Wrong);
        let found = notes(&core);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, NoteInk::Wrong);
        assert_eq!((found[0].path.as_str(), found[0].line), (NOTES, 118));
    }

    #[test]
    fn a_house_note_belongs_to_the_repository_and_shows_in_other_changes() {
        let (core, _) = core_with_note(NoteInk::House);
        let elsewhere = core
            .load_notes("1:o/r#8".into(), REPO.into(), PATCH.into())
            .unwrap();
        assert_eq!(elsewhere.len(), 1);
        assert_eq!(elsewhere[0].kind, NoteInk::House);
    }

    #[test]
    fn a_resolved_note_says_so_and_opens_again() {
        let (core, id) = core_with_note(NoteInk::Consider);
        core.resolve_note(id, true).unwrap();
        assert!(notes(&core)[0].resolved);
        core.resolve_note(id, false).unwrap();
        assert!(!notes(&core)[0].resolved);
    }

    #[test]
    fn changing_a_notes_ink_keeps_its_words() {
        let (core, id) = core_with_note(NoteInk::Note);
        core.set_note_ink(id, NoteInk::Wrong, SUBJECT.into())
            .unwrap();
        let found = notes(&core);
        assert_eq!(found[0].kind, NoteInk::Wrong);
        assert_eq!(found[0].body, "Is this kept?");
    }

    #[test]
    fn a_deleted_note_comes_back_resolved_and_promoted_as_it_was() {
        let (core, id) = core_with_note(NoteInk::Wrong);
        core.promote_note(id, true).unwrap();
        core.resolve_note(id, true).unwrap();
        let removed = core.delete_note(id).unwrap();
        assert!(notes(&core).is_empty());
        core.restore_note(removed).unwrap();
        let found = notes(&core);
        assert_eq!(found.len(), 1);
        assert!(found[0].resolved && found[0].promoted);
        assert_eq!(found[0].line, 118);
    }

    #[test]
    fn a_house_note_cant_be_promoted_into_a_review() {
        let (core, id) = core_with_note(NoteInk::House);
        assert!(core.promote_note(id, true).is_err());
    }

    #[test]
    fn a_file_marked_viewed_stays_viewed_until_its_changes_change() {
        let core = Core::in_memory();
        core.set_viewed(SUBJECT.into(), PATCH.into(), NOTES.into(), true)
            .unwrap();
        assert_eq!(
            core.viewed_paths(SUBJECT.into(), PATCH.into()).unwrap(),
            [NOTES]
        );
        let changed = PATCH.replace("pub edited: bool,", "pub edited: u32,");
        assert!(
            core.viewed_paths(SUBJECT.into(), changed)
                .unwrap()
                .is_empty()
        );
        core.set_viewed(SUBJECT.into(), PATCH.into(), NOTES.into(), false)
            .unwrap();
        assert!(
            core.viewed_paths(SUBJECT.into(), PATCH.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_file_not_in_the_changes_cant_be_marked_viewed() {
        let core = Core::in_memory();
        assert!(
            core.set_viewed(SUBJECT.into(), PATCH.into(), "nowhere.rs".into(), true)
                .is_err()
        );
    }

    #[test]
    fn a_review_takes_only_promoted_notes_each_on_its_line() {
        let (core, id) = core_with_note(NoteInk::Wrong);
        let left_out = core
            .write_note(
                SUBJECT.into(),
                REPO.into(),
                "abc".into(),
                "justfile".into(),
                1,
                false,
                String::new(),
                NoteInk::Note,
                "Not promoted.".into(),
            )
            .unwrap();
        core.promote_note(id, true).unwrap();
        let draft = core
            .review_draft(
                SUBJECT.into(),
                REPO.into(),
                PATCH.into(),
                "Two things.".into(),
                ReviewVerdict::RequestChanges,
            )
            .unwrap();
        assert_eq!(draft.notes, [id]);
        assert!(!draft.notes.contains(&left_out));
        assert_eq!(
            draft.comments,
            [ReviewComment {
                path: NOTES.into(),
                start: 118,
                end: 118,
                old_side: false,
                body: "Is this kept?".into(),
            }]
        );
        assert_eq!((draft.body.as_str(), draft.folded), ("Two things.", 0));
    }

    #[test]
    fn a_promoted_note_whose_code_has_gone_is_said_in_the_reviews_words() {
        let (core, id) = core_with_note(NoteInk::Wrong);
        core.promote_note(id, true).unwrap();
        let gone = PATCH.replace(EDITED, "    pub changed: bool,");
        let draft = core
            .review_draft(
                SUBJECT.into(),
                REPO.into(),
                gone,
                String::new(),
                ReviewVerdict::Comment,
            )
            .unwrap();
        assert!(draft.comments.is_empty());
        assert_eq!(draft.folded, 1);
        assert!(
            draft
                .body
                .contains("**crates/core/src/notes.rs**: Is this kept?")
        );
    }

    #[test]
    fn an_empty_review_is_refused_unless_it_approves() {
        let core = Core::in_memory();
        let empty = |verdict| {
            core.review_draft(
                SUBJECT.into(),
                REPO.into(),
                PATCH.into(),
                " ".into(),
                verdict,
            )
        };
        assert!(empty(ReviewVerdict::Comment).is_err());
        assert!(empty(ReviewVerdict::RequestChanges).is_err());
        assert!(empty(ReviewVerdict::Approve).is_ok());
    }

    #[test]
    fn posting_a_review_of_a_pull_request_not_in_the_lists_asks_no_forge() {
        let error = Core::in_memory()
            .post_review(
                SUBJECT.into(),
                PATCH.into(),
                "Fine.".into(),
                ReviewVerdict::Approve,
            )
            .unwrap_err();
        assert!(error.to_string().contains("isn't in the lists"));
    }

    #[test]
    fn a_forge_comment_is_shown_where_its_line_is_now() {
        let core = Core::in_memory();
        let at = Timestamp::from_second(1_700_000_000).unwrap();
        let inline = |line, code: &str| redpen_core::Comment {
            author: "ana".into(),
            at,
            body: "Why a bool?".into(),
            kind: CommentKind::Inline {
                path: NOTES.into(),
                line: Some(line),
                code: code.into(),
                id: Some(9),
                reply_to: None,
            },
            bot: false,
        };
        core.database()
            .cache_conversation(
                SUBJECT,
                at,
                &[
                    // Written when the line was a few lines higher.
                    inline(110, &format!("+{EDITED}")),
                    // On code that's gone.
                    inline(40, "+fn gone() {}"),
                ],
            )
            .unwrap();
        let found = core
            .forge_comments(SUBJECT.into(), at.as_second(), PATCH.into())
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].old_side), (118, false));
        assert_eq!(found[0].author, "ana");
    }
}
