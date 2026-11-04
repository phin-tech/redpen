//! What a pull request was like when you last looked at it, and what's changed on it since.

use serde::{Deserialize, Serialize};

use crate::pull::{Checks, Pull, Verdict};

/// A pull request as it was when you last looked at it: previewed it, or opened it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub head: String,
    pub comments: u32,
    pub checks: Checks,
    /// Each reviewer's verdict.
    pub reviews: Vec<(String, Verdict)>,
    /// False for one Red Pen noted without your looking, which is new to you.
    pub looked: bool,
}

impl Seen {
    pub fn of(pull: &Pull, looked: bool) -> Seen {
        Seen {
            head: pull.head.clone(),
            comments: pull.comments,
            checks: pull.checks,
            reviews: pull
                .reviews
                .iter()
                .map(|review| (review.author.clone(), review.verdict))
                .collect(),
            looked,
        }
    }
}

/// One thing that's happened on a pull request since you last looked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// You haven't looked at it at all.
    New,
    Commits,
    /// How many more comments.
    Comments(u32),
    /// What its checks are now.
    Checks(Checks),
    /// Someone else's review, or a changed verdict.
    Review(String, Verdict),
}

impl Change {
    pub fn describe(&self) -> String {
        match self {
            Change::New => "new".to_string(),
            Change::Commits => "new commits".to_string(),
            Change::Comments(1) => "a new comment".to_string(),
            Change::Comments(count) => format!("{count} new comments"),
            Change::Checks(Checks::Failing) => "checks now failing".to_string(),
            Change::Checks(Checks::Passing) => "checks now passing".to_string(),
            Change::Checks(Checks::Pending) => "checks running".to_string(),
            Change::Checks(Checks::None) => "checks gone".to_string(),
            Change::Review(who, Verdict::Approved) => format!("{who} approved"),
            Change::Review(who, Verdict::ChangesRequested) => format!("{who} requested changes"),
            Change::Review(who, Verdict::Commented) => format!("{who} reviewed"),
        }
    }
}

/// What's changed on `pull` since `seen`. Nothing, if Red Pen has never noted it: it can't tell.
pub fn changes(pull: &Pull, seen: Option<&Seen>) -> Vec<Change> {
    let Some(seen) = seen else {
        return vec![];
    };
    if !seen.looked {
        return vec![Change::New];
    }
    let mut changes = vec![];
    if pull.head != seen.head {
        changes.push(Change::Commits);
    }
    if pull.comments > seen.comments {
        changes.push(Change::Comments(pull.comments - seen.comments));
    }
    // Checks that started running again after new commits say nothing the commits don't.
    let rerun = pull.checks == Checks::Pending && pull.head != seen.head;
    if pull.checks != seen.checks && !rerun {
        changes.push(Change::Checks(pull.checks));
    }
    for review in &pull.reviews {
        let before = seen
            .reviews
            .iter()
            .find(|(who, _)| *who == review.author)
            .map(|(_, verdict)| *verdict);
        let yours = review.author.eq_ignore_ascii_case(&pull.viewer);
        if !yours && before != Some(review.verdict) {
            changes.push(Change::Review(review.author.clone(), review.verdict));
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::{Change, Seen, changes};
    use crate::pull::tests::{at, pull};
    use crate::{Checks, Review, Verdict};

    #[test]
    fn nothing_has_changed_on_a_pull_as_you_left_it() {
        let pull = pull(1);
        assert_eq!(changes(&pull, Some(&Seen::of(&pull, true))), []);
        assert_eq!(changes(&pull, None), [], "never noted, so it can't tell");
        assert_eq!(changes(&pull, Some(&Seen::of(&pull, false))), [Change::New]);
    }

    #[test]
    fn commits_comments_checks_and_reviews_since_are_changes() {
        let before = pull(1);
        let seen = Seen::of(&before, true);
        let mut now = before.clone();
        now.head = "c".to_string();
        now.comments = 2;
        now.checks = Checks::Failing;
        now.reviews = vec![
            Review {
                author: "bo".to_string(),
                verdict: Verdict::Approved,
                at: at("11:00"),
                commit: None,
            },
            Review {
                author: "me".to_string(),
                verdict: Verdict::Commented,
                at: at("11:00"),
                commit: None,
            },
        ];
        let found = changes(&now, Some(&seen));
        assert_eq!(
            found,
            [
                Change::Commits,
                Change::Comments(2),
                Change::Checks(Checks::Failing),
                Change::Review("bo".to_string(), Verdict::Approved),
            ]
        );
        let said: Vec<String> = found.iter().map(Change::describe).collect();
        assert_eq!(
            said,
            [
                "new commits",
                "2 new comments",
                "checks now failing",
                "bo approved"
            ]
        );
    }

    #[test]
    fn checks_rerunning_after_new_commits_are_no_news() {
        let before = pull(1);
        let seen = Seen::of(&before, true);
        let mut now = before;
        now.head = "c".to_string();
        now.checks = Checks::Pending;
        assert_eq!(changes(&now, Some(&seen)), [Change::Commits]);
    }
}
