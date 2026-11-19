//! Forgejo and Gitea, which share an API. Their search finds the pull requests across every repository, but says
//! little about each, so each one then takes a few calls of its own: the pull request, its reviews and its checks.
//! Neither sends ETags, so every refresh asks again in full.

use std::collections::BTreeMap;

use anyhow::Context as _;
use jiff::Timestamp;
use redpen_core::{
    Account, Checks, Comment as Said, CommentKind, Label, Pull, Review, Reviewer, Verdict,
    looks_like_bot,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::{Search, Step, agent, latest};

struct Api<'a> {
    base: String,
    token: &'a str,
    agent: ureq::Agent,
}

impl Api<'_> {
    fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        let url = format!("{}{path}", self.base);
        self.agent
            .get(&url)
            .header("Authorization", &format!("token {}", self.token))
            .call()
            .with_context(|| format!("{} didn't answer", self.base))?
            .body_mut()
            .read_json()
            .with_context(|| format!("{path} answered with something unexpected"))
    }
}

fn api<'a>(account: &Account, token: &'a str) -> Api<'a> {
    Api {
        base: format!("https://{}/api/v1", account.host),
        token,
        agent: agent(),
    }
}

/// A review as Forgejo's and Gitea's reviews API takes it, which puts each comment on one line: the last of its lines.
pub(crate) fn review_json(pull: &Pull, review: &redpen_core::notes::Review) -> serde_json::Value {
    let event = match review.verdict {
        Verdict::Approved => "APPROVED",
        Verdict::ChangesRequested => "REQUEST_CHANGES",
        Verdict::Commented => "COMMENT",
    };
    let comments: Vec<serde_json::Value> = review
        .comments
        .iter()
        .map(|comment| {
            let line = comment.lines.end;
            match comment.lines.side {
                redpen_core::notes::Side::Old => serde_json::json!({
                    "path": comment.path, "body": comment.body, "old_position": line, "new_position": 0,
                }),
                redpen_core::notes::Side::New => serde_json::json!({
                    "path": comment.path, "body": comment.body, "new_position": line, "old_position": 0,
                }),
            }
        })
        .collect();
    serde_json::json!({
        "commit_id": pull.head,
        "body": review.body,
        "event": event,
        "comments": comments,
    })
}

/// What `pull` changes, which Forgejo and Gitea give as a file beside the pull request.
pub fn diff(account: &Account, token: &str, pull: &Pull) -> anyhow::Result<String> {
    let api = api(account, token);
    let url = format!(
        "{}/repos/{}/pulls/{}.diff",
        api.base, pull.repo, pull.number
    );
    api.agent
        .get(&url)
        .header("Authorization", &format!("token {token}"))
        .call()
        .with_context(|| {
            format!(
                "{} didn't send the diff of {}#{}",
                account.host, pull.repo, pull.number
            )
        })?
        .body_mut()
        .with_config()
        .limit(crate::github::DIFF_LIMIT)
        .read_to_string()
        .with_context(|| {
            format!(
                "the diff of {}#{} didn't arrive whole",
                pull.repo, pull.number
            )
        })
}

/// Replies, then each review and its comments on lines: a call for the replies, one for the reviews, and one for each
/// review's comments.
pub fn conversation(account: &Account, token: &str, pull: &Pull) -> anyhow::Result<Vec<Said>> {
    let api = api(account, token);
    let (repo, number) = (&pull.repo, pull.number);
    let replies: Vec<Comment> = api.get(&format!("/repos/{repo}/issues/{number}/comments"))?;
    let mut said: Vec<Said> = replies
        .into_iter()
        .map(|reply| Said {
            bot: looks_like_bot(&reply.user.login),
            author: reply.user.login,
            at: reply.created_at,
            body: reply.body,
            kind: CommentKind::Reply,
        })
        .collect();
    let reviews: Vec<ReviewItem> = api.get(&format!("/repos/{repo}/pulls/{number}/reviews"))?;
    for review in reviews {
        let verdict = match review.state.as_str() {
            "APPROVED" => Verdict::Approved,
            "REQUEST_CHANGES" => Verdict::ChangesRequested,
            "COMMENT" => Verdict::Commented,
            _ => continue,
        };
        let (Some(user), Some(at)) = (review.user, review.submitted_at) else {
            continue;
        };
        if !(verdict == Verdict::Commented && review.body.trim().is_empty()) {
            said.push(Said {
                bot: looks_like_bot(&user.login),
                author: user.login.clone(),
                at,
                body: review.body.clone(),
                kind: CommentKind::Review(verdict),
            });
        }
        if review.comments_count > 0 {
            let lines: Vec<LineComment> = api.get(&format!(
                "/repos/{repo}/pulls/{number}/reviews/{}/comments",
                review.id
            ))?;
            said.extend(lines.into_iter().map(|line| {
                Said {
                    bot: looks_like_bot(&user.login),
                    author: line
                        .user
                        .map_or_else(|| user.login.clone(), |user| user.login),
                    at: line.created_at,
                    body: line.body,
                    kind: CommentKind::Inline {
                        path: line.path,
                        line: line.position.filter(|line| *line > 0),
                        code: crate::github::commented_line(line.diff_hunk.as_deref()),
                        id: line.id,
                        reply_to: None,
                    },
                }
            }));
        }
    }
    Ok(said)
}

