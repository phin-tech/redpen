//! Notes on a pull request's changes: Findings, which need deciding, your own notes, and House notes, which say what
//! the team knows about some code in any pull request that touches it. Kept in Red Pen; the Forge never sees them.
//! An Agent can read them, add its own and reply.
//!
//! A note keeps the lines it was written on and the code on them. The code is what it's about: when new commits move
//! the lines, it's found again by its code, and when the code is gone, the note says it's out of date rather than
//! pointing at the wrong lines. House notes are found by their code alone, in whichever pull request shows it.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// What a note is, which says its colour: the design's inks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ink {
    /// A Finding: the code is broken or breaks a rule. Red.
    Wrong,
    /// A Finding: it could be better. A lighter red.
    Consider,
    /// A note of your own, or an explanation that asks nothing. Pencil.
    Note,
    /// What the team knows about this code, whichever pull request changes it. Blue.
    House,
}

impl Ink {
    pub const ALL: [Ink; 4] = [Ink::Wrong, Ink::Consider, Ink::Note, Ink::House];

    pub fn key(self) -> &'static str {
        match self {
            Ink::Wrong => "wrong",
            Ink::Consider => "consider",
            Ink::Note => "note",
            Ink::House => "house",
        }
    }

    pub fn from_key(key: &str) -> Option<Ink> {
        Ink::ALL.into_iter().find(|ink| ink.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Ink::Wrong => "Wrong",
            Ink::Consider => "Consider",
            Ink::Note => "Note",
            Ink::House => "House note",
        }
    }
}

/// Which side of a diff lines are on: as they were, or as the pull request makes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Old,
    New,
}

impl Side {
    pub fn key(self) -> &'static str {
        match self {
            Side::Old => "old",
            Side::New => "new",
        }
    }

    pub fn from_key(key: &str) -> Option<Side> {
        match key {
            "old" => Some(Side::Old),
            "new" => Some(Side::New),
            _ => None,
        }
    }
}

/// The lines a note is on, one-based and inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lines {
    pub side: Side,
    pub start: u32,
    pub end: u32,
}

/// A note, as kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: i64,
    /// `owner/name`.
    pub repo: String,
    /// The pull request, by `Pull::key`; none for a House note, which belongs to the repository's code.
    pub pull: Option<String>,
    /// The pull request's head commit when it was written.
    pub head: String,
    pub path: String,
    /// The lines, or none for a note on the whole file.
    pub lines: Option<Lines>,
    /// The code on those lines when it was written, which is what finds them again.
    pub code: String,
    pub ink: Ink,
    pub body: String,
    /// Who wrote it: "you", or the agent's name.
    pub by: String,
    pub at: Timestamp,
    /// The note this answers, which it's shown under.
    pub reply_to: Option<i64>,
    /// When it was resolved or dismissed, after which it's shown faded.
    pub resolved: Option<Timestamp>,
    /// Waiting to go in your next review on the Forge.
    pub promoted: bool,
    /// The review on the Forge it went in, once it has.
    pub posted: Option<String>,
    /// The code to put in place of the lines it's on, for a note that suggests a change. Empty suggests removing them.
    pub suggestion: Option<String>,
    /// The Forge's number for the review comment this is a draft answer to, which goes there once you post it.
    pub answers: Option<u64>,
    /// Whether its words have been changed since it was written, as you may an agent's before promoting it.
    pub edited: bool,
}

/// A note to keep, before it has an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNote {
    pub repo: String,
    pub pull: Option<String>,
    pub head: String,
    pub path: String,
    pub lines: Option<Lines>,
    pub code: String,
    pub ink: Ink,
    pub body: String,
    pub by: String,
    pub reply_to: Option<i64>,
    pub suggestion: Option<String>,
    pub answers: Option<u64>,
}

/// The side and code of a review comment's line, from what [`crate::CommentKind::Inline`] keeps of it.
pub fn commented(code: &str) -> (Side, &str) {
    match code.split_at(code.len().min(1)) {
        ("-", text) => (Side::Old, text),
        ("+" | " ", text) => (Side::New, text),
        _ => (Side::New, code),
    }
}

/// A review to post on the Forge, as you: what it says, its verdict, and comments on lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub body: String,
    pub verdict: crate::Verdict,
    pub comments: Vec<LineComment>,
}

