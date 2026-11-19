//! What can be done to a pull request from Red Pen, beyond reviewing it: closing it with a note, reopening it,
//! commenting, merging it now or when its checks pass, bringing its branch up to date, marking it ready for review or a
//! draft again, asking for reviewers and changing its labels. Each is asked of the Forge as the Account's user, whose
//! token has to be able to write.
//!
//! GitHub does most through its REST API, and drafts and auto-merge through GraphQL, which alone has them. Forgejo
//! and Gitea have no drafts of their own: a pull request is one while its title starts `WIP:`, so that's what's
//! changed. They merge when checks pass with `merge_when_checks_succeed`.

use anyhow::Context as _;
use redpen_core::{Account, Forge, Pull};
use serde_json::{Value, json};

use crate::{call_json, github, token};

/// How a pull request is merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub const ALL: [MergeMethod; 3] =
        [MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase];

    /// As both Forges' REST APIs name it.
    fn rest(self) -> &'static str {
        match self {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        }
    }

    /// As GitHub's GraphQL names it.
    fn graphql(self) -> &'static str {
        match self {
            MergeMethod::Merge => "MERGE",
            MergeMethod::Squash => "SQUASH",
            MergeMethod::Rebase => "REBASE",
        }
    }
}

/// Something done to a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Closed without merging, with a comment first if there's one to say why.
    Close {
        note: Option<String>,
    },
    Reopen,
    Comment(String),
    Merge(MergeMethod),
    /// Merged by the Forge once its checks pass and it's approved.
    AutoMerge(MergeMethod),
    /// Its base merged into its branch, so it's no longer behind.
    UpdateBranch,
    ReadyForReview,
    BackToDraft,
    /// People by login, and teams as `org/team`.
    RequestReviewers(Vec<String>),
    /// Its labels made exactly these.
    SetLabels(Vec<String>),
}

impl Action {
    /// What was done, for saying so: "closed", "merged by squashing".
    pub fn done(&self) -> String {
        match self {
            Action::Close { .. } => "closed".to_string(),
            Action::Reopen => "reopened".to_string(),
            Action::Comment(_) => "commented on".to_string(),
            Action::Merge(MergeMethod::Squash) => "squashed and merged".to_string(),
            Action::Merge(MergeMethod::Rebase) => "rebased and merged".to_string(),
            Action::Merge(MergeMethod::Merge) => "merged".to_string(),
            Action::AutoMerge(_) => "set to merge when it's ready".to_string(),
            Action::UpdateBranch => "brought up to date with its base".to_string(),
            Action::ReadyForReview => "marked ready for review".to_string(),
            Action::BackToDraft => "made a draft again".to_string(),
            Action::RequestReviewers(_) => "asked for reviews".to_string(),
            Action::SetLabels(_) => "relabelled".to_string(),
        }
    }
}

/// Does `action` to `pull` on its Forge, as the Account's user.
pub fn act(account: &Account, pull: &Pull, action: &Action) -> anyhow::Result<()> {
    let token = token::get(account)?;
    match account.forge {
        Forge::GitHub => on_github(account, &token, pull, action),
        Forge::Forgejo | Forge::Gitea => on_gitea(account, &token, pull, action),
    }
    .with_context(|| format!("{}#{} wasn't {}", pull.repo, pull.number, action.done()))
}

fn on_github(account: &Account, token: &str, pull: &Pull, action: &Action) -> anyhow::Result<()> {
    let auth = format!("bearer {token}");
    let rest = github::rest(&account.host);
    let (repo, number) = (&pull.repo, pull.number);
    let pulls = format!("{rest}/repos/{repo}/pulls/{number}");
    let issues = format!("{rest}/repos/{repo}/issues/{number}");
    let comment = |body: &str| -> anyhow::Result<()> {
        call_json(
            "POST",
            &format!("{issues}/comments"),
            &auth,
            Some(&json!({ "body": body })),
        )?;
        Ok(())
    };
    match action {
        Action::Close { note } => {
            if let Some(note) = note.as_deref().filter(|note| !note.trim().is_empty()) {
                comment(note)?;
            }
            call_json("PATCH", &pulls, &auth, Some(&json!({ "state": "closed" })))?;
        }
        Action::Reopen => {
            call_json("PATCH", &pulls, &auth, Some(&json!({ "state": "open" })))?;
        }
        Action::Comment(body) => comment(body)?,
        Action::Merge(method) => {
            // The head it was seen at, so a commit pushed since isn't merged unseen.
            call_json(
                "PUT",
                &format!("{pulls}/merge"),
                &auth,
                Some(&json!({ "merge_method": method.rest(), "sha": pull.head })),
            )?;
        }
        Action::UpdateBranch => {
            call_json(
                "PUT",
                &format!("{pulls}/update-branch"),
                &auth,
                Some(&json!({ "expected_head_sha": pull.head })),
            )?;
        }
        Action::RequestReviewers(who) => {
            let (teams, people): (Vec<&String>, Vec<&String>) =
                who.iter().partition(|who| who.contains('/'));
            let teams: Vec<&str> = teams
                .iter()
                .filter_map(|team| team.split_once('/').map(|(_, slug)| slug))
                .collect();
            call_json(
                "POST",
                &format!("{pulls}/requested_reviewers"),
                &auth,
                Some(&json!({ "reviewers": people, "team_reviewers": teams })),
            )?;
        }
        Action::SetLabels(labels) => {
            call_json(
                "PUT",
                &format!("{issues}/labels"),
                &auth,
                Some(&json!({ "labels": labels })),
            )?;
        }
        Action::ReadyForReview | Action::BackToDraft | Action::AutoMerge(_) => {
            let id = node_id(account, token, pull)?;
            let (mutation, input) = match action {
                Action::ReadyForReview => (
                    "markPullRequestReadyForReview",
                    json!({ "pullRequestId": id }),
                ),
                Action::BackToDraft => {
                    ("convertPullRequestToDraft", json!({ "pullRequestId": id }))
                }
                Action::AutoMerge(method) => (
                    "enablePullRequestAutoMerge",
                    json!({ "pullRequestId": id, "mergeMethod": method.graphql(), "expectedHeadOid": pull.head }),
                ),
                _ => unreachable!("only these are asked through GraphQL"),
            };
            let query = format!(
                "mutation($input: {}Input!) {{ {mutation}(input: $input) {{ clientMutationId }} }}",
                upper_first(mutation)
            );
            github::ask::<Value>(&account.host, token, &query, json!({ "input": input }))?;
        }
    }
    Ok(())
}

