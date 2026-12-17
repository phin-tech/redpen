//! What's done to a pull request on its Forge beyond reviewing its lines: commenting, approving or asking for changes,
//! merging now or when it's ready, bringing it up to date, closing and reopening it, drafts, reviewers and labels, as
//! the GPUI app's `pull_actions.rs` offers them. Each is a write as you on the Forge, so none is made in a test: what's
//! tested is how a [`ForgeAction`] becomes what's asked of the Forge, and the calls that stop before asking.
//!
//! The words typed in a dialog (reviewers, labels) are read here rather than in Swift, so they're read as the GPUI app
//! reads them and tested with the rest.

use redpen_core::notes::Review;
use redpen_core::pull::Pull;
use redpen_core::{Checks, Verdict};
use redpen_forges::{Action, Check, MergeMethod};

use crate::{Core, FfiError};

/// How a pull request is merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MergeWay {
    Squash,
    Merge,
    Rebase,
}

impl From<MergeWay> for MergeMethod {
    fn from(way: MergeWay) -> Self {
        match way {
            MergeWay::Squash => MergeMethod::Squash,
            MergeWay::Merge => MergeMethod::Merge,
            MergeWay::Rebase => MergeMethod::Rebase,
        }
    }
}

/// Something to do to a pull request, with what its dialog asked for, as typed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ForgeAction {
    Comment {
        body: String,
    },
    /// With a word, or none.
    Approve {
        body: String,
    },
    RequestChanges {
        body: String,
    },
    Merge {
        way: MergeWay,
    },
    /// Merged by the Forge once its checks pass and it has the approvals it needs.
    MergeWhenReady {
        way: MergeWay,
    },
    UpdateBranch,
    /// Closed, with a note to the author first if there's one.
    Close {
        note: String,
    },
    Reopen,
    ReadyForReview,
    ConvertToDraft,
    /// Logins, and teams as `org/team`, with spaces or commas between.
    RequestReviewers {
        typed: String,
    },
    /// Labels with commas between, added to those it has.
    AddLabels {
        typed: String,
    },
    /// Labels with commas between, taken off it.
    RemoveLabels {
        typed: String,
    },
}

/// What a [`ForgeAction`] asks of the Forge: one of its actions, or a review with no lines.
#[derive(Debug, PartialEq)]
enum Planned {
    Act(Action),
    Review(Review),
}

/// Why an action that needs words can't go without them, said before anything is looked up or asked.
fn missing(action: &ForgeAction) -> Option<&'static str> {
    let empty = |text: &str| text.trim().is_empty();
    match action {
        ForgeAction::Comment { body } if empty(body) => Some("Write the comment first."),
        ForgeAction::RequestChanges { body } if empty(body) => {
            Some("Say what should change first.")
        }
        ForgeAction::RequestReviewers { typed } if words(typed).is_empty() => {
            Some("Name someone to ask for a review.")
        }
        ForgeAction::AddLabels { typed } | ForgeAction::RemoveLabels { typed }
            if labels(typed).is_empty() =>
        {
            Some("Name a label.")
        }
        _ => None,
    }
}

/// What `action` asks of the Forge, for a pull request with the labels `has`.
fn planned(action: ForgeAction, has: &[String]) -> Planned {
    let review = |body: String, verdict| {
        Planned::Review(Review {
            body,
            verdict,
            comments: vec![],
        })
    };
    match action {
        ForgeAction::Comment { body } => Planned::Act(Action::Comment(body)),
        ForgeAction::Approve { body } => review(body, Verdict::Approved),
        ForgeAction::RequestChanges { body } => review(body, Verdict::ChangesRequested),
        ForgeAction::Merge { way } => Planned::Act(Action::Merge(way.into())),
        ForgeAction::MergeWhenReady { way } => Planned::Act(Action::AutoMerge(way.into())),
        ForgeAction::UpdateBranch => Planned::Act(Action::UpdateBranch),
        ForgeAction::Close { note } => Planned::Act(Action::Close {
            note: (!note.trim().is_empty()).then_some(note),
        }),
        ForgeAction::Reopen => Planned::Act(Action::Reopen),
        ForgeAction::ReadyForReview => Planned::Act(Action::ReadyForReview),
        ForgeAction::ConvertToDraft => Planned::Act(Action::BackToDraft),
        ForgeAction::RequestReviewers { typed } => {
            Planned::Act(Action::RequestReviewers(words(&typed)))
        }
        ForgeAction::AddLabels { typed } => {
            Planned::Act(Action::SetLabels(relabelled(has, &labels(&typed), true)))
        }
        ForgeAction::RemoveLabels { typed } => {
            Planned::Act(Action::SetLabels(relabelled(has, &labels(&typed), false)))
        }
    }
}