/// Who `token` signs in as on `host`.
pub fn viewer(host: &str, token: &str) -> anyhow::Result<String> {
    let api = Api {
        base: format!("https://{host}/api/v1"),
        token,
        agent: agent(),
    };
    Ok(api.get::<User>("/user")?.login)
}

pub fn fetch(
    account: &Account,
    token: &str,
    known: &[Pull],
    say: &dyn Fn(Step),
) -> anyhow::Result<Vec<Pull>> {
    let api = api(account, token);
    let viewer: User = api.get("/user")?;
    // By `owner/name#number`, so a pull request two searches find is asked about once.
    let mut found = BTreeMap::new();
    // `review_requested` takes in teams you're on. A query (`q`) would send the search to the indexer, which loses
    // them, so there's none.
    for (search, filter) in [
        (Search::AskedOfYou, "review_requested=true"),
        (Search::Reviewed, "reviewed=true"),
        (Search::Yours, "created=true"),
    ] {
        say(Step::Searching {
            search,
            found: found.len(),
        });
        let issues: Vec<Issue> = api.get(&format!(
            "/repos/issues/search?type=pulls&state=open&limit=50&{filter}"
        ))?;
        for issue in issues {
            found.insert(
                format!("{}#{}", issue.repository.full_name, issue.number),
                issue,
            );
        }
    }
    let mut pulls = vec![];
    // A followed repository's pull requests as its list gives them, without a call apiece: they ask nothing of you,
    // so their reviews and checks can wait for a preview.
    if !account.follows.is_empty() {
        say(Step::Searching {
            search: Search::Followed,
            found: 0,
        });
    }
    for repo in &account.follows {
        let open: Vec<Detail> = match api.get(&format!("/repos/{repo}/pulls?state=open&limit=50")) {
            Ok(open) => open,
            Err(error) => {
                tracing::warn!("{repo}: {error:#}");
                continue;
            }
        };
        for detail in open {
            if found.contains_key(&format!("{repo}#{}", detail.number)) {
                continue;
            }
            let none = Status {
                state: String::new(),
                total_count: 0,
            };
            pulls.push(into_pull(
                account.id,
                &viewer.login,
                repo,
                detail,
                vec![],
                none,
                None,
            ));
        }
    }
    let of = found.len();
    for (done, issue) in found.into_values().enumerate() {
        say(Step::Checking { done, of });
        let before = known.iter().find(|pull| {
            pull.account == account.id
                && pull.repo == issue.repository.full_name
                && pull.number == issue.number
        });
        if let Some(before) = before.filter(|before| unchanged(before, &issue)) {
            pulls.push(checked_again(&api, before.clone()));
            continue;
        }
        match pull(&api, account.id, &viewer.login, &issue) {
            Ok(pull) => pulls.push(pull),
            Err(error) => {
                tracing::warn!("{}#{}: {error:#}", issue.repository.full_name, issue.number)
            }
        }
    }
    // A repository's topics, one call for each repository, shared by its pull requests.
    let mut topics: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for pull in &mut pulls {
        if !topics.contains_key(&pull.repo) {
            let found: Vec<String> = api
                .get::<Topics>(&format!("/repos/{}/topics", pull.repo))
                .map(|found| found.topics)
                .unwrap_or_default();
            topics.insert(pull.repo.clone(), found);
        }
        pull.topics = topics[&pull.repo].clone();
    }
    Ok(pulls)
}

/// Whether nothing's happened on a pull request since it was last fetched: its commits, reviews and replies all
/// move its `updated_at`, which `activity` takes in.
fn unchanged(before: &Pull, issue: &Issue) -> bool {
    issue.updated_at <= before.activity
}

