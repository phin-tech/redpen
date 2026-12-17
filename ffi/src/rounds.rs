//! Rounds of feedback on Local Changes: what's sent to the agent writing the branch, at once, when you've finished
//! looking. It's kept in the database as the agent will read it, so `redpen poll`, run by the agent in the clone,
//! hands it over with the app closed (`docs/adr/0002-…`). Nothing here runs anything of the agent's.

use std::path::Path;

use redpen_core::local::Checkout;
use redpen_core::notes::{self, Lines, Note};
use redpen_core::rounds;

use crate::review::{ReviewVerdict, promoted};
use crate::{Core, FfiError};

/// What a note sent in a round keeps for where it went, with the round's id after it, as the GPUI app writes it.
const ROUND_LINK: &str = "redpen:round/";

/// A round as it would be sent: what the agent reads, and the notes in it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoundDraft {
    pub text: String,
    /// The notes it takes, which are marked sent once it is.
    pub notes: Vec<i64>,
    /// Promoted notes whose code has gone from `patch`, said as such in the text.
    pub moved: u32,
}

/// The round on the Local Changes `subject` names, checked out in `folder`: its key, and what the agent would read.
fn draft(
    core: &Core,
    folder: &str,
    subject: &str,
    patch: &str,
    summary: &str,
    verdict: ReviewVerdict,
) -> Result<(String, RoundDraft), FfiError> {
    let checkout = Checkout::open(Path::new(folder))?;
    let key = checkout.key();
    // `patch` is the branch that was read; another checked out since would get a round about the wrong changes.
    if key != subject {
        return Err(FfiError::Other(format!(
            "{} has {} checked out now. Read the Local Changes again first.",
            checkout.root.display(),
            checkout.branch
        )));
    }
    let notes = core.database().notes(&key, &checkout.repo)?;
    let placed: Vec<(Note, Option<Lines>)> = promoted(notes)
        .into_iter()
        .map(|note| {
            let now = note.lines.and_then(|lines| {
                notes::place(&note, &notes::lines_of(patch, &note.path, lines.side))
            });
            (note, now)
        })
        .collect();
    // Saying it looks good is enough on its own; anything else needs words or notes.
    if summary.trim().is_empty() && placed.is_empty() && verdict != ReviewVerdict::Approve {
        return Err(FfiError::Other(
            "Write a summary or add a note to the round first.".into(),
        ));
    }
    let moved = placed
        .iter()
        .filter(|(note, lines)| note.lines.is_some() && lines.is_none())
        .count();
    Ok((
        key,
        RoundDraft {
            text: rounds::text(&checkout.branch, summary, verdict.into(), &placed),
            notes: placed.iter().map(|(note, _)| note.id).collect(),
            moved: u32::try_from(moved).unwrap_or(u32::MAX),
        },
    ))
}

#[uniffi::export]
impl Core {
    /// The round `summary`, `verdict` and the notes promoted on the Local Changes `subject` in `folder` would make, on `patch`'s
    /// lines, as the agent will read it. Copy as Prompt gives this to an agent that doesn't poll.
    pub fn round_draft(
        &self,
        folder: String,
        subject: String,
        patch: String,
        summary: String,
        verdict: ReviewVerdict,
    ) -> Result<RoundDraft, FfiError> {
        Ok(draft(self, &folder, &subject, &patch, &summary, verdict)?.1)
    }