/// What was done to `name`, said once it's done.
fn done(name: &str, planned: &Planned) -> String {
    match planned {
        Planned::Act(action) => format!("{name} {}.", action.done()),
        Planned::Review(review) if review.verdict == Verdict::Approved => {
            format!("{name} approved.")
        }
        Planned::Review(_) => format!("Changes asked for on {name}."),
    }
}

/// The logins and teams typed, with spaces or commas between, an `@` before one left off.
fn words(typed: &str) -> Vec<String> {
    typed
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(|word| word.trim_start_matches('@').to_string())
        .filter(|word| !word.is_empty())
        .collect()
}

/// The labels typed, with commas between, since a label may have spaces in it.
fn labels(typed: &str) -> Vec<String> {
    typed
        .split(',')
        .map(|label| label.trim().to_string())
        .filter(|label| !label.is_empty())
        .collect()
}

/// The labels a pull request with `has` ends with, `typed` added or taken off, in any case.
fn relabelled(has: &[String], typed: &[String], adding: bool) -> Vec<String> {
    let typed_has = |label: &String| typed.iter().any(|typed| typed.eq_ignore_ascii_case(label));
    if adding {
        let mut labels = has.to_vec();
        for label in typed {
            if !labels.iter().any(|had| had.eq_ignore_ascii_case(label)) {
                labels.push(label.clone());
            }
        }
        labels
    } else {
        has.iter()
            .filter(|label| !typed_has(label))
            .cloned()
            .collect()
    }
}

fn failed(error: &anyhow::Error) -> FfiError {
    FfiError::Other(format!("{error:#}"))
}

impl Core {
    /// Keeps `fresh`, the pull request `key` as its Forge has it now, or with none lets it go, as it's merged or
    /// closed. It stays picked or followed as it was, since the Forge's answer for one pull request can't say.
    pub(crate) fn keep_refreshed(
        &self,
        key: &str,
        old: &Pull,
        fresh: Option<Pull>,
    ) -> Result<String, FfiError> {
        let database = self.database();
        let name = format!("{}#{}", old.repo, old.number);
        match fresh {
            Some(mut fresh) => {
                fresh.picked = old.picked;
                fresh.followed = old.followed;
                database.cache_pull(&fresh)?;
                Ok(format!("Refreshed {name}."))
            }
            None => {
                // The database keeps an Account's pull requests as a whole, so the rest are kept again without it.
                let rest: Vec<Pull> = database
                    .cached_pulls()?
                    .into_iter()
                    .filter(|pull| pull.account == old.account && pull.key() != key)
                    .collect();
                database.cache_pulls(old.account, &rest)?;
                Ok(format!(
                    "{name} is merged or closed, so it's left the lists."
                ))
            }
        }
    }
}

#[uniffi::export]
impl Core {
    /// Does `action` to the pull request `key` names, on its Forge, as you. Says what was done.
    pub fn act(&self, key: String, action: ForgeAction) -> Result<String, FfiError> {
        self.refuse_made_up()?;
        if let Some(why) = missing(&action) {
            return Err(FfiError::Other(why.into()));
        }
        let (pull, account) = self.pull_and_account(&key)?;
        let has: Vec<String> = pull.labels.iter().map(|label| label.name.clone()).collect();
        let planned = planned(action, &has);
        // The database isn't held while the Forge is asked.
        match &planned {
            Planned::Act(action) => redpen_forges::act(&account, &pull, action),
            Planned::Review(review) => {
                redpen_forges::post_review(&account, &pull, review).map(|_| ())
            }
        }
        .map_err(|error| failed(&error))?;
        Ok(done(&format!("{}#{}", pull.repo, pull.number), &planned))
    }

