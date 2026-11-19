//! A pull request as Red Pen sees it, the same whichever Forge it came from, and which list it belongs in.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Where pull requests live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Forge {
    GitHub,
    Forgejo,
    Gitea,
}

impl Forge {
    pub fn name(self) -> &'static str {
        match self {
            Forge::GitHub => "GitHub",
            Forge::Forgejo => "Forgejo",
            Forge::Gitea => "Gitea",
        }
    }

    /// As it's written in the database.
    pub fn key(self) -> &'static str {
        match self {
            Forge::GitHub => "github",
            Forge::Forgejo => "forgejo",
            Forge::Gitea => "gitea",
        }
    }

    pub fn from_key(key: &str) -> Option<Forge> {
        [Forge::GitHub, Forge::Forgejo, Forge::Gitea]
            .into_iter()
            .find(|forge| forge.key() == key)
    }
}

/// Where an Account's token comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    /// A token pasted into Settings, kept in the Keychain.
    Keychain,
    /// Whatever `gh auth token` says for the Account's host.
    Gh,
}

/// You, signed in to one Forge as one user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: i64,
    pub forge: Forge,
    /// `github.com`, `git.phin.tech`…
    pub host: String,
    /// Your user name there.
    pub login: String,
    pub token: TokenSource,
    /// Repositories you follow through it, as `owner/name`.
    pub follows: Vec<String>,
    /// The organizations (or users) whose repositories it brings pull requests from, as on a work machine that
    /// should see only work; none for every one. Repositories it follows are brought whatever their owner.
    pub orgs: Vec<String>,
    /// Pull requests picked to review through it, though they ask nothing of you, as `owner/name` and number.
    pub picks: Vec<(String, u64)>,
}

impl Account {
    /// Whether it brings pull requests from `repo` (`owner/name`): any, with no organizations named, or one an
    /// organization it names owns.
    pub fn brings(&self, repo: &str) -> bool {
        let owner = repo.split('/').next().unwrap_or_default();
        self.orgs.is_empty() || self.orgs.iter().any(|org| org.eq_ignore_ascii_case(owner))
    }
}

/// Organizations as typed in Settings, as they're kept: each word, without an `@` or `org:` before it, once.
pub fn orgs_from(typed: &str) -> Vec<String> {
    let mut orgs: Vec<String> = vec![];
    for word in typed.split(|c: char| c.is_whitespace() || c == ',') {
        let org = word.trim_start_matches('@').trim_start_matches("org:");
        if !org.is_empty() && !orgs.iter().any(|kept| kept.eq_ignore_ascii_case(org)) {
            orgs.push(org.to_string());
        }
    }
    orgs
}

/// Someone asked to review a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reviewer {
    User(String),
    /// A team, as `org/slug`.
    Team(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Approved,
    ChangesRequested,
    Commented,
}

/// Someone's latest review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub author: String,
    pub verdict: Verdict,
    pub at: Timestamp,
    /// The head commit the review was of, when the Forge says.
    pub commit: Option<String>,
}

/// The combined state of a pull request's checks on its head commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Checks {
    #[default]
    None,
    Pending,
    Passing,
    Failing,
}

/// One open pull request, as one Account sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pull {
    pub account: i64,
    /// The Account's own login: who "you" are for this pull request.
    pub viewer: String,
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    pub title: String,
    /// The description, as Markdown.
    pub body: String,
    /// The branch it would merge.
    pub branch: String,
    /// The branch it would merge into: `main`, or another pull request's branch in a stack.
    #[serde(default)]
    pub base: String,
    pub url: String,
    pub author: String,
    pub draft: bool,
    pub opened: Timestamp,
    /// The latest commit, reply, review or request on it.
    pub activity: Timestamp,
    pub head: String,
    pub last_commit_at: Option<Timestamp>,
    /// The latest reply, and who wrote it.
    pub last_reply: Option<(String, Timestamp)>,
    /// Review requests not yet answered.
    pub requested: Vec<Reviewer>,
    /// Each reviewer's latest review.
    pub reviews: Vec<Review>,
    pub checks: Checks,
    pub conflicts: bool,
    /// In a repository you follow.
    pub followed: bool,
    /// Picked to review, though it asks nothing of you.
    #[serde(default)]
    pub picked: bool,
    #[serde(default)]
    pub labels: Vec<Label>,
    /// The repository's topics.
    #[serde(default)]
    pub topics: Vec<String>,
    /// How many comments and reviews, to tell when there are new ones.
    #[serde(default)]
    pub comments: u32,
    /// Opened by a bot, not a person.
    #[serde(default)]
    pub bot: bool,
    /// The stack GitHub keeps it in, made with `gh stack`, when there is one.
    #[serde(default)]
    pub github_stack: Option<GithubStack>,
    /// Whether the Forge would let it be merged now.
    #[serde(default)]
    pub merge: Merge,
}