/// An answer to a review comment on the Forge, posted on its own rather than in a review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The Forge's number for the comment answered.
    pub comment: u64,
    pub path: String,
    /// Where the comment is, for a Forge that can only take a new comment on the same line.
    pub lines: Option<Lines>,
    pub body: String,
}

/// The answer `note` is, if it's a draft answer to a comment on the Forge.
pub fn answer(note: &Note) -> Option<Answer> {
    Some(Answer {
        comment: note.answers?,
        path: note.path.clone(),
        lines: note.lines,
        body: forge_body(note, true),
    })
}

/// A comment in a [`Review`], on `lines` of `path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineComment {
    pub path: String,
    pub lines: Lines,
    pub body: String,
}

/// The review promoted notes make: each placed on its lines as a comment, and those that aren't on lines the diff
/// shows, on a whole file or whose code has gone, said in the review's own words after `summary`, since the Forge only
/// takes comments on lines it shows.
pub fn review(summary: &str, verdict: crate::Verdict, notes: &[(Note, Option<Lines>)]) -> Review {
    let mut body = summary.trim().to_string();
    let mut comments = vec![];
    for (note, lines) in notes {
        match lines {
            Some(lines) => comments.push(LineComment {
                path: note.path.clone(),
                lines: *lines,
                // The Forge only turns a suggestion into a change on the lines as the pull request makes them.
                body: forge_body(note, lines.side == Side::New),
            }),
            None => {
                if !body.is_empty() {
                    body.push_str("\n\n");
                }
                body.push_str(&format!(
                    "**{}**: {}",
                    note.path,
                    forge_body(note, false).trim()
                ));
            }
        }
    }
    Review {
        body,
        verdict,
        comments,
    }
}

/// A fence of backticks longer than any run in `text`, so that code containing a fence stays inside its block.
fn fence(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    "`".repeat(longest.max(2) + 1)
}

/// What `note` says on the Forge: its words, and any suggested change as a block the Forge offers to commit when
/// `suggestible`, or else as plain code, since a suggestion on lines it can't change would be a block it can't apply.
fn forge_body(note: &Note, suggestible: bool) -> String {
    let Some(code) = &note.suggestion else {
        return note.body.clone();
    };
    let language = if suggestible { "suggestion" } else { "" };
    let code = code.trim_end_matches('\n');
    let fence = fence(code);
    let block = format!("{fence}{language}\n{code}\n{fence}");
    match note.body.trim() {
        "" => block,
        said => format!("{said}\n\n{block}"),
    }
}

/// What `note` shows in Red Pen: its words, then the change it suggests as a diff of its lines, which is the code the
/// note was written on, going, and the suggestion, coming.
pub fn shown(note: &Note) -> String {
    let Some(code) = &note.suggestion else {
        return note.body.clone();
    };
    let mut diff = String::new();
    for line in note.code.lines() {
        diff.push_str(&format!("-{line}\n"));
    }
    for line in code.lines() {
        diff.push_str(&format!("+{line}\n"));
    }
    let fence = fence(&diff);
    let block = format!("{fence}diff\n{diff}{fence}");
    match note.body.trim() {
        "" => block,
        said => format!("{said}\n\n{block}"),
    }
}

/// A link to note `id`, for an Agent to put in what it says: clicking it in the Agent panel shows the note in the diff.
pub fn link(id: i64) -> String {
    format!("redpen:note/{id}")
}

/// The note a [`link`] is to.
pub fn linked(url: &str) -> Option<i64> {
    url.strip_prefix("redpen:note/")?.parse().ok()
}

/// Lines of a file in a pull request's diff, which a [`lines_link`] names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinesLink {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    pub path: String,
    /// The lines, or none for the whole file.
    pub lines: Option<Lines>,
}

/// A link to lines of `path` in pull request `repo`#`number`'s diff, for an Agent to put in what it says: clicking it
/// in the Agent panel shows them. `redpen:diff/owner/name/123/src/pool.rs:11-14`, with `@old` after the lines for
/// ones the pull request takes away, and no lines for the file.
pub fn lines_link(repo: &str, number: u64, path: &str, lines: Option<Lines>) -> String {
    let at = match lines {
        Some(lines) if lines.start == lines.end => format!(":{}", lines.start),
        Some(lines) => format!(":{}-{}", lines.start, lines.end),
        None => String::new(),
    };
    let old = if lines.is_some_and(|lines| lines.side == Side::Old) {
        "@old"
    } else {
        ""
    };
    format!("redpen:diff/{repo}/{number}/{path}{at}{old}")
}