/// A pull request that hasn't changed, with its checks asked about again unless they'd finished: a run finishing
/// doesn't move `updated_at`.
fn checked_again(api: &Api, mut pull: Pull) -> Pull {
    if matches!(pull.checks, Checks::Passing | Checks::Failing) {
        return pull;
    }
    let status: anyhow::Result<Status> = api.get(&format!(
        "/repos/{}/commits/{}/status",
        pull.repo, pull.head
    ));
    match status {
        Ok(status) => pull.checks = checks(&status),
        Err(error) => tracing::warn!("{}#{}: {error:#}", pull.repo, pull.number),
    }
    pull
}

fn checks(status: &Status) -> Checks {
    match (status.total_count, status.state.as_str()) {
        (0, _) => Checks::None,
        (_, "success") => Checks::Passing,
        (_, "failure" | "error") => Checks::Failing,
        _ => Checks::Pending,
    }
}

fn pull(api: &Api, account: i64, viewer: &str, issue: &Issue) -> anyhow::Result<Pull> {
    let repo = &issue.repository.full_name;
    let detail: Detail = api.get(&format!("/repos/{repo}/pulls/{}", issue.number))?;
    pull_of(api, account, viewer, repo, detail)
}

/// Pull request `number` of `repo` (`owner/name`), as the searches would bring it, if it's still open, or `closed` says
/// to bring it merged or closed too; none once it's merged or closed otherwise. A repository or number that isn't
/// there, or can't be seen, is an error.
pub fn fetch_one(
    account: &Account,
    token: &str,
    repo: &str,
    number: u64,
    closed: bool,
) -> anyhow::Result<Option<Pull>> {
    let api = api(account, token);
    let viewer: User = api.get("/user")?;
    let detail: Detail = api
        .get(&format!("/repos/{repo}/pulls/{number}"))
        .with_context(|| format!("{repo}#{number}"))?;
    if !closed && detail.state != "open" {
        return Ok(None);
    }
    let mut pull = pull_of(&api, account.id, &viewer.login, repo, detail)?;
    pull.topics = api
        .get::<Topics>(&format!("/repos/{repo}/topics"))
        .map(|found| found.topics)
        .unwrap_or_default();
    Ok(Some(pull))
}

/// `detail`, of `repo`, with its reviews, checks and the reply after yours, as a pull request.
fn pull_of(
    api: &Api,
    account: i64,
    viewer: &str,
    repo: &str,
    detail: Detail,
) -> anyhow::Result<Pull> {
    let number = detail.number;
    let all: Vec<ReviewItem> = api.get(&format!("/repos/{repo}/pulls/{number}/reviews"))?;
    let status: Status = api.get(&format!("/repos/{repo}/commits/{}/status", detail.head.sha))?;
    let reviews = latest_reviews(all);
    // Only a reply after your own review matters, so only then is it asked for.
    let mine = reviews
        .iter()
        .find(|review| review.author.eq_ignore_ascii_case(viewer));
    let last_reply = match mine {
        Some(review) => {
            let comments: Vec<Comment> = api.get(&format!(
                "/repos/{repo}/issues/{number}/comments?since={}",
                review.at
            ))?;
            comments
                .into_iter()
                .last()
                .map(|comment| (comment.user.login, comment.created_at))
        }
        None => None,
    };
    Ok(into_pull(
        account, viewer, repo, detail, reviews, status, last_reply,
    ))
}

/// Each reviewer's latest review that says something, oldest reviewer first.
fn latest_reviews(all: Vec<ReviewItem>) -> Vec<Review> {
    let mut by_author: Vec<Review> = vec![];
    for item in all {
        if item.dismissed {
            continue;
        }
        let verdict = match item.state.as_str() {
            "APPROVED" => Verdict::Approved,
            "REQUEST_CHANGES" => Verdict::ChangesRequested,
            "COMMENT" => Verdict::Commented,
            // A pending review, or the record of a request.
            _ => continue,
        };
        let (Some(user), Some(at)) = (item.user, item.submitted_at) else {
            continue;
        };
        let review = Review {
            author: user.login,
            verdict,
            at,
            commit: item.commit_id.filter(|commit| !commit.is_empty()),
        };
        match by_author
            .iter_mut()
            .find(|earlier| earlier.author == review.author)
        {
            Some(earlier) if earlier.at <= review.at => *earlier = review,
            Some(_) => {}
            None => by_author.push(review),
        }
    }
    by_author
}

