//! GitHub, through its GraphQL API: three searches, each asked a page at a time, with everything Red Pen needs of each
//! pull request.

use anyhow::{Context as _, bail};
use jiff::Timestamp;
use redpen_core::{
    Account, Checks, Comment as Said, CommentKind, GithubStack, Label, Pull, Review, Reviewer,
    Verdict, looks_like_bot,
};
use serde::Deserialize;
use serde_json::json;

use crate::{Search as Which, Step, agent, latest};

/// One page of one search. GitHub gives a query about ten seconds and answers 502 past that, and each pull request
/// here is costly (`mergeable` is worked out as it's asked for), so a busy account's searches go a page at a time
/// rather than all at once.
const SEARCH: &str = r#"
query($query: String!, $first: Int!, $after: String) {
  viewer { login }
  search(query: $query, type: ISSUE, first: $first, after: $after) {
    pageInfo { hasNextPage endCursor }
    nodes { ...pull }
  }
}
"#;

/// How many pull requests a page asks for, and the fewer each try asks for after GitHub was too slow.
const PAGES: [u32; 3] = [20, 8, 3];

/// The most pull requests each of your own searches brings, and a followed repository's, which asks nothing of you.
const MOST: usize = 100;
const MOST_FOLLOWED: usize = 30;

const FRAGMENT: &str = r#"
fragment pull on PullRequest {
  number title body url isDraft createdAt headRefName baseRefName headRefOid mergeable mergeStateStatus
  repository { nameWithOwner repositoryTopics(first: 20) { nodes { topic { name } } } }
  labels(first: 20) { nodes { name color } }
  author { __typename login }
  reviewRequests(first: 20) {
    nodes { requestedReviewer { __typename ... on User { login } ... on Team { slug organization { login } } } }
  }
  latestReviews(first: 30) { nodes { author { __typename login } state submittedAt commit { oid } } }
  commits(last: 1) { nodes { commit { committedDate statusCheckRollup { state } } } }
  comments(last: 1) { totalCount nodes { author { __typename login } createdAt } }
  reviews { totalCount }
  timelineItems(last: 1, itemTypes: [REVIEW_REQUESTED_EVENT]) { nodes { ... on ReviewRequestedEvent { createdAt } } }
}
"#;

const OPEN: &str = "is:open is:pr archived:false";

/// One pull request by its number, for one picked to review: a search can't ask for a number.
const ONE: &str = r#"
query($owner: String!, $name: String!, $number: Int!) {
  viewer { login }
  repository(owner: $owner, name: $name) { pullRequest(number: $number) { state ...pull } }
}
"#;

fn endpoint(host: &str) -> String {
    if host == "github.com" {
        "https://api.github.com/graphql".to_string()
    } else {
        format!("https://{host}/api/graphql")
    }
}

pub(crate) fn ask<T: for<'de> Deserialize<'de>>(
    host: &str,
    token: &str,
    query: &str,
    variables: serde_json::Value,
) -> anyhow::Result<T> {
    let answer: Answer<T> = agent()
        .post(&endpoint(host))
        .header("Authorization", &format!("bearer {token}"))
        .send_json(json!({ "query": query, "variables": variables }))
        .with_context(|| format!("{host} didn't answer"))?
        .body_mut()
        .read_json()
        .with_context(|| format!("{host} answered with something unexpected"))?;
    if let Some(error) = answer.errors.first() {
        bail!("{host}: {}", error.message);
    }
    answer.data.context("no data in the answer")
}

/// Who `token` signs in as on `host`.
pub fn viewer(host: &str, token: &str) -> anyhow::Result<String> {
    #[derive(Deserialize)]
    struct Data {
        viewer: Login,
    }
    let data: Data = ask(host, token, "query { viewer { login } }", json!({}))?;
    Ok(data.viewer.login)
}