    /// Asks the Forge for the pull request `key` names as it is now and keeps it, or lets it go once it's merged or
    /// closed. Says which.
    pub fn refresh_pull(&self, key: String) -> Result<String, FfiError> {
        self.refuse_made_up()?;
        let (pull, account) = self.pull_and_account(&key)?;
        // A picked one stays listed once it's closed or merged, with its state (`picks.rs`).
        if pull.picked {
            return self.refresh_pick(&key, &pull, &account);
        }
        let fresh = redpen_forges::fetch_pick(&account, &pull.repo, pull.number)
            .map_err(|error| failed(&error))?;
        self.keep_refreshed(&key, &pull, fresh)
    }

    /// The log of the check `name` on the pull request `key` names, the GitHub Actions job `job`: its errors and its
    /// end. A check with no job has no log to give, which the error says.
    pub fn check_log(
        &self,
        key: String,
        name: String,
        job: Option<u64>,
    ) -> Result<String, FfiError> {
        self.refuse_made_up()?;
        let (pull, account) = self.pull_and_account(&key)?;
        let check = Check {
            name,
            state: Checks::None,
            said: String::new(),
            url: None,
            output: String::new(),
            job,
        };
        let log =
            redpen_forges::check_log(&account, &pull, &check).map_err(|error| failed(&error))?;
        Ok(redpen_forges::trimmed_log(&log))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::Timestamp;
    use redpen_core::pull::Label;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(ToString::to_string).collect()
    }

    /// A Core with an Account, whose id the pull requests from `pull` are under.
    fn core_with_account() -> Core {
        let core = Core::in_memory();
        let id = core
            .database()
            .add_account(
                redpen_core::pull::Forge::GitHub,
                "github.com",
                "me",
                redpen_core::pull::TokenSource::Gh,
            )
            .unwrap();
        assert_eq!(id, 1);
        core
    }

    fn pull(number: u64) -> Pull {
        let at: Timestamp = "2026-11-04T09:00:00Z".parse().unwrap();
        Pull {
            account: 1,
            viewer: "me".into(),
            repo: "o/r".into(),
            number,
            title: format!("Pull {number}"),
            body: String::new(),
            branch: "b".into(),
            base: "main".into(),
            url: format!("https://github.com/o/r/pull/{number}"),
            author: "ana".into(),
            draft: false,
            opened: at,
            activity: at,
            head: "h".into(),
            last_commit_at: Some(at),
            last_reply: None,
            requested: vec![],
            reviews: vec![],
            checks: Checks::Passing,
            conflicts: false,
            followed: false,
            picked: false,
            labels: vec![Label::new("bug", "ff0000")],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
            merge: redpen_core::Merge::Unknown,
        }
    }

    #[test]
    fn approving_and_asking_for_changes_post_a_review_with_no_lines() {
        assert_eq!(
            planned(ForgeAction::Approve { body: "".into() }, &[]),
            Planned::Review(Review {
                body: String::new(),
                verdict: Verdict::Approved,
                comments: vec![],
            })
        );
        let Planned::Review(review) = planned(
            ForgeAction::RequestChanges {
                body: "Test it".into(),
            },
            &[],
        ) else {
            panic!("asking for changes is a review");
        };
        assert_eq!(review.verdict, Verdict::ChangesRequested);
        assert_eq!(review.body, "Test it");
    }

    #[test]
    fn each_merge_is_asked_the_way_it_was_chosen() {
        assert_eq!(
            planned(
                ForgeAction::Merge {
                    way: MergeWay::Rebase
                },
                &[]
            ),
            Planned::Act(Action::Merge(MergeMethod::Rebase))
        );
        assert_eq!(
            planned(
                ForgeAction::MergeWhenReady {
                    way: MergeWay::Squash
                },
                &[]
            ),
            Planned::Act(Action::AutoMerge(MergeMethod::Squash))
        );
    }

    #[test]
    fn closing_with_a_blank_note_closes_without_one() {
        assert_eq!(
            planned(ForgeAction::Close { note: "  ".into() }, &[]),
            Planned::Act(Action::Close { note: None })
        );
        assert_eq!(
            planned(
                ForgeAction::Close {
                    note: "Done in #3".into()
                },
                &[]
            ),
            Planned::Act(Action::Close {
                note: Some("Done in #3".into())
            })
        );
    }