/// Whether the Forge would let a pull request be merged now, as GitHub's `mergeStateStatus` says: its branch
/// protection, required checks and reviews, and repository rules, which Red Pen can't see for itself. Unknown where the
/// Forge doesn't say (Forgejo, Gitea) or hasn't worked it out yet, and Red Pen's own reading of the reviews and checks
/// stands alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Merge {
    #[default]
    Unknown,
    /// It can be merged.
    Clean,
    /// It can be merged, though checks that aren't required are failing or running.
    Unstable,
    /// It can be merged, with hooks run first.
    HasHooks,
    /// Something the repository requires is missing: an approval, a required check, a rule.
    Blocked,
    /// Its branch must be brought up to date with its base first.
    Behind,
    /// It conflicts with its base.
    Dirty,
}

impl Merge {
    /// GitHub's `mergeStateStatus`.
    pub fn from_github(state: &str) -> Merge {
        match state {
            "CLEAN" => Merge::Clean,
            "UNSTABLE" => Merge::Unstable,
            "HAS_HOOKS" => Merge::HasHooks,
            "BLOCKED" => Merge::Blocked,
            "BEHIND" => Merge::Behind,
            "DIRTY" => Merge::Dirty,
            _ => Merge::Unknown,
        }
    }

    /// Whether the Forge says it can be merged now, whoever's it is: `is:mergeable`. Never where the Forge doesn't
    /// say.
    pub fn mergeable(self) -> bool {
        matches!(self, Merge::Clean | Merge::Unstable | Merge::HasHooks)
    }

    /// Whether the Forge would let it merge, or hasn't said it wouldn't.
    fn allows(self) -> bool {
        matches!(
            self,
            Merge::Unknown | Merge::Clean | Merge::Unstable | Merge::HasHooks
        )
    }
}

/// A stack as GitHub keeps it: its number in the repository, its page, and its pull requests from the bottom up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubStack {
    pub number: u64,
    pub url: String,
    pub numbers: Vec<u64>,
    /// Those already merged.
    pub merged: Vec<u64>,
}

/// Whether a login looks like a bot's, for a Forge that doesn't say: `renovate[bot]`, `ci-bot`.
pub fn looks_like_bot(login: &str) -> bool {
    let login = login.to_lowercase();
    login.ends_with("[bot]")
        || login.ends_with("-bot")
        || login.ends_with("_bot")
        || [
            "dependabot",
            "renovate",
            "github-actions",
            "greptile-apps",
            "coderabbitai",
        ]
        .contains(&login.as_str())
}

/// A label on a pull request, and its colour as six hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub name: String,
    pub color: String,
}

impl Label {
    pub fn new(name: impl Into<String>, color: impl Into<String>) -> Label {
        Label {
            name: name.into(),
            color: color.into().trim_start_matches('#').to_lowercase(),
        }
    }

    /// The colour as a number, grey if it isn't one.
    pub fn rgb(&self) -> u32 {
        u32::from_str_radix(&self.color, 16).unwrap_or(0x888888)
    }
}

impl Pull {
    /// Its repository's page on the Forge: its own address up to `/pull/` (GitHub) or `/pulls/` (Forgejo, Gitea).
    pub fn repo_url(&self) -> String {
        ["/pull/", "/pulls/"]
            .iter()
            .find_map(|marker| {
                self.url
                    .rsplit_once(marker)
                    .map(|(repo, _)| repo.to_string())
            })
            .unwrap_or_else(|| self.url.clone())
    }

    /// Names it across every Account: `3:phin-tech/redpen#12`.
    pub fn key(&self) -> String {
        format!("{}:{}#{}", self.account, self.repo, self.number)
    }

    fn is_mine(&self) -> bool {
        self.author.eq_ignore_ascii_case(&self.viewer)
    }

    fn mine(&self, who: &str) -> bool {
        who.eq_ignore_ascii_case(&self.viewer)
    }

    /// Which list it belongs in, if any.
    pub fn place(&self) -> Option<Place> {
        self.concerns_you()
            .or_else(|| self.picked.then_some(Place::Picked))
            .or_else(|| self.followed.then_some(Place::Following))
    }