/// What a [`lines_link`] is to.
pub fn lines_linked(url: &str) -> Option<LinesLink> {
    let rest = url.strip_prefix("redpen:diff/")?;
    let mut parts = rest.splitn(4, '/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let number = parts.next()?.parse().ok()?;
    let tail = parts.next()?;
    let (tail, side) = match tail.strip_suffix("@old") {
        Some(tail) => (tail, Side::Old),
        None => (tail, Side::New),
    };
    // `path:11` or `path:11-14`; a colon after anything else is part of the path.
    let numbers = |text: &str| -> Option<(u32, u32)> {
        match text.split_once('-') {
            Some((start, end)) => Some((start.parse().ok()?, end.parse().ok()?)),
            None => text.parse().ok().map(|line| (line, line)),
        }
    };
    let (path, lines) = match tail
        .rsplit_once(':')
        .and_then(|(path, at)| Some((path, numbers(at)?)))
    {
        Some((path, (start, end))) => (
            path,
            Some(Lines {
                side,
                start: start.min(end),
                end: start.max(end),
            }),
        ),
        None => (tail, None),
    };
    (!path.is_empty()).then(|| LinesLink {
        repo: format!("{owner}/{name}"),
        number,
        path: path.to_string(),
        lines,
    })
}

/// One file's lines on one side of a unified diff, by number, as far as the diff shows them.
pub fn lines_of(diff: &str, path: &str, side: Side) -> Vec<(u32, String)> {
    let mut lines = vec![];
    let mut inside = false;
    let (mut old, mut new) = (0u32, 0u32);
    for line in diff.lines() {
        if let Some(header) = line.strip_prefix("diff --git ") {
            inside = header.rsplit_once(" b/").is_some_and(|(_, b)| b == path)
                || header
                    .split_once(" b/")
                    .is_some_and(|(a, _)| a.trim_start_matches("a/") == path);
            continue;
        }
        if !inside {
            continue;
        }
        if let Some(hunk) = line.strip_prefix("@@ ") {
            // `@@ -old,count +new,count @@`.
            let mut numbers = hunk.split(' ').take(2).map(|part| {
                part[1..]
                    .split(',')
                    .next()
                    .and_then(|start| start.parse::<u32>().ok())
                    .unwrap_or(1)
            });
            old = numbers.next().unwrap_or(1);
            new = numbers.next().unwrap_or(1);
            continue;
        }
        if line.starts_with("--- ") || line.starts_with("+++ ") || line.starts_with('\\') {
            continue;
        }
        let (mark, text) = line.split_at(line.len().min(1));
        match (mark, side) {
            (" ", Side::Old) => lines.push((old, text.to_string())),
            (" ", Side::New) => lines.push((new, text.to_string())),
            ("-", Side::Old) => lines.push((old, text.to_string())),
            ("+", Side::New) => lines.push((new, text.to_string())),
            _ => {}
        }
        match mark {
            " " => {
                old += 1;
                new += 1;
            }
            "-" => old += 1,
            "+" => new += 1,
            _ => {}
        }
    }
    lines
}

/// The code on `count` rows of a unified diff as it's drawn, from line `start` of `path` on `side`, running on past
/// the file's end into the files after it. A file's or a hunk's heading is a row with no code. For seeing what's under
/// something laid over the diff from those lines down.
pub fn rows_from(diff: &str, path: &str, side: Side, start: u32, count: usize) -> Vec<String> {
    let mut rows: Vec<String> = vec![];
    let mut inside = false;
    let mut found = false;
    let (mut old, mut new) = (0u32, 0u32);
    for line in diff.lines() {
        if rows.len() >= count {
            break;
        }
        if let Some(header) = line.strip_prefix("diff --git ") {
            inside = header.rsplit_once(" b/").is_some_and(|(_, b)| b == path)
                || header
                    .split_once(" b/")
                    .is_some_and(|(a, _)| a.trim_start_matches("a/") == path);
            if found {
                rows.push(String::new());
            }
            continue;
        }
        if let Some(hunk) = line.strip_prefix("@@ ") {
            let mut numbers = hunk.split(' ').take(2).map(|part| {
                part[1..]
                    .split(',')
                    .next()
                    .and_then(|start| start.parse::<u32>().ok())
                    .unwrap_or(1)
            });
            old = numbers.next().unwrap_or(1);
            new = numbers.next().unwrap_or(1);
            if found {
                rows.push(String::new());
            }
            continue;
        }
        let (mark, text) = line.split_at(line.len().min(1));
        if !matches!(mark, " " | "-" | "+") || line.starts_with("--- ") || line.starts_with("+++ ")
        {
            continue;
        }
        let number = match (mark, side) {
            (" " | "-", Side::Old) => Some(old),
            (" " | "+", Side::New) => Some(new),
            _ => None,
        };
        found = found || (inside && number == Some(start));
        if found {
            rows.push(text.to_string());
        }
        match mark {
            " " => {
                old += 1;
                new += 1;
            }
            "-" => old += 1,
            _ => new += 1,
        }
    }
    rows
}

/// The code on `start..=end` of `lines`, a line each, as a note keeps it.
pub fn code_at(lines: &[(u32, String)], start: u32, end: u32) -> String {
    lines
        .iter()
        .filter(|(number, _)| (start..=end).contains(number))
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where `note` is in `lines` now: the lines it was written on if its code is still there, or else wherever its code
/// has moved to, or none if its code is gone. Whitespace at either end of a line doesn't count, so reindenting doesn't
/// lose a note.
pub fn place(note: &Note, lines: &[(u32, String)]) -> Option<Lines> {
    let side = note.lines.map_or(Side::New, |lines| lines.side);
    find(&note.code, note.lines, side, lines)
}

/// Where `code` is in `lines`, nearest to where it was, `near`; `near` itself if there's no code to look for.
pub fn find(code: &str, near: Option<Lines>, side: Side, lines: &[(u32, String)]) -> Option<Lines> {
    let wanted: Vec<&str> = code.lines().map(str::trim).collect();
    if wanted.iter().all(|line| line.is_empty()) {
        return near;
    }
    let matches_at = |index: usize| {
        wanted.iter().enumerate().all(|(offset, want)| {
            lines
                .get(index + offset)
                .is_some_and(|(_, text)| text.trim() == *want)
        })
    };
    let found: Vec<usize> = (0..lines.len())
        .filter(|index| matches_at(*index))
        .collect();
    // Where it was, if it's still there; else the nearest place it's moved to.
    let was = near.map_or(0, |lines| lines.start);
    let index = found
        .iter()
        .min_by_key(|index| lines[**index].0.abs_diff(was))?;
    let start = lines[*index].0;
    let end = lines[*index + wanted.len() - 1].0;
    Some(Lines { side, start, end })
}

#[cfg(test)]
mod tests {
    use super::{
        Ink, Lines, Note, Side, answer, code_at, commented, find, forge_body, lines_link,
        lines_linked, lines_of, link, linked, place, review, rows_from, shown,
    };

    const DIFF: &str = "diff --git a/src/pool.rs b/src/pool.rs
index 1..2 100644
--- a/src/pool.rs
+++ b/src/pool.rs
@@ -1,4 +1,5 @@
-use std::thread;
+use tokio::task::JoinSet;
+
 pub struct Pool {
     workers: Vec<Worker>,
 }
diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1 +1,2 @@
 # Pool
+More.
";

    #[test]
    fn the_rows_under_some_lines_run_on_into_the_next_file() {
        assert_eq!(
            rows_from(DIFF, "src/pool.rs", Side::New, 4, 5),
            ["    workers: Vec<Worker>,", "}", "", "", "# Pool"]
        );
        assert_eq!(
            rows_from(DIFF, "src/pool.rs", Side::Old, 1, 2),
            ["use std::thread;", "use tokio::task::JoinSet;"]
        );
    }

    fn note(code: &str, start: u32, end: u32) -> Note {
        Note {
            id: 1,
            repo: "acme/pool".into(),
            pull: Some("k".into()),
            head: "h".into(),
            path: "src/pool.rs".into(),
            lines: Some(Lines {
                side: Side::New,
                start,
                end,
            }),
            code: code.into(),
            ink: Ink::Wrong,
            body: "b".into(),
            by: "you".into(),
            at: "2026-11-06T09:00:00Z".parse().unwrap(),
            reply_to: None,
            resolved: None,
            promoted: false,
            posted: None,
            suggestion: None,
            answers: None,
            edited: false,
        }
    }

    #[test]
    fn a_files_lines_are_read_from_either_side_of_its_diff() {
        let new = lines_of(DIFF, "src/pool.rs", Side::New);
        assert_eq!(
            new.iter()
                .map(|(n, t)| format!("{n} {t}"))
                .collect::<Vec<_>>(),
            [
                "1 use tokio::task::JoinSet;",
                "2 ",
                "3 pub struct Pool {",
                "4     workers: Vec<Worker>,",
                "5 }"
            ]
        );
        let old = lines_of(DIFF, "src/pool.rs", Side::Old);
        assert_eq!(old[0], (1, "use std::thread;".to_string()));
        assert_eq!(old[1], (2, "pub struct Pool {".to_string()));
        assert_eq!(lines_of(DIFF, "README.md", Side::New).len(), 2);
        assert_eq!(
            code_at(&new, 3, 4),
            "pub struct Pool {\n    workers: Vec<Worker>,"
        );
    }

    #[test]
    fn a_note_stays_on_its_lines_follows_its_code_and_is_lost_when_its_code_goes() {
        let new = lines_of(DIFF, "src/pool.rs", Side::New);
        let here = Lines {
            side: Side::New,
            start: 3,
            end: 4,
        };
        assert_eq!(
            place(
                &note("pub struct Pool {\n    workers: Vec<Worker>,", 3, 4),
                &new
            ),
            Some(here)
        );
        // Written two lines higher, before a commit added two lines above it, and reindented since.
        assert_eq!(
            place(
                &note("  pub struct Pool {\n workers: Vec<Worker>,", 1, 2),
                &new
            ),
            Some(here)
        );
        assert_eq!(place(&note("fn gone() {}", 3, 3), &new), None);
    }

    #[test]
    fn a_link_to_lines_of_a_diff_is_read_back_as_where_they_are() {
        let on = |side, start, end| Some(Lines { side, start, end });
        let link = lines_link("acme/api", 123, "src/pool.rs", on(Side::New, 11, 14));
        assert_eq!(link, "redpen:diff/acme/api/123/src/pool.rs:11-14");
        let read = lines_linked(&link).unwrap();
        assert_eq!(
            (
                read.repo.as_str(),
                read.number,
                read.path.as_str(),
                read.lines
            ),
            ("acme/api", 123, "src/pool.rs", on(Side::New, 11, 14))
        );
        // One line, removed ones, a whole file, and a path with a colon in it.
        assert_eq!(
            lines_link("a/b", 1, "x.rs", on(Side::Old, 5, 5)),
            "redpen:diff/a/b/1/x.rs:5@old"
        );
        assert_eq!(
            lines_linked("redpen:diff/a/b/1/x.rs:5@old").unwrap().lines,
            on(Side::Old, 5, 5)
        );
        assert_eq!(
            lines_linked("redpen:diff/a/b/1/docs/pool.md")
                .unwrap()
                .lines,
            None
        );
        let odd = lines_linked("redpen:diff/a/b/1/dir/a:b.txt:3").unwrap();
        assert_eq!(
            (odd.path.as_str(), odd.lines),
            ("dir/a:b.txt", on(Side::New, 3, 3))
        );
        // Backwards ranges are put right; what isn't a link to lines is nothing.
        assert_eq!(
            lines_linked("redpen:diff/a/b/1/x.rs:9-4").unwrap().lines,
            on(Side::New, 4, 9)
        );
        assert_eq!(lines_linked("redpen:diff/a/b/one/x.rs:1"), None);
        assert_eq!(lines_linked("redpen:note/12"), None);
        assert_eq!(lines_linked("https://example.com/diff/a/b/1/x.rs"), None);
    }

    #[test]
    fn a_link_to_a_note_is_read_back_as_its_id() {
        assert_eq!(link(12), "redpen:note/12");
        assert_eq!(linked(&link(12)), Some(12));
        assert_eq!(linked("redpen:settings"), None);
        assert_eq!(linked("https://example.com/note/12"), None);
    }

    #[test]
    fn a_review_comment_is_found_by_its_line_of_the_diff_on_its_side() {
        let new = lines_of(DIFF, "src/pool.rs", Side::New);
        let (side, code) = commented("+use tokio::task::JoinSet;");
        assert_eq!(side, Side::New);
        // The Forge said line 9, before a commit moved it up.
        let near = Some(Lines {
            side,
            start: 9,
            end: 9,
        });
        assert_eq!(
            find(code, near, side, &new),
            Some(Lines {
                side,
                start: 1,
                end: 1
            })
        );
        assert_eq!(
            commented("-use std::thread;"),
            (Side::Old, "use std::thread;")
        );
        // With no code kept, the line the Forge said.
        assert_eq!(find("", near, side, &new), near);
    }

    #[test]
    fn a_suggestion_goes_to_the_forge_as_a_block_it_can_commit_and_to_you_as_a_diff() {
        let on = Lines {
            side: Side::New,
            start: 3,
            end: 4,
        };
        let mut suggesting = note("pub struct Pool {\n    workers: Vec<Worker>,", 3, 4);
        suggesting.body = "Hold the workers in an Arc.".into();
        suggesting.suggestion = Some("pub struct Pool {\n    workers: Arc<[Worker]>,".into());
        let made = review(
            "",
            crate::Verdict::Commented,
            &[(suggesting.clone(), Some(on))],
        );
        insta::assert_snapshot!(made.comments[0].body, @"
        Hold the workers in an Arc.

        ```suggestion
        pub struct Pool {
            workers: Arc<[Worker]>,
        ```
        ");
        insta::assert_snapshot!(shown(&suggesting), @"
        Hold the workers in an Arc.

        ```diff
        -pub struct Pool {
        -    workers: Vec<Worker>,
        +pub struct Pool {
        +    workers: Arc<[Worker]>,
        ```
        ");
        // Whose lines the diff no longer shows, or that are removed ones, it can't apply, so it's only code.
        let old = Lines {
            side: Side::Old,
            ..on
        };
        let made = review(
            "",
            crate::Verdict::Commented,
            &[(suggesting.clone(), Some(old)), (suggesting, None)],
        );
        assert!(!made.comments[0].body.contains("```suggestion"));
        assert!(made.comments[0].body.contains("```\npub struct Pool"));
        assert!(!made.body.contains("```suggestion"));
    }

    #[test]
    fn an_answer_to_a_forge_comment_says_where_it_goes_and_carries_any_suggestion() {
        let mut drafting = note("let n = size * 4;", 17, 17);
        drafting.body = "Sized for a burst.".into();
        assert_eq!(answer(&drafting), None);
        drafting.answers = Some(901);
        drafting.suggestion = Some("let n = size;".into());
        let said = answer(&drafting).unwrap();
        assert_eq!(said.comment, 901);
        assert_eq!(said.path, "src/pool.rs");
        assert_eq!(said.lines.map(|lines| lines.start), Some(17));
        insta::assert_snapshot!(said.body, @"
        Sized for a burst.

        ```suggestion
        let n = size;
        ```
        ");
    }

    #[test]
    fn a_suggestion_holding_a_fence_gets_a_longer_one_and_an_empty_one_removes_the_lines() {
        let mut suggesting = note("x", 1, 1);
        suggesting.body = String::new();
        suggesting.suggestion = Some("```\nnested\n```".into());
        assert_eq!(
            forge_body(&suggesting, true),
            "````suggestion\n```\nnested\n```\n````"
        );
        suggesting.suggestion = Some(String::new());
        assert_eq!(forge_body(&suggesting, true), "```suggestion\n\n```");
    }

    #[test]
    fn promoted_notes_on_lines_become_comments_and_the_rest_join_the_summary() {
        let on = Lines {
            side: Side::New,
            start: 3,
            end: 4,
        };
        let made = review(
            "Two things before this merges.",
            crate::Verdict::ChangesRequested,
            &[
                (note("pub struct Pool {", 3, 4), Some(on)),
                (note("fn gone() {}", 9, 9), None),
            ],
        );
        assert_eq!(made.comments.len(), 1);
        assert_eq!(made.comments[0].lines, on);
        assert_eq!(
            made.body,
            "Two things before this merges.\n\n**src/pool.rs**: b"
        );
    }
}