    /// Sends that round: kept for `redpen poll` in the clone to hand over, its notes noted as sent in it, so they leave
    /// the next round. Says the round's id.
    pub fn send_round(
        &self,
        folder: String,
        subject: String,
        patch: String,
        summary: String,
        verdict: ReviewVerdict,
    ) -> Result<i64, FfiError> {
        let (key, round) = draft(self, &folder, &subject, &patch, &summary, verdict)?;
        let database = self.database();
        let id = database.send_round(&key, verdict.into(), &round.text)?;
        database.posted_notes(&round.notes, &format!("{ROUND_LINK}{id}"))?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use redpen_mcp::Polled;

    use crate::hooks::scratch_core;
    use crate::review::{NoteInk, ReviewVerdict};
    use crate::{Core, FfiError};

    fn git(folder: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(folder)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A clone of `acme/pool` on a branch `lease` with one commit past `main`, and its Local Changes' patch.
    fn clone(core: &Core) -> (PathBuf, String) {
        let folder = core.folder.join("clones/pool");
        std::fs::create_dir_all(&folder).unwrap();
        git(&folder, &["init", "-q", "-b", "main"]);
        git(
            &folder,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/pool.git",
            ],
        );
        std::fs::write(folder.join("pool.rs"), "fn run() {}\n").unwrap();
        git(&folder, &["add", "."]);
        git(&folder, &["commit", "-qm", "a"]);
        git(&folder, &["checkout", "-qb", "lease"]);
        std::fs::write(folder.join("pool.rs"), "fn run() {\n    lease();\n}\n").unwrap();
        git(&folder, &["commit", "-qam", "b"]);
        let local = core.local_changes(folder.display().to_string()).unwrap();
        (folder, local.patch)
    }

    fn poll(core: &Core, folder: &Path) -> Polled {
        redpen_mcp::poll(
            &core.database(),
            folder,
            Some(Duration::ZERO),
            Duration::ZERO,
        )
        .unwrap()
    }

    #[test]
    fn a_round_sent_on_local_changes_is_what_redpen_poll_hands_the_agent_once() {
        let core = scratch_core("rounds-poll", "");
        let (folder, patch) = clone(&core);
        let local = core.local_changes(folder.display().to_string()).unwrap();
        let note = core
            .write_note(
                local.key.clone(),
                local.repo.clone(),
                local.head.clone(),
                "pool.rs".into(),
                2,
                false,
                "    lease();".into(),
                NoteInk::Wrong,
                "The lease is never released.".into(),
            )
            .unwrap();
        core.promote_note(note, true).unwrap();
        let folder_name = folder.display().to_string();

        let draft = core
            .round_draft(
                folder_name.clone(),
                local.key.clone(),
                patch.clone(),
                "Release it first.".into(),
                ReviewVerdict::RequestChanges,
            )
            .unwrap();
        assert_eq!(draft.notes, vec![note]);
        assert_eq!(draft.moved, 0);
        assert!(
            draft.text.starts_with(
                "Review of the changes on lease: it needs changes.\n\nRelease it first.\n"
            ),
            "{}",
            draft.text
        );
        assert!(draft.text.contains(&format!("#{note} wrong · pool.rs:2\n")));
        assert_eq!(poll(&core, &folder), Polled::TimedOut);

        let id = core
            .send_round(
                folder_name.clone(),
                local.key.clone(),
                patch.clone(),
                "Release it first.".into(),
                ReviewVerdict::RequestChanges,
            )
            .unwrap();
        let Polled::Round(handed) = poll(&core, &folder) else {
            panic!("no round handed over");
        };
        assert!(handed.starts_with(draft.text.trim_end()), "{handed}");
        assert_eq!(poll(&core, &folder), Polled::TimedOut);

        // The note went in that round, so it's not waiting for the next.
        let kept = core.database().note(note).unwrap().unwrap();
        assert_eq!(
            kept.posted.as_deref(),
            Some(format!("redpen:round/{id}").as_str())
        );
        assert!(!kept.promoted);
        let next = core.round_draft(
            folder_name.clone(),
            local.key.clone(),
            patch.clone(),
            String::new(),
            ReviewVerdict::Comment,
        );
        assert!(matches!(next, Err(FfiError::Other(_))));

        // Another branch checked out since the changes were read gets no round meant for this one.
        git(&folder, &["checkout", "-qb", "other"]);
        let elsewhere = core.send_round(
            folder_name,
            local.key,
            patch,
            String::new(),
            ReviewVerdict::Approve,
        );
        assert!(
            matches!(elsewhere, Err(FfiError::Other(said)) if said.contains("other checked out"))
        );
    }

    #[test]
    fn saying_local_changes_look_good_needs_no_words_and_tells_the_agent_to_stop() {
        let core = scratch_core("rounds-good", "");
        let (folder, patch) = clone(&core);
        let key = core
            .local_changes(folder.display().to_string())
            .unwrap()
            .key;
        core.send_round(
            folder.display().to_string(),
            key,
            patch,
            String::new(),
            ReviewVerdict::Approve,
        )
        .unwrap();
        let Polled::LooksGood(text) = poll(&core, &folder) else {
            panic!("not handed over as looking good");
        };
        assert!(text.starts_with("Review of the changes on lease: it looks good.\n"));
    }
}