    #[test]
    fn the_actions_with_nothing_to_ask_are_the_forges_own() {
        for (action, expected) in [
            (ForgeAction::UpdateBranch, Action::UpdateBranch),
            (ForgeAction::Reopen, Action::Reopen),
            (ForgeAction::ReadyForReview, Action::ReadyForReview),
            (ForgeAction::ConvertToDraft, Action::BackToDraft),
        ] {
            assert_eq!(planned(action, &[]), Planned::Act(expected));
        }
    }

    #[test]
    fn reviewers_are_read_with_spaces_or_commas_and_an_at_sign_left_off() {
        assert_eq!(
            planned(
                ForgeAction::RequestReviewers {
                    typed: "@ana, bo  org/team".into()
                },
                &[]
            ),
            Planned::Act(Action::RequestReviewers(strings(&[
                "ana", "bo", "org/team"
            ])))
        );
    }

    #[test]
    fn labels_are_added_once_and_taken_off_in_any_case() {
        let has = strings(&["bug", "needs review"]);
        assert_eq!(
            planned(
                ForgeAction::AddLabels {
                    typed: "Bug, good first issue".into()
                },
                &has
            ),
            Planned::Act(Action::SetLabels(strings(&[
                "bug",
                "needs review",
                "good first issue"
            ])))
        );
        assert_eq!(
            planned(
                ForgeAction::RemoveLabels {
                    typed: "NEEDS REVIEW".into()
                },
                &has
            ),
            Planned::Act(Action::SetLabels(strings(&["bug"])))
        );
    }

    #[test]
    fn what_was_done_is_said_with_the_pull_requests_name() {
        let squashed = planned(
            ForgeAction::Merge {
                way: MergeWay::Squash,
            },
            &[],
        );
        assert_eq!(done("o/r#2", &squashed), "o/r#2 squashed and merged.");
        let approved = planned(ForgeAction::Approve { body: "".into() }, &[]);
        assert_eq!(done("o/r#2", &approved), "o/r#2 approved.");
    }

    #[test]
    fn an_action_missing_its_words_is_refused_before_any_forge_is_asked() {
        let core = Core::in_memory();
        for action in [
            ForgeAction::Comment { body: " ".into() },
            ForgeAction::RequestChanges { body: "".into() },
            ForgeAction::RequestReviewers {
                typed: ", @".into(),
            },
            ForgeAction::AddLabels {
                typed: " , ".into(),
            },
        ] {
            let error = core.act("1:o/r#2".into(), action).unwrap_err();
            assert!(!error.to_string().contains("isn't in the lists"), "{error}");
        }
    }

    #[test]
    fn acting_on_a_pull_request_not_in_the_lists_says_its_gone() {
        let error = Core::in_memory()
            .act("1:o/r#2".into(), ForgeAction::Reopen)
            .unwrap_err();
        assert!(error.to_string().contains("isn't in the lists"));
    }

    #[test]
    fn refreshing_or_reading_a_log_of_a_pull_request_not_in_the_lists_says_its_gone() {
        let core = Core::in_memory();
        assert!(core.refresh_pull("1:o/r#2".into()).is_err());
        assert!(
            core.check_log("1:o/r#2".into(), "build".into(), Some(7))
                .is_err()
        );
    }

    #[test]
    fn a_refreshed_pull_request_is_kept_and_stays_picked() {
        let core = core_with_account();
        let mut old = pull(2);
        old.picked = true;
        core.database()
            .cache_pulls(1, &[old.clone(), pull(3)])
            .unwrap();
        let mut fresh = pull(2);
        fresh.title = "Faster".into();
        let said = core.keep_refreshed(&old.key(), &old, Some(fresh)).unwrap();
        assert_eq!(said, "Refreshed o/r#2.");
        let kept = core.database().cached_pulls().unwrap();
        let two = kept.iter().find(|pull| pull.number == 2).unwrap();
        assert_eq!(two.title, "Faster");
        assert!(two.picked);
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn a_pull_request_merged_or_closed_leaves_the_lists_and_the_rest_stay() {
        let core = core_with_account();
        let old = pull(2);
        core.database()
            .cache_pulls(1, &[old.clone(), pull(3)])
            .unwrap();
        let said = core.keep_refreshed(&old.key(), &old, None).unwrap();
        assert!(said.contains("left the lists"));
        let kept: Vec<u64> = core
            .database()
            .cached_pulls()
            .unwrap()
            .iter()
            .map(|pull| pull.number)
            .collect();
        assert_eq!(kept, vec![3]);
    }
}