pub fn fetch(account: &Account, token: &str, say: &dyn Fn(Step)) -> anyhow::Result<Vec<Pull>> {
    let host = &account.host;
    let ask_page = |query: &str, first: u32, after: Option<&str>| -> anyhow::Result<Searched> {
        ask(
            host,
            token,
            &format!("{SEARCH}{FRAGMENT}"),
            json!({ "query": query, "first": first, "after": after }),
        )
    };
    let mut viewer = String::new();
    let mut pulls = vec![];
    let searches = [
        (Which::AskedOfYou, "asked of you", "review-requested:@me"),
        (
            Which::Reviewed,
            "you've reviewed",
            "reviewed-by:@me -author:@me",
        ),
        (Which::Yours, "yours", "author:@me"),
    ];
    // Several `org:` qualifiers find pull requests in any of them, so a work account asks only for work's.
    let orgs: String = account
        .orgs
        .iter()
        .map(|org| format!(" org:{org}"))
        .collect();
    for (which, what, qualifiers) in searches {
        let query = format!("{OPEN} {qualifiers}{orgs}");
        let page = |first, after: Option<&str>| ask_page(&query, first, after);
        let (login, nodes) =
            search(which, page, MOST, say).with_context(|| format!("the pull requests {what}"))?;
        viewer = login;
        pulls.extend(
            nodes
                .into_iter()
                .map(|node| node.into_pull(account.id, &viewer)),
        );
    }
    if !account.follows.is_empty() {
        // Several `repo:` qualifiers find pull requests in any of them.
        let repos: Vec<String> = account
            .follows
            .iter()
            .map(|repo| format!("repo:{repo}"))
            .collect();
        let query = format!("{OPEN} {}", repos.join(" "));
        let page = |first, after: Option<&str>| ask_page(&query, first, after);
        // Apart, so a busy one that's slow to answer can't take the rest with it.
        match search(Which::Followed, page, MOST_FOLLOWED, say) {
            Ok((_, nodes)) => pulls.extend(
                nodes
                    .into_iter()
                    .map(|node| node.into_pull(account.id, &viewer)),
            ),
            Err(error) => tracing::warn!("followed repositories: {error:#}"),
        }
    }
    say(Step::Stacks);
    attach_stacks(&account.host, token, &mut pulls);
    Ok(pulls)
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
    #[derive(Deserialize)]
    struct One {
        viewer: Login,
        repository: Option<OneRepository>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct OneRepository {
        pull_request: Option<OnePull>,
    }
    #[derive(Deserialize)]
    struct OnePull {
        state: String,
        #[serde(flatten)]
        node: Node,
    }
    let (owner, name) = repo
        .split_once('/')
        .with_context(|| format!("{repo} isn't owner/name"))?;
    let one: One = ask(
        &account.host,
        token,
        &format!("{ONE}{FRAGMENT}"),
        json!({ "owner": owner, "name": name, "number": number }),
    )
    .with_context(|| format!("{repo}#{number}"))?;
    let pull = one
        .repository
        .and_then(|repository| repository.pull_request)
        .with_context(|| format!("there's no pull request {repo}#{number} that you can see"))?;
    Ok(
        (closed || pull.state == "OPEN")
            .then(|| pull.node.into_pull(account.id, &one.viewer.login)),
    )
}

/// Whether GitHub gave up on a query for taking too long, as it does with a 502, or with an error that says so.
fn too_slow(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<ureq::Error>(),
            Some(ureq::Error::StatusCode(502..=504))
        ) || cause.to_string().contains("timeout")
    })
}

/// Every pull request the search `which` finds, up to `most`, a page at a time from `page` (asked for how many, and
/// after which cursor), with who's asking, saying each page and retry to `say`. A page GitHub is too slow with is
/// asked again for fewer; only when the fewest is too slow too does the search fail, rather than give some of what
/// it found as though it were all.
fn search(
    which: Which,
    mut page: impl FnMut(u32, Option<&str>) -> anyhow::Result<Searched>,
    most: usize,
    say: &dyn Fn(Step),
) -> anyhow::Result<(String, Vec<Node>)> {
    let mut viewer = String::new();
    let mut found = vec![];
    let mut after: Option<String> = None;
    let mut size = 0;
    while found.len() < most {
        let first = PAGES[size].min((most - found.len()) as u32);
        say(Step::Searching {
            search: which,
            found: found.len(),
        });
        let mut answer = match page(first, after.as_deref()) {
            Ok(answer) => answer,
            Err(error) if too_slow(&error) && size + 1 < PAGES.len() => {
                tracing::info!("GitHub was too slow with {first} at once; asking for fewer");
                size += 1;
                say(Step::Fewer(PAGES[size]));
                continue;
            }
            Err(error) if too_slow(&error) => {
                return Err(error.context("GitHub took too long to answer, even a few at a time"));
            }
            Err(error) => return Err(error),
        };
        viewer = answer.viewer.login;
        found.extend(answer.search.take_pulls());
        match answer.search.page_info {
            PageInfo {
                has_next_page: true,
                end_cursor: Some(cursor),
            } => after = Some(cursor),
            _ => break,
        }
    }
    found.truncate(most);
    Ok((viewer, found))
}

