//! Rounds of feedback on Local Changes: what you send the agent writing them, at once, when you've finished looking.
//! Each says how the changes stand, what to do first, and the notes promoted into it, written out when it's sent as
//! the agent will read it, so `redpen poll` needs nothing else to hand it over. A round is handed over once.

use jiff::Timestamp;

use crate::Verdict;
use crate::notes::{Lines, Note};

/// A round sent on the Local Changes its `key` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    pub id: i64,
    pub key: String,
    pub verdict: Verdict,
    /// What the agent is given.
    pub text: String,
    pub at: Timestamp,
    /// When `redpen poll` handed it over, if it has.
    pub taken: Option<Timestamp>,
}

/// How a verdict is kept and said to the agent.
pub fn verdict_key(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Approved => "approved",
        Verdict::ChangesRequested => "changes",
        Verdict::Commented => "commented",
    }
}

pub fn verdict_from_key(key: &str) -> Verdict {
    match key {
        "approved" => Verdict::Approved,
        "changes" => Verdict::ChangesRequested,
        _ => Verdict::Commented,
    }
}

/// The round as the agent reads it: the verdict, `summary`, and each note in `notes` with its id, where it is now
/// (none if on a whole file or its code has gone), the code it's on and what it says.
pub fn text(
    branch: &str,
    summary: &str,
    verdict: Verdict,
    notes: &[(Note, Option<Lines>)],
) -> String {
    let said = match verdict {
        Verdict::Approved => "looks good",
        Verdict::ChangesRequested => "needs changes",
        Verdict::Commented => "has comments",
    };
    let mut text = format!("Review of the changes on {branch}: it {said}.\n");
    if !summary.trim().is_empty() {
        text.push_str(&format!("\n{}\n", summary.trim()));
    }
    for (note, lines) in notes {
        let at = match lines {
            Some(lines) if lines.start == lines.end => format!("{}:{}", note.path, lines.start),
            Some(lines) => format!("{}:{}-{}", note.path, lines.start, lines.end),
            None if note.lines.is_some() => format!("{} (its code has changed since)", note.path),
            None => format!("{} (the whole file)", note.path),
        };
        text.push_str(&format!("\n#{} {} · {at}\n", note.id, note.ink.key()));
        if !note.code.trim().is_empty() {
            text.push_str(&format!("```\n{}\n```\n", note.code.trim_end()));
        }
        text.push_str(&format!("{}\n", crate::notes::shown(note).trim()));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::text;
    use crate::Verdict;
    use crate::notes::{Ink, Lines, Note, Side};

    fn note(id: i64, ink: Ink, lines: Option<Lines>, code: &str, body: &str) -> Note {
        Note {
            id,
            repo: "phin-tech/pool".into(),
            pull: Some("local:/src/pool#lease".into()),
            head: "h".into(),
            path: "src/pool.rs".into(),
            lines,
            code: code.into(),
            ink,
            body: body.into(),
            by: "you".into(),
            at: Default::default(),
            reply_to: None,
            resolved: None,
            promoted: true,
            posted: None,
            suggestion: None,
            answers: None,
            edited: false,
        }
    }

    #[test]
    fn a_round_says_the_verdict_the_summary_and_each_note_where_it_is_now() {
        let on = Lines {
            side: Side::New,
            start: 5,
            end: 6,
        };
        let notes = [
            (
                note(
                    12,
                    Ink::Wrong,
                    Some(on),
                    "let lease = queue.lease(30).await?;\njob.run().await?;",
                    "The lease is never released when the job fails.",
                ),
                Some(on),
            ),
            (note(13, Ink::Consider, None, "", "Split this file."), None),
            (
                note(14, Ink::Note, Some(on), "gone();", "Why was this here?"),
                None,
            ),
        ];
        insta::assert_snapshot!(text("lease", "Release the lease first.", Verdict::ChangesRequested, &notes), @r"
        Review of the changes on lease: it needs changes.

        Release the lease first.

        #12 wrong · src/pool.rs:5-6
        ```
        let lease = queue.lease(30).await?;
        job.run().await?;
        ```
        The lease is never released when the job fails.

        #13 consider · src/pool.rs (the whole file)
        Split this file.

        #14 note · src/pool.rs (its code has changed since)
        ```
        gone();
        ```
        Why was this here?
        ");
        assert_eq!(
            text("lease", "", Verdict::Approved, &[]),
            "Review of the changes on lease: it looks good.\n"
        );
    }
}
