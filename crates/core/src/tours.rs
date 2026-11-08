//! A tour of a pull request's changes, which an Agent makes to walk you through them: stops in a reading order, each on
//! some lines with a few words on what to notice. It's kept so that Red Pen, a different process from the Agent's, can
//! show it, for as long as the changes' head commit is the one it was made on: new commits end it, since its stops may
//! no longer be where it says. The Agent making another for the same changes replaces it.
//!
//! Like a note, a stop keeps the code on its lines, so that after new commits it's found again by its code.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::notes::{Lines, Side, find, lines_of};

/// The most stops a tour has, so it stays a tour and not the whole diff said again.
pub const MOST_STOPS: usize = 20;

/// One place in a tour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    pub path: String,
    /// The lines, or none for a stop on the whole file.
    pub lines: Option<Lines>,
    /// The code on those lines when the tour was made, which finds them again.
    pub code: String,
    pub title: String,
    /// Markdown.
    pub body: String,
}

/// A tour, as kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tour {
    /// Changes with each tour made, so a view can tell a new one from the one it has.
    #[serde(default)]
    pub id: i64,
    pub title: String,
    /// Who made it: the agent's name.
    pub by: String,
    pub at: Timestamp,
    /// The head commit of the changes when it was made, which it's kept for.
    #[serde(default)]
    pub head: String,
    /// Whether you've been shown it, so one you haven't is offered when the changes open.
    #[serde(skip)]
    pub seen: bool,
    pub stops: Vec<Stop>,
}

/// One thing said at a stop of a tour, by you or the Agent, in the thread under it. A thread goes with its tour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub id: i64,
    /// Which stop, from zero.
    pub stop: usize,
    /// "you", or the agent's name.
    pub by: String,
    pub body: String,
    pub at: Timestamp,
}

/// A tour to keep, before it has an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTour {
    pub title: String,
    pub by: String,
    pub head: String,
    pub stops: Vec<Stop>,
}

/// Where `stop` is in `diff` now: the lines it was made on if its code is still there, or wherever its code has moved
/// to, or none if it's on a whole file or its code is gone.
pub fn place(stop: &Stop, diff: &str) -> Option<Lines> {
    let lines = stop.lines?;
    find(
        &stop.code,
        Some(lines),
        lines.side,
        &lines_of(diff, &stop.path, lines.side),
    )
}

impl Stop {
    /// What the stop is called in a list: its file, and its lines if it has any, as the diff numbers them.
    pub fn at(&self) -> String {
        match self.lines {
            Some(Lines { start, end, .. }) if start == end => format!("{}:{start}", self.path),
            Some(Lines { start, end, .. }) => format!("{}:{start}-{end}", self.path),
            None => self.path.clone(),
        }
    }

    /// Whether it's on lines of the new side, which is where a stop on code to read is.
    pub fn is_on_new_side(&self) -> bool {
        self.lines.is_none_or(|lines| lines.side == Side::New)
    }
}

#[cfg(test)]
mod tests {
    use super::{Stop, place};
    use crate::notes::{Lines, Side};

    const DIFF: &str = "diff --git a/src/pool.rs b/src/pool.rs
--- a/src/pool.rs
+++ b/src/pool.rs
@@ -1,2 +1,4 @@
+use tokio::task::JoinSet;
+
 pub struct Pool {
     workers: Vec<Worker>,
";

    fn stop(code: &str, start: u32, end: u32) -> Stop {
        Stop {
            path: "src/pool.rs".into(),
            lines: Some(Lines {
                side: Side::New,
                start,
                end,
            }),
            code: code.into(),
            title: "The pool".into(),
            body: "Start here.".into(),
        }
    }

    #[test]
    fn a_stop_is_found_again_by_its_code_and_named_by_its_lines() {
        let found = place(&stop("pub struct Pool {", 1, 1), DIFF).unwrap();
        assert_eq!((found.start, found.end), (3, 3));
        assert_eq!(place(&stop("fn gone() {}", 1, 1), DIFF), None);
        assert_eq!(stop("x", 3, 4).at(), "src/pool.rs:3-4");
        assert_eq!(stop("x", 3, 3).at(), "src/pool.rs:3");
        let whole = Stop {
            lines: None,
            ..stop("", 0, 0)
        };
        assert_eq!(whole.at(), "src/pool.rs");
        assert_eq!(place(&whole, DIFF), None);
    }
}