    fn concerns_you(&self) -> Option<Place> {
        if self.is_mine() {
            return Some(Place::Yours(self.yours()));
        }
        let asked_me = self
            .requested
            .iter()
            .any(|reviewer| matches!(reviewer, Reviewer::User(user) if self.mine(user)));
        if asked_me {
            return Some(Place::Review(Waiting::Direct));
        }
        if let Some(mine) = self.reviews.iter().find(|review| self.mine(&review.author)) {
            let new_commits = match &mine.commit {
                Some(commit) => *commit != self.head,
                None => self.last_commit_at.is_some_and(|at| at > mine.at),
            };
            let new_reply = self
                .last_reply
                .as_ref()
                .is_some_and(|(who, at)| !self.mine(who) && *at > mine.at);
            if new_commits || new_reply {
                return Some(Place::Review(Waiting::Return));
            }
            return None;
        }
        let teams: Vec<String> = self
            .requested
            .iter()
            .filter_map(|reviewer| match reviewer {
                Reviewer::Team(team) => Some(team.clone()),
                Reviewer::User(_) => None,
            })
            .collect();
        (!teams.is_empty()).then_some(Place::Review(Waiting::Team(teams)))
    }

    fn yours(&self) -> Yours {
        if self.draft {
            return Yours::Draft;
        }
        let mut why = vec![];
        let changes: Vec<String> = self
            .reviews
            .iter()
            .filter(|review| review.verdict == Verdict::ChangesRequested)
            .map(|review| review.author.clone())
            .collect();
        if !changes.is_empty() {
            why.push(Move::ChangesRequested(changes));
        }
        if self.checks == Checks::Failing {
            why.push(Move::ChecksFailing);
        }
        if self.conflicts {
            why.push(Move::Conflicts);
        } else if self.merge == Merge::Behind {
            why.push(Move::Behind);
        }
        let approved = self
            .reviews
            .iter()
            .any(|review| review.verdict == Verdict::Approved);
        let checks_done = matches!(self.checks, Checks::Passing | Checks::None);
        // Red Pen's reading of the reviews and checks, and the Forge's say, when it gives one: blocked by what the
        // repository requires, it's waiting on others still.
        if why.is_empty()
            && approved
            && checks_done
            && self.requested.is_empty()
            && self.merge.allows()
        {
            why.push(Move::ReadyToMerge);
        }
        if why.is_empty() {
            Yours::WaitingOnOthers
        } else {
            Yours::YourMove(why)
        }
    }
}

/// Which list a pull request is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Review(Waiting),
    Yours(Yours),
    /// Picked to review, asking nothing of you.
    Picked,
    /// In a repository you follow, asking nothing of you.
    Following,
}

impl Place {
    /// A short name for the list, to tell whether a pull request has moved.
    pub fn key(&self) -> &'static str {
        match self {
            Place::Review(Waiting::Direct) => "direct",
            Place::Review(Waiting::Return) => "return",
            Place::Review(Waiting::Team(_)) => "team",
            Place::Yours(Yours::YourMove(_)) => "your-move",
            Place::Yours(Yours::WaitingOnOthers) => "waiting",
            Place::Yours(Yours::Draft) => "draft",
            Place::Picked => "picked",
            Place::Following => "following",
        }
    }
}

/// Why a pull request is in the Review Queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiting {
    Direct,
    Return,
    /// The teams asked.
    Team(Vec<String>),
}

/// Where one of Your Pulls stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Yours {
    YourMove(Vec<Move>),
    WaitingOnOthers,
    Draft,
}

/// What a pull request in Your Move needs from you.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Move {
    /// By whom.
    ChangesRequested(Vec<String>),
    ChecksFailing,
    Conflicts,
    /// Its branch must be brought up to date with its base before the Forge lets it merge.
    Behind,
    ReadyToMerge,
}

impl Move {
    pub fn describe(&self) -> String {
        match self {
            Move::ChangesRequested(who) => format!("changes requested by {}", who.join(", ")),
            Move::ChecksFailing => "checks failing".to_string(),
            Move::Conflicts => "conflicts".to_string(),
            Move::Behind => "behind its base".to_string(),
            Move::ReadyToMerge => "ready to merge".to_string(),
        }
    }
}

/// One thing said on a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub author: String,
    pub at: Timestamp,
    /// Markdown; empty for a review that only gave its verdict.
    pub body: String,
    pub kind: CommentKind,
    /// Written by a bot, not a person.
    #[serde(default)]
    pub bot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommentKind {
    /// A reply in the conversation.
    Reply,
    /// A review, with its verdict.
    Review(Verdict),
    /// A comment on a line of a file, as part of a review.
    Inline {
        path: String,
        line: Option<u32>,
        /// The line commented on as the diff showed it, with its `+`, `-` or space first, which finds it again after
        /// new commits move it; empty when the Forge didn't say.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        code: String,
        /// The Forge's own number for the comment, which an answer to it is sent to; none when it wasn't fetched
        /// with one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        /// The comment this one answers, when the Forge keeps threads and says: GitHub only takes an answer to the
        /// first comment of a thread, so an answer to this one goes to that.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<u64>,
    },
}