/// A pull request's id in GitHub's GraphQL, which its mutations take rather than its number.
fn node_id(account: &Account, token: &str, pull: &Pull) -> anyhow::Result<String> {
    let (owner, name) = pull
        .repo
        .split_once('/')
        .context("the repository isn't owner/name")?;
    let answer: Value = github::ask(
        &account.host,
        token,
        "query($owner: String!, $name: String!, $number: Int!) { \
         repository(owner: $owner, name: $name) { pullRequest(number: $number) { id } } }",
        json!({ "owner": owner, "name": name, "number": pull.number }),
    )?;
    answer
        .pointer("/repository/pullRequest/id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .context("GitHub doesn't know that pull request")
}

fn upper_first(word: &str) -> String {
    let mut letters = word.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// The prefix that makes a Forgejo or Gitea pull request a draft.
const WIP: &str = "WIP: ";

/// `title` without the prefixes Forgejo and Gitea read as a draft's.
fn without_wip(title: &str) -> &str {
    let mut title = title.trim_start();
    // As many as there are, in any order: `[WIP] WIP: Faster`.
    while let Some(rest) = ["WIP:", "[WIP]", "wip:", "[wip]"]
        .iter()
        .find_map(|prefix| title.strip_prefix(prefix))
    {
        title = rest.trim_start();
    }
    title
}

fn on_gitea(account: &Account, token: &str, pull: &Pull, action: &Action) -> anyhow::Result<()> {
    let auth = format!("token {token}");
    let base = format!("https://{}/api/v1/repos/{}", account.host, pull.repo);
    let number = pull.number;
    let pulls = format!("{base}/pulls/{number}");
    let issues = format!("{base}/issues/{number}");
    let comment = |body: &str| -> anyhow::Result<()> {
        call_json(
            "POST",
            &format!("{issues}/comments"),
            &auth,
            Some(&json!({ "body": body })),
        )?;
        Ok(())
    };
    let edit = |change: Value| -> anyhow::Result<()> {
        call_json("PATCH", &pulls, &auth, Some(&change))?;
        Ok(())
    };
    match action {
        Action::Close { note } => {
            if let Some(note) = note.as_deref().filter(|note| !note.trim().is_empty()) {
                comment(note)?;
            }
            edit(json!({ "state": "closed" }))?;
        }
        Action::Reopen => edit(json!({ "state": "open" }))?,
        Action::Comment(body) => comment(body)?,
        Action::Merge(method) | Action::AutoMerge(method) => {
            call_json(
                "POST",
                &format!("{pulls}/merge"),
                &auth,
                Some(&json!({
                    "Do": method.rest(),
                    "head_commit_id": pull.head,
                    "merge_when_checks_succeed": matches!(action, Action::AutoMerge(_)),
                })),
            )?;
        }
        Action::UpdateBranch => {
            call_json("POST", &format!("{pulls}/update"), &auth, None)?;
        }
        Action::ReadyForReview => edit(json!({ "title": without_wip(&pull.title) }))?,
        Action::BackToDraft => {
            edit(json!({ "title": format!("{WIP}{}", without_wip(&pull.title)) }))?
        }
        Action::RequestReviewers(who) => {
            let (teams, people): (Vec<&String>, Vec<&String>) =
                who.iter().partition(|who| who.contains('/'));
            let teams: Vec<&str> = teams
                .iter()
                .filter_map(|team| team.split_once('/').map(|(_, team)| team))
                .collect();
            call_json(
                "POST",
                &format!("{pulls}/requested_reviewers"),
                &auth,
                Some(&json!({ "reviewers": people, "team_reviewers": teams })),
            )?;
        }
        Action::SetLabels(labels) => {
            call_json(
                "PUT",
                &format!("{issues}/labels"),
                &auth,
                Some(&json!({ "labels": labels })),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forgejo_draft_is_its_title_with_wip_before_it() {
        assert_eq!(without_wip("WIP: Faster"), "Faster");
        assert_eq!(without_wip("[WIP] WIP: Faster"), "Faster");
        assert_eq!(without_wip("Faster"), "Faster");
    }

    #[test]
    fn githubs_mutations_are_named_as_their_inputs_are() {
        assert_eq!(
            upper_first("markPullRequestReadyForReview"),
            "MarkPullRequestReadyForReview"
        );
    }

    #[test]
    fn each_action_says_what_was_done() {
        assert_eq!(
            Action::Merge(MergeMethod::Squash).done(),
            "squashed and merged"
        );
        assert_eq!(Action::Close { note: None }.done(), "closed");
    }
}