fn into_pull(
    account: i64,
    viewer: &str,
    repo: &str,
    detail: Detail,
    reviews: Vec<Review>,
    status: Status,
    last_reply: Option<(String, Timestamp)>,
) -> Pull {
    let mut requested: Vec<Reviewer> = detail
        .requested_reviewers
        .unwrap_or_default()
        .into_iter()
        .map(|user| Reviewer::User(user.login))
        .collect();
    requested.extend(
        detail
            .requested_reviewers_teams
            .unwrap_or_default()
            .into_iter()
            .map(|team| match team.organization {
                Some(organization) => {
                    Reviewer::Team(format!("{}/{}", organization.name, team.name))
                }
                None => Reviewer::Team(team.name),
            }),
    );
    let checks = checks(&status);
    let activity = latest(
        [detail.created_at, detail.updated_at]
            .into_iter()
            .chain(last_reply.iter().map(|(_, at)| *at))
            .chain(reviews.iter().map(|review| review.at)),
    )
    .unwrap_or(detail.created_at);
    Pull {
        account,
        viewer: viewer.to_string(),
        repo: repo.to_string(),
        number: detail.number,
        title: detail.title,
        body: detail.body.unwrap_or_default(),
        branch: detail.head.r#ref,
        base: detail.base.map(|base| base.r#ref).unwrap_or_default(),
        url: detail.html_url,
        comments: detail.comments + detail.review_comments,
        bot: looks_like_bot(&detail.user.login),
        github_stack: None,
        merge: redpen_core::Merge::Unknown,
        author: detail.user.login,
        draft: detail.draft,
        opened: detail.created_at,
        activity,
        head: detail.head.sha,
        // Reviews carry their commit here, so the head is enough to tell whether there's anything new.
        last_commit_at: None,
        last_reply,
        requested,
        reviews,
        checks,
        conflicts: detail.mergeable == Some(false),
        followed: false,
        picked: false,
        labels: detail
            .labels
            .unwrap_or_default()
            .into_iter()
            .map(|label| Label::new(label.name, label.color))
            .collect(),
        // Asked for a repository at a time, once all its pull requests are in.
        topics: vec![],
    }
}

#[derive(Deserialize)]
struct User {
    login: String,
}

#[derive(Deserialize)]
struct Issue {
    number: u64,
    updated_at: Timestamp,
    repository: IssueRepository,
}

#[derive(Deserialize)]
struct IssueRepository {
    full_name: String,
}

#[derive(Deserialize)]
struct Detail {
    number: u64,
    title: String,
    body: Option<String>,
    html_url: String,
    user: User,
    #[serde(default)]
    draft: bool,
    mergeable: Option<bool>,
    head: Head,
    base: Option<Head>,
    created_at: Timestamp,
    updated_at: Timestamp,
    requested_reviewers: Option<Vec<User>>,
    requested_reviewers_teams: Option<Vec<Team>>,
    labels: Option<Vec<LabelItem>>,
    #[serde(default)]
    comments: u32,
    #[serde(default)]
    review_comments: u32,
    /// `open` or `closed`, a merged one being closed.
    #[serde(default)]
    state: String,
}

#[derive(Deserialize)]
struct LabelItem {
    name: String,
    #[serde(default)]
    color: String,
}

#[derive(Deserialize)]
struct Topics {
    #[serde(default)]
    topics: Vec<String>,
}

#[derive(Deserialize)]
struct Head {
    #[serde(default)]
    sha: String,
    r#ref: String,
}

#[derive(Deserialize)]
struct Team {
    name: String,
    organization: Option<Organization>,
}

#[derive(Deserialize)]
struct Organization {
    name: String,
}

#[derive(Deserialize)]
struct ReviewItem {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    body: String,
    #[serde(default)]
    comments_count: u64,
    user: Option<User>,
    state: String,
    submitted_at: Option<Timestamp>,
    commit_id: Option<String>,
    #[serde(default)]
    dismissed: bool,
}

#[derive(Deserialize)]
struct Status {
    #[serde(default)]
    state: String,
    #[serde(default)]
    total_count: u64,
}

#[derive(Deserialize)]
struct Comment {
    user: User,
    #[serde(default)]
    body: String,
    created_at: Timestamp,
}

#[derive(Deserialize)]
struct LineComment {
    id: Option<u64>,
    user: Option<User>,
    #[serde(default)]
    body: String,
    created_at: Timestamp,
    #[serde(default)]
    path: String,
    position: Option<u32>,
    #[serde(default)]
    diff_hunk: Option<String>,
}

#[cfg(test)]
mod tests {
    use redpen_core::{Checks, Reviewer, Verdict};

    use super::{Detail, ReviewItem, Status, into_pull, latest_reviews};

    #[test]
    fn a_pull_request_and_its_reviews_become_a_pull() {
        let detail: Detail = serde_json::from_str(
            r#"{
                "number": 4, "title": "Add Forgejo", "html_url": "https://git.phin.tech/sam/redpen/pulls/4",
                "user": {"login": "ana"}, "draft": false, "mergeable": false, "head": {"sha": "def", "ref": "forgejo"}, "body": "Adds Forgejo.", "labels": [{"name": "feature", "color": "00AABB"}],
                "created_at": "2026-11-03T09:00:00Z", "updated_at": "2026-11-04T12:00:00Z",
                "requested_reviewers": [{"login": "me"}],
                "requested_reviewers_teams": [{"name": "platform", "organization": {"name": "phin-tech"}}]
            }"#,
        )
        .unwrap();
        let reviews: Vec<ReviewItem> = serde_json::from_str(
            r#"[
                {"user": {"login": "bo"}, "state": "REQUEST_CHANGES", "submitted_at": "2026-11-03T10:00:00Z", "commit_id": "abc"},
                {"user": {"login": "bo"}, "state": "APPROVED", "submitted_at": "2026-11-03T11:00:00Z", "commit_id": "def"},
                {"user": {"login": "cy"}, "state": "APPROVED", "submitted_at": "2026-11-03T11:00:00Z", "dismissed": true},
                {"user": {"login": "me"}, "state": "REQUEST_REVIEW", "submitted_at": "2026-11-03T09:00:00Z"}
            ]"#,
        )
        .unwrap();
        let status: Status =
            serde_json::from_str(r#"{"state": "failure", "total_count": 2}"#).unwrap();
        let pull = into_pull(
            2,
            "me",
            "sam/redpen",
            detail,
            latest_reviews(reviews),
            status,
            None,
        );
        assert_eq!(
            pull.requested,
            [
                Reviewer::User("me".to_string()),
                Reviewer::Team("phin-tech/platform".to_string())
            ]
        );
        assert_eq!(pull.reviews.len(), 1, "{:?}", pull.reviews);
        assert_eq!(pull.reviews[0].verdict, Verdict::Approved);
        assert_eq!(pull.checks, Checks::Failing);
        assert!(pull.conflicts);
        assert_eq!(
            (pull.body.as_str(), pull.branch.as_str()),
            ("Adds Forgejo.", "forgejo")
        );
        assert_eq!(pull.labels, [redpen_core::Label::new("feature", "00aabb")]);
        assert_eq!(pull.activity.to_string(), "2026-11-04T12:00:00Z");
    }

    #[test]
    fn a_pull_request_is_unchanged_until_it_is_updated() {
        let issue: super::Issue = serde_json::from_str(
            r#"{"number": 4, "updated_at": "2026-11-04T12:00:00Z", "repository": {"full_name": "sam/redpen"}}"#,
        )
        .unwrap();
        let mut before = redpen_core::Pull {
            account: 2,
            viewer: "me".to_string(),
            repo: "sam/redpen".to_string(),
            number: 4,
            title: String::new(),
            body: String::new(),
            branch: String::new(),
            base: String::new(),
            url: String::new(),
            author: "ana".to_string(),
            draft: false,
            opened: "2026-11-03T09:00:00Z".parse().unwrap(),
            activity: "2026-11-04T12:00:00Z".parse().unwrap(),
            head: "def".to_string(),
            last_commit_at: None,
            last_reply: None,
            requested: vec![],
            reviews: vec![],
            checks: Checks::Passing,
            conflicts: false,
            followed: false,
            picked: false,
            labels: vec![],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
            merge: redpen_core::Merge::Unknown,
        };
        assert!(super::unchanged(&before, &issue));
        before.activity = "2026-11-04T11:00:00Z".parse().unwrap();
        assert!(!super::unchanged(&before, &issue));
    }

    #[test]
    fn a_commit_without_statuses_has_no_checks() {
        let status: Status = serde_json::from_str(r#"{"state": "", "total_count": 0}"#).unwrap();
        assert_eq!(status.total_count, 0);
    }
}