/// Everything said on a pull request, oldest first.
pub fn conversation(mut comments: Vec<Comment>) -> Vec<Comment> {
    comments.retain(|comment| {
        !(comment.body.trim().is_empty() && matches!(comment.kind, CommentKind::Reply))
    });
    comments.sort_by_key(|comment| comment.at);
    comments
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn at(text: &str) -> Timestamp {
        format!("2026-11-04T{text}:00Z").parse().unwrap()
    }

    /// Someone else's pull request, seen as `me`, that asks nothing of anyone.
    pub fn pull(number: u64) -> Pull {
        Pull {
            account: 1,
            viewer: "me".to_string(),
            repo: "phin-tech/redpen".to_string(),
            number,
            title: format!("Pull {number}"),
            body: String::new(),
            branch: format!("branch-{number}"),
            base: "main".to_string(),
            url: format!("https://github.com/phin-tech/redpen/pull/{number}"),
            author: "ana".to_string(),
            draft: false,
            opened: at("09:00"),
            activity: at("09:00"),
            head: "b".to_string(),
            last_commit_at: Some(at("09:00")),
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
            merge: Merge::Unknown,
        }
    }

    fn review(author: &str, verdict: Verdict, commit: &str) -> Review {
        Review {
            author: author.to_string(),
            verdict,
            at: at("10:00"),
            commit: Some(commit.to_string()),
        }
    }

    #[test]
    fn asking_you_by_name_is_a_direct_request() {
        let mut asked = pull(1);
        asked.requested = vec![Reviewer::User("Me".to_string())];
        assert_eq!(asked.place(), Some(Place::Review(Waiting::Direct)));
    }

    #[test]
    fn asking_you_again_after_your_review_is_a_direct_request() {
        let mut asked = pull(1);
        asked.reviews = vec![review("me", Verdict::Commented, "b")];
        asked.requested = vec![Reviewer::User("me".to_string())];
        assert_eq!(asked.place(), Some(Place::Review(Waiting::Direct)));
    }

    #[test]
    fn new_commits_or_a_reply_since_your_review_is_a_return() {
        let mut reviewed = pull(1);
        reviewed.reviews = vec![review("me", Verdict::ChangesRequested, "a")];
        assert_eq!(reviewed.place(), Some(Place::Review(Waiting::Return)));

        reviewed.reviews = vec![review("me", Verdict::ChangesRequested, "b")];
        assert_eq!(reviewed.place(), None, "nothing new since the review");

        reviewed.last_reply = Some(("me".to_string(), at("11:00")));
        assert_eq!(reviewed.place(), None, "your own reply isn't news");

        reviewed.last_reply = Some(("ana".to_string(), at("11:00")));
        assert_eq!(reviewed.place(), Some(Place::Review(Waiting::Return)));
    }

    #[test]
    fn a_review_without_its_commit_goes_by_when_the_last_commit_was() {
        let mut reviewed = pull(1);
        reviewed.reviews = vec![Review {
            commit: None,
            ..review("me", Verdict::Approved, "")
        }];
        reviewed.last_commit_at = Some(at("09:30"));
        assert_eq!(reviewed.place(), None);
        reviewed.last_commit_at = Some(at("10:30"));
        assert_eq!(reviewed.place(), Some(Place::Review(Waiting::Return)));
    }

    #[test]
    fn asking_a_team_is_a_team_request_until_you_review_it() {
        let mut asked = pull(1);
        asked.requested = vec![Reviewer::Team("PrefectHQ/platform".to_string())];
        assert_eq!(
            asked.place(),
            Some(Place::Review(Waiting::Team(vec![
                "PrefectHQ/platform".to_string()
            ])))
        );
        asked.reviews = vec![review("me", Verdict::Approved, "b")];
        assert_eq!(asked.place(), None);
    }

    #[test]
    fn an_account_with_organizations_named_brings_only_theirs() {
        let mut account = Account {
            id: 1,
            forge: Forge::GitHub,
            host: "github.com".to_string(),
            login: "me".to_string(),
            token: TokenSource::Gh,
            follows: vec![],
            orgs: vec![],
            picks: vec![],
        };
        assert!(account.brings("me/dotfiles"), "every one, with none named");
        account.orgs = orgs_from("@PrefectHQ, org:prefect-labs  prefecthq");
        assert_eq!(account.orgs, ["PrefectHQ", "prefect-labs"]);
        assert!(account.brings("prefecthq/prefect"));
        assert!(!account.brings("me/dotfiles"));
        assert!(orgs_from("  ").is_empty());
    }

    #[test]
    fn a_pull_knows_its_repository_page_on_any_forge() {
        assert_eq!(pull(1).repo_url(), "https://github.com/phin-tech/redpen");
        let forgejo = Pull {
            url: "https://git.phin.tech/sam/redpen/pulls/4".to_string(),
            ..pull(4)
        };
        assert_eq!(forgejo.repo_url(), "https://git.phin.tech/sam/redpen");
    }

    #[test]
    fn a_pull_that_asks_nothing_of_you_is_in_no_list() {
        assert_eq!(pull(1).place(), None);
    }

    #[test]
    fn a_pull_in_a_repository_you_follow_is_following_unless_it_concerns_you() {
        let mut followed = pull(1);
        followed.followed = true;
        assert_eq!(followed.place(), Some(Place::Following));
        followed.requested = vec![Reviewer::User("me".to_string())];
        assert_eq!(followed.place(), Some(Place::Review(Waiting::Direct)));
    }

    #[test]
    fn a_pull_you_picked_is_picked_unless_it_concerns_you_and_comes_before_following() {
        let mut picked = pull(1);
        picked.picked = true;
        picked.followed = true;
        assert_eq!(picked.place(), Some(Place::Picked), "picked comes first");
        picked.requested = vec![Reviewer::User("me".to_string())];
        assert_eq!(picked.place(), Some(Place::Review(Waiting::Direct)));
    }

    fn yours(number: u64) -> Pull {
        Pull {
            author: "me".to_string(),
            ..pull(number)
        }
    }

    #[test]
    fn your_pull_waits_on_others_until_something_needs_you() {
        let mut mine = yours(1);
        mine.requested = vec![Reviewer::User("ana".to_string())];
        assert_eq!(mine.place(), Some(Place::Yours(Yours::WaitingOnOthers)));

        mine.checks = Checks::Failing;
        mine.conflicts = true;
        mine.reviews = vec![review("ana", Verdict::ChangesRequested, "b")];
        assert_eq!(
            mine.place(),
            Some(Place::Yours(Yours::YourMove(vec![
                Move::ChangesRequested(vec!["ana".to_string()]),
                Move::ChecksFailing,
                Move::Conflicts,
            ])))
        );
    }

    #[test]
    fn your_approved_pull_with_passing_checks_is_ready_to_merge() {
        let mut mine = yours(1);
        mine.reviews = vec![review("ana", Verdict::Approved, "b")];
        assert_eq!(
            mine.place(),
            Some(Place::Yours(Yours::YourMove(vec![Move::ReadyToMerge])))
        );
        mine.checks = Checks::Pending;
        assert_eq!(mine.place(), Some(Place::Yours(Yours::WaitingOnOthers)));
    }

    #[test]
    fn an_approved_pull_the_forge_blocks_is_still_waiting_on_others() {
        let mut mine = yours(1);
        mine.reviews = vec![review("ana", Verdict::Approved, "b")];
        mine.merge = Merge::Blocked;
        assert_eq!(mine.place(), Some(Place::Yours(Yours::WaitingOnOthers)));
        mine.merge = Merge::Clean;
        assert_eq!(
            mine.place(),
            Some(Place::Yours(Yours::YourMove(vec![Move::ReadyToMerge])))
        );
    }

    #[test]
    fn a_pull_behind_its_base_is_yours_to_bring_up_to_date() {
        let mut mine = yours(1);
        mine.reviews = vec![review("ana", Verdict::Approved, "b")];
        mine.merge = Merge::Behind;
        assert_eq!(
            mine.place(),
            Some(Place::Yours(Yours::YourMove(vec![Move::Behind])))
        );
    }

    #[test]
    fn githubs_merge_states_are_read_and_an_unknown_one_says_nothing() {
        assert_eq!(Merge::from_github("BLOCKED"), Merge::Blocked);
        assert_eq!(Merge::from_github("UNKNOWN"), Merge::Unknown);
        assert_eq!(Merge::from_github(""), Merge::Unknown);
        assert!(Merge::from_github("UNSTABLE").mergeable());
        assert!(!Merge::Unknown.mergeable());
        assert!(!Merge::Behind.mergeable());
    }

    #[test]
    fn your_draft_is_a_draft_whatever_else_is_true() {
        let mut mine = yours(1);
        mine.draft = true;
        mine.checks = Checks::Failing;
        assert_eq!(mine.place(), Some(Place::Yours(Yours::Draft)));
    }
}