const CONVERSATION: &str = r#"
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      comments(last: 50) { nodes { author { __typename login } body createdAt } }
      reviews(last: 50) {
        nodes {
          author { __typename login } state body submittedAt
          comments(first: 30) { nodes { databaseId replyTo { databaseId } author { __typename login } body createdAt path line originalLine diffHunk } }
        }
      }
    }
  }
}
"#;

pub fn conversation(account: &Account, token: &str, pull: &Pull) -> anyhow::Result<Vec<Said>> {
    let (owner, name) = pull
        .repo
        .split_once('/')
        .context("a repository is owner/name")?;
    let data: ConversationData = ask(
        &account.host,
        token,
        CONVERSATION,
        json!({ "owner": owner, "name": name, "number": pull.number }),
    )?;
    Ok(data.comments())
}

#[derive(Deserialize)]
struct ConversationData {
    repository: Option<ConversationRepository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationRepository {
    pull_request: Option<ConversationPull>,
}

#[derive(Deserialize)]
struct ConversationPull {
    comments: Nodes<ReplyNode>,
    reviews: Nodes<ReviewWithComments>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplyNode {
    author: Option<Login>,
    body: String,
    created_at: Timestamp,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewWithComments {
    author: Option<Login>,
    state: String,
    body: String,
    submitted_at: Option<Timestamp>,
    comments: Nodes<LineComment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentRef {
    database_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LineComment {
    database_id: Option<u64>,
    reply_to: Option<CommentRef>,
    author: Option<Login>,
    body: String,
    created_at: Timestamp,
    path: String,
    line: Option<u32>,
    original_line: Option<u32>,
    #[serde(default)]
    diff_hunk: Option<String>,
}

impl ConversationData {
    fn comments(self) -> Vec<Said> {
        let Some(pull) = self
            .repository
            .and_then(|repository| repository.pull_request)
        else {
            return vec![];
        };
        let mut comments: Vec<Said> = pull
            .comments
            .nodes
            .into_iter()
            .map(|comment| Said {
                bot: is_bot(&comment.author),
                author: ghost(comment.author),
                at: comment.created_at,
                body: comment.body,
                kind: CommentKind::Reply,
            })
            .collect();
        for review in pull.reviews.nodes {
            let verdict = match review.state.as_str() {
                "APPROVED" => Some(Verdict::Approved),
                "CHANGES_REQUESTED" => Some(Verdict::ChangesRequested),
                "COMMENTED" => Some(Verdict::Commented),
                _ => None,
            };
            let (Some(verdict), Some(at)) = (verdict, review.submitted_at) else {
                continue;
            };
            // A review that's only its comments on lines says nothing of its own.
            if !(verdict == Verdict::Commented && review.body.trim().is_empty()) {
                comments.push(Said {
                    bot: is_bot(&review.author),
                    author: ghost(review.author),
                    at,
                    body: review.body,
                    kind: CommentKind::Review(verdict),
                });
            }
            comments.extend(review.comments.nodes.into_iter().map(|comment| Said {
                bot: is_bot(&comment.author),
                author: ghost(comment.author),
                at: comment.created_at,
                body: comment.body,
                kind: CommentKind::Inline {
                    path: comment.path,
                    line: comment.line.or(comment.original_line),
                    code: commented_line(comment.diff_hunk.as_deref()),
                    id: comment.database_id,
                    reply_to: comment.reply_to.and_then(|parent| parent.database_id),
                },
            }));
        }
        comments
    }
}

/// The line a review comment is on: the last of the diff it quotes, which ends there.
pub(crate) fn commented_line(hunk: Option<&str>) -> String {
    hunk.and_then(|hunk| hunk.lines().last())
        .filter(|line| !line.starts_with("@@"))
        .unwrap_or_default()
        .to_string()
}

/// GitHub's REST API on `host`: its own address on github.com, and under `/api/v3` on GitHub Enterprise.
pub(crate) fn rest(host: &str) -> String {
    if host == "github.com" {
        "https://api.github.com".to_string()
    } else {
        format!("https://{host}/api/v3")
    }
}

/// A review as GitHub's reviews API takes it: each comment on its last line, with the first when it covers several.
pub(crate) fn review_json(pull: &Pull, review: &redpen_core::notes::Review) -> serde_json::Value {
    let event = match review.verdict {
        Verdict::Approved => "APPROVE",
        Verdict::ChangesRequested => "REQUEST_CHANGES",
        Verdict::Commented => "COMMENT",
    };
    let comments: Vec<serde_json::Value> = review
        .comments
        .iter()
        .map(|comment| {
            let side = match comment.lines.side {
                redpen_core::notes::Side::Old => "LEFT",
                redpen_core::notes::Side::New => "RIGHT",
            };
            let mut json = serde_json::json!({
                "path": comment.path,
                "body": comment.body,
                "line": comment.lines.end,
                "side": side,
            });
            if comment.lines.start < comment.lines.end {
                json["start_line"] = comment.lines.start.into();
                json["start_side"] = side.into();
            }
            json
        })
        .collect();
    serde_json::json!({
        "commit_id": pull.head,
        "body": review.body,
        "event": event,
        "comments": comments,
    })
}

/// What `pull` changes: the pull request asked for as a diff, which GitHub answers in one call.
pub fn diff(host: &str, token: &str, pull: &Pull) -> anyhow::Result<String> {
    let url = format!("{}/repos/{}/pulls/{}", rest(host), pull.repo, pull.number);
    agent()
        .get(&url)
        .header("Authorization", &format!("bearer {token}"))
        .header("Accept", "application/vnd.github.diff")
        .call()
        .with_context(|| {
            format!(
                "{host} didn't send the diff of {}#{}",
                pull.repo, pull.number
            )
        })?
        .body_mut()
        .with_config()
        .limit(DIFF_LIMIT)
        .read_to_string()
        .with_context(|| {
            format!(
                "the diff of {}#{} didn't arrive whole",
                pull.repo, pull.number
            )
        })
}

/// The most of a diff that's read, well past any an agent could take in at once.
pub const DIFF_LIMIT: u64 = 50 * 1024 * 1024;

/// Gives each pull request in a stack GitHub keeps (made with `gh stack`) that stack: one call for each repository
/// with a pull request here. A repository without stacked pull requests answers 404, which is no stacks.
fn attach_stacks(host: &str, token: &str, pulls: &mut [Pull]) {
    let api = rest(host);
    let agent = agent();
    let mut repos: Vec<String> = pulls.iter().map(|pull| pull.repo.clone()).collect();
    repos.sort();
    repos.dedup();
    for repo in repos {
        let answer = agent
            .get(&format!("{api}/repos/{repo}/stacks?per_page=100"))
            .header("Authorization", &format!("bearer {token}"))
            .header("Accept", "application/vnd.github+json")
            .call();
        let stacks: Vec<StackWire> = match answer {
            Ok(mut answer) => match answer.body_mut().read_json() {
                Ok(stacks) => stacks,
                Err(error) => {
                    tracing::debug!("{repo}'s stacks: {error}");
                    continue;
                }
            },
            Err(error) => {
                tracing::debug!("{repo} has no stacks: {error}");
                continue;
            }
        };
        for stack in stacks {
            let github = stack.into_github(host, &repo);
            for pull in pulls.iter_mut() {
                if pull.repo == repo && github.numbers.contains(&pull.number) {
                    pull.github_stack = Some(github.clone());
                }
            }
        }
    }
}

/// A stack as GitHub's Stacks API gives it.
#[derive(Deserialize)]
struct StackWire {
    number: u64,
    #[serde(default)]
    pull_requests: Vec<StackPull>,
}

#[derive(Deserialize)]
struct StackPull {
    number: u64,
    merged_at: Option<String>,
}

impl StackWire {
    fn into_github(self, host: &str, repo: &str) -> GithubStack {
        GithubStack {
            number: self.number,
            url: format!("https://{host}/{repo}/stack/{}", self.number),
            numbers: self.pull_requests.iter().map(|pull| pull.number).collect(),
            merged: self
                .pull_requests
                .iter()
                .filter(|pull| pull.merged_at.as_deref().is_some_and(|at| !at.is_empty()))
                .map(|pull| pull.number)
                .collect(),
        }
    }
}

#[derive(Deserialize)]
struct Answer<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<Error>,
}

#[derive(Deserialize)]
struct Error {
    message: String,
}

/// One page of a search, and who asked.
#[derive(Deserialize)]
struct Searched {
    viewer: Login,
    search: Search,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

/// The three searches as one answer, as `tests/github.json` has them.
#[cfg(test)]
#[derive(Deserialize)]
struct Data {
    viewer: Login,
    requested: Search,
    reviewed: Search,
    mine: Search,
}

#[cfg(test)]
impl Data {
    fn pulls(self, account: i64) -> Vec<Pull> {
        let viewer = self.viewer.login;
        [self.requested, self.reviewed, self.mine]
            .into_iter()
            .flat_map(|mut search| search.take_pulls())
            .map(|node| node.into_pull(account, &viewer))
            .collect()
    }
}

#[derive(Deserialize)]
struct Search {
    #[serde(rename = "pageInfo", default)]
    page_info: PageInfo,
    nodes: Vec<Found>,
}

impl Search {
    /// Its pull requests: a search can turn up an issue, which has none of a pull request's fields.
    fn take_pulls(&mut self) -> impl Iterator<Item = Node> + use<> {
        std::mem::take(&mut self.nodes)
            .into_iter()
            .filter_map(|node| match node {
                Found::Pull(node) => Some(*node),
                Found::Other(_) => None,
            })
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Found {
    Pull(Box<Node>),
    Other(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
struct Login {
    login: String,
    /// `User`, or `Bot` for an app such as Dependabot.
    #[serde(rename = "__typename", default)]
    kind: String,
}

#[derive(Deserialize)]
struct Nodes<T> {
    #[serde(default = "Vec::new")]
    nodes: Vec<T>,
    #[serde(rename = "totalCount", default)]
    total: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    number: u64,
    title: String,
    #[serde(default)]
    body: String,
    url: String,
    is_draft: bool,
    head_ref_name: String,
    #[serde(default)]
    base_ref_name: String,
    created_at: Timestamp,
    head_ref_oid: String,
    mergeable: String,
    #[serde(default)]
    merge_state_status: String,
    repository: Repository,
    author: Option<Login>,
    review_requests: Nodes<Request>,
    latest_reviews: Nodes<ReviewNode>,
    commits: Nodes<CommitNode>,
    comments: Nodes<Comment>,
    timeline_items: Nodes<Event>,
    #[serde(default = "no_reviews")]
    reviews: Nodes<serde::de::IgnoredAny>,
    #[serde(default = "no_labels")]
    labels: Nodes<LabelNode>,
}

fn no_reviews() -> Nodes<serde::de::IgnoredAny> {
    Nodes {
        nodes: vec![],
        total: 0,
    }
}

fn no_labels() -> Nodes<LabelNode> {
    Nodes {
        nodes: vec![],
        total: 0,
    }
}

fn no_topics() -> Nodes<TopicNode> {
    Nodes {
        nodes: vec![],
        total: 0,
    }
}

#[derive(Deserialize)]
struct TopicNode {
    topic: Topic,
}

#[derive(Deserialize)]
struct Topic {
    name: String,
}

#[derive(Deserialize)]
struct LabelNode {
    name: String,
    color: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name_with_owner: String,
    #[serde(default = "no_topics")]
    repository_topics: Nodes<TopicNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    requested_reviewer: Option<RequestedReviewer>,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum RequestedReviewer {
    User {
        login: String,
    },
    Team {
        slug: String,
        organization: Login,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewNode {
    author: Option<Login>,
    state: String,
    submitted_at: Option<Timestamp>,
    commit: Option<Oid>,
}

#[derive(Deserialize)]
struct Oid {
    oid: String,
}

#[derive(Deserialize)]
struct CommitNode {
    commit: Commit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    committed_date: Timestamp,
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    state: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comment {
    author: Option<Login>,
    created_at: Timestamp,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    created_at: Option<Timestamp>,
}

/// Whether GitHub says it's a bot, or its login looks like one.
fn is_bot(login: &Option<Login>) -> bool {
    login
        .as_ref()
        .is_some_and(|login| login.kind == "Bot" || looks_like_bot(&login.login))
}

/// Whoever GitHub has lost track of, such as a deleted account.
fn ghost(login: Option<Login>) -> String {
    login.map_or_else(|| "ghost".to_string(), |login| login.login)
}

impl Node {
    fn into_pull(self, account: i64, viewer: &str) -> Pull {
        let requested = self
            .review_requests
            .nodes
            .into_iter()
            .filter_map(|request| match request.requested_reviewer? {
                RequestedReviewer::User { login } => Some(Reviewer::User(login)),
                RequestedReviewer::Team { slug, organization } => {
                    Some(Reviewer::Team(format!("{}/{slug}", organization.login)))
                }
                RequestedReviewer::Other => None,
            })
            .collect();
        let reviews: Vec<Review> = self
            .latest_reviews
            .nodes
            .into_iter()
            .filter_map(|review| {
                let verdict = match review.state.as_str() {
                    "APPROVED" => Verdict::Approved,
                    "CHANGES_REQUESTED" => Verdict::ChangesRequested,
                    "COMMENTED" => Verdict::Commented,
                    // Pending and dismissed reviews say nothing yet.
                    _ => return None,
                };
                Some(Review {
                    author: ghost(review.author),
                    verdict,
                    at: review.submitted_at?,
                    commit: review.commit.map(|commit| commit.oid),
                })
            })
            .collect();
        let head = self
            .commits
            .nodes
            .into_iter()
            .next()
            .map(|node| node.commit);
        let checks = match head
            .as_ref()
            .and_then(|commit| commit.status_check_rollup.as_ref())
            .map(|rollup| rollup.state.as_str())
        {
            None => Checks::None,
            Some("SUCCESS") => Checks::Passing,
            Some("FAILURE" | "ERROR") => Checks::Failing,
            Some(_) => Checks::Pending,
        };
        let last_commit_at = head.map(|commit| commit.committed_date);
        let last_reply = self
            .comments
            .nodes
            .into_iter()
            .next()
            .map(|comment| (ghost(comment.author), comment.created_at));
        let requested_at = self
            .timeline_items
            .nodes
            .into_iter()
            .next()
            .and_then(|event| event.created_at);
        let activity = latest(
            [Some(self.created_at), last_commit_at, requested_at]
                .into_iter()
                .flatten()
                .chain(last_reply.iter().map(|(_, at)| *at))
                .chain(reviews.iter().map(|review| review.at)),
        )
        .unwrap_or(self.created_at);
        Pull {
            account,
            viewer: viewer.to_string(),
            repo: self.repository.name_with_owner,
            number: self.number,
            title: self.title,
            body: self.body,
            branch: self.head_ref_name,
            base: self.base_ref_name,
            url: self.url,
            comments: self.comments.total + self.reviews.total,
            bot: is_bot(&self.author),
            github_stack: None,
            author: ghost(self.author),
            draft: self.is_draft,
            opened: self.created_at,
            activity,
            head: self.head_ref_oid,
            last_commit_at,
            last_reply,
            requested,
            reviews,
            checks,
            conflicts: self.mergeable == "CONFLICTING",
            merge: redpen_core::Merge::from_github(&self.merge_state_status),
            followed: false,
            picked: false,
            labels: self
                .labels
                .nodes
                .into_iter()
                .map(|label| Label::new(label.name, label.color))
                .collect(),
            topics: self
                .repository
                .repository_topics
                .nodes
                .into_iter()
                .map(|node| node.topic.name)
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Search, Step};
    use redpen_core::{Checks, CommentKind, Reviewer, Verdict};

    use super::Data;

    #[test]
    fn a_review_goes_to_github_with_each_comment_on_its_lines_and_side() {
        use redpen_core::notes::{LineComment, Lines, Review, Side};
        let at = "2026-11-04T09:00:00Z".parse().unwrap();
        let pull = redpen_core::Pull {
            account: 1,
            viewer: "me".to_string(),
            repo: "acme/api".to_string(),
            number: 12,
            title: "Pool".to_string(),
            body: String::new(),
            branch: "pool".to_string(),
            base: "main".to_string(),
            url: "https://github.com/acme/api/pull/12".to_string(),
            author: "ana".to_string(),
            draft: false,
            opened: at,
            activity: at,
            head: "abc123".to_string(),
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
        let review = Review {
            body: "Two things.".to_string(),
            verdict: Verdict::ChangesRequested,
            comments: vec![
                LineComment {
                    path: "src/pool.rs".to_string(),
                    lines: Lines {
                        side: Side::New,
                        start: 17,
                        end: 17,
                    },
                    body: "Why 4?".to_string(),
                },
                LineComment {
                    path: "src/pool.rs".to_string(),
                    lines: Lines {
                        side: Side::Old,
                        start: 3,
                        end: 5,
                    },
                    body: "This went.".to_string(),
                },
            ],
        };
        assert_eq!(
            super::review_json(&pull, &review),
            serde_json::json!({
                "commit_id": "abc123",
                "body": "Two things.",
                "event": "REQUEST_CHANGES",
                "comments": [
                    {"path": "src/pool.rs", "body": "Why 4?", "line": 17, "side": "RIGHT"},
                    {"path": "src/pool.rs", "body": "This went.", "line": 5, "side": "LEFT",
                     "start_line": 3, "start_side": "LEFT"},
                ],
            })
        );
    }

    #[test]
    fn a_review_comment_keeps_its_number_and_the_comment_it_answers() {
        let comment: super::LineComment = serde_json::from_str(
            r#"{"databaseId": 902, "replyTo": {"databaseId": 901}, "author": {"login": "ana"}, "body": "A burst.",
                "createdAt": "2026-11-04T10:30:00Z", "path": "src/lib.rs", "line": 42, "originalLine": 42,
                "diffHunk": null}"#,
        )
        .unwrap();
        assert_eq!(comment.database_id, Some(902));
        assert_eq!(
            comment.reply_to.and_then(|parent| parent.database_id),
            Some(901)
        );
    }

    #[test]
    fn a_conversation_takes_in_replies_reviews_and_lines() {
        let data: super::ConversationData = serde_json::from_str(
            r#"{"repository": {"pullRequest": {
                "comments": {"nodes": [{"author": {"login": "ana"}, "body": "Ping?", "createdAt": "2026-11-04T12:00:00Z"}]},
                "reviews": {"nodes": [
                    {"author": {"login": "bo"}, "state": "CHANGES_REQUESTED", "body": "", "submittedAt": "2026-11-04T10:00:00Z",
                     "comments": {"nodes": [{"databaseId": 901, "author": {"login": "bo"}, "body": "Off by one", "createdAt": "2026-11-04T10:00:00Z",
                                             "path": "src/lib.rs", "line": null, "originalLine": 42,
                                             "diffHunk": "@@ -40,3 +40,3 @@\n fn a() {}\n-let i = 0;\n+let i = 1;"}]}},
                    {"author": {"login": "cy"}, "state": "COMMENTED", "body": "", "submittedAt": "2026-11-04T11:00:00Z",
                     "comments": {"nodes": []}}
                ]}
            }}}"#,
        )
        .unwrap();
        let comments = redpen_core::conversation(data.comments());
        let kinds: Vec<_> = comments
            .iter()
            .map(|comment| comment.kind.clone())
            .collect();
        assert_eq!(
            kinds,
            [
                CommentKind::Review(Verdict::ChangesRequested),
                CommentKind::Inline {
                    path: "src/lib.rs".to_string(),
                    line: Some(42),
                    code: "+let i = 1;".to_string(),
                    id: Some(901),
                    reply_to: None,
                },
                CommentKind::Reply,
            ]
        );
    }

    #[test]
    fn a_stack_from_the_stacks_api_keeps_its_order_and_what_merged() {
        let stacks: Vec<super::StackWire> = serde_json::from_str(
            r#"[{"id": 1, "number": 7, "open": true, "pull_requests": [
                {"number": 10, "state": "closed", "merged_at": "2026-11-03T10:00:00Z", "head": {"ref": "a"}},
                {"number": 12, "state": "open", "merged_at": null, "head": {"ref": "b"}},
                {"number": 14, "state": "open", "head": {"ref": "c"}}
            ]}]"#,
        )
        .unwrap();
        let github = stacks
            .into_iter()
            .next()
            .unwrap()
            .into_github("github.com", "phin-tech/redpen");
        assert_eq!(github.url, "https://github.com/phin-tech/redpen/stack/7");
        assert_eq!(github.numbers, [10, 12, 14]);
        assert_eq!(github.merged, [10]);
    }

    /// A page of `count` pull requests, as GitHub answers a search, with a cursor for the next if there's more.
    fn page(count: usize, more: Option<&str>) -> super::Searched {
        let sample: serde_json::Value =
            serde_json::from_str(include_str!("../tests/github.json")).unwrap();
        let pull = sample["mine"]["nodes"][0].clone();
        serde_json::from_value(serde_json::json!({
            "viewer": { "login": "me" },
            "search": {
                "pageInfo": { "hasNextPage": more.is_some(), "endCursor": more },
                "nodes": vec![pull; count],
            }
        }))
        .unwrap()
    }

    fn bad_gateway() -> anyhow::Error {
        anyhow::Error::new(ureq::Error::StatusCode(502)).context("github.com didn't answer")
    }

    #[test]
    fn a_search_goes_a_page_at_a_time_up_to_its_most() {
        let mut asked = vec![];
        let (viewer, found) = super::search(
            Search::Yours,
            |first, after| {
                asked.push((first, after.map(str::to_string)));
                Ok(page(first as usize, Some("next")))
            },
            50,
            &|_| {},
        )
        .unwrap();
        assert_eq!(viewer, "me");
        assert_eq!(found.len(), 50);
        assert_eq!(
            asked,
            [
                (20, None),
                (20, Some("next".to_string())),
                (10, Some("next".to_string()))
            ],
            "the last page asks only for what's left"
        );
        let (_, all) = super::search(Search::Yours, |_, _| Ok(page(4, None)), 50, &|_| {}).unwrap();
        assert_eq!(all.len(), 4, "a search with no more stops there");
    }

    #[test]
    fn a_page_github_is_too_slow_with_is_asked_again_for_fewer() {
        let mut asked = vec![];
        let said = std::cell::RefCell::new(vec![]);
        let (_, found) = super::search(
            Search::Reviewed,
            |first, _| {
                asked.push(first);
                if first > 8 {
                    Err(bad_gateway())
                } else {
                    Ok(page(first as usize, None))
                }
            },
            100,
            &|step| said.borrow_mut().push(step),
        )
        .unwrap();
        assert_eq!(asked, [20, 8]);
        assert_eq!(found.len(), 8);
        let asking = Step::Searching {
            search: Search::Reviewed,
            found: 0,
        };
        assert_eq!(
            *said.borrow(),
            [asking, Step::Fewer(8), asking],
            "each try, and why it's for fewer"
        );
    }

    #[test]
    fn a_search_too_slow_even_a_few_at_a_time_fails_rather_than_give_part() {
        let mut tries = 0;
        let error = super::search(
            Search::Yours,
            |first, after| {
                tries += 1;
                match after {
                    None => Ok(page(first as usize, Some("next"))),
                    Some(_) => Err(bad_gateway()),
                }
            },
            100,
            &|_| {},
        )
        .map(|_| ())
        .unwrap_err();
        assert_eq!(tries, 4, "the first page, then three tries at the second");
        assert_eq!(
            format!("{error:#}"),
            "GitHub took too long to answer, even a few at a time: github.com didn't answer: http status: 502"
        );
        let other = super::search(
            Search::Yours,
            |_, _| Err(anyhow::anyhow!("Bad credentials")),
            100,
            &|_| {},
        )
        .map(|_| ())
        .unwrap_err();
        assert_eq!(
            other.to_string(),
            "Bad credentials",
            "only slowness is tried again"
        );
    }

    #[test]
    fn an_answer_becomes_pull_requests() {
        let data: Data = serde_json::from_str(include_str!("../tests/github.json")).unwrap();
        let pulls = data.pulls(7);
        assert_eq!(pulls.len(), 2, "the issue among them is left out");
        let asked = &pulls[0];
        assert_eq!(asked.account, 7);
        assert_eq!(asked.viewer, "me");
        assert_eq!(asked.repo, "PrefectHQ/prefect");
        assert_eq!(
            (asked.body.as_str(), asked.branch.as_str()),
            ("Faster.", "faster")
        );
        assert_eq!(
            asked.requested,
            [
                Reviewer::User("me".to_string()),
                Reviewer::Team("PrefectHQ/platform".to_string())
            ]
        );
        assert_eq!(asked.checks, Checks::Failing);
        assert_eq!(asked.labels, [redpen_core::Label::new("bug", "d73a4a")]);
        assert_eq!(asked.topics, ["workflows"]);
        assert!(pulls[1].labels.is_empty() && pulls[1].topics.is_empty());
        assert!(asked.conflicts);
        assert_eq!(asked.merge, redpen_core::Merge::Dirty);
        assert_eq!(asked.activity.to_string(), "2026-11-04T11:00:00Z");
        let mine = &pulls[1];
        assert_eq!(mine.author, "me");
        assert_eq!(mine.reviews[0].verdict, Verdict::Approved);
        assert_eq!(mine.reviews[0].commit.as_deref(), Some("abc"));
        assert_eq!(mine.checks, Checks::None);
        assert!(mine.draft);
    }
}
