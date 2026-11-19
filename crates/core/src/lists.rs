//! The Review Queue and Your Pulls, made from every Account's pull requests, less what's Snoozed or Dismissed.

use std::collections::HashMap;

use jiff::{Timestamp, ToSpan as _, Zoned, civil::Weekday};
use typecase_query::{Filters, Kind};

use crate::pull::{Move, Place, Pull, Waiting, Yours};
use crate::seen::{Change, Seen, changes};

/// A Snooze or a Dismiss on one pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    /// Until when, for a Snooze; none for a Dismiss.
    pub until: Option<Timestamp>,
    /// When it was put on.
    pub since: Timestamp,
    /// The list the pull request was in then ([`Place::key`]).
    pub place: String,
}

impl Hold {
    /// Whether it still hides `pull`: it ends at its time, at anything new on the pull request, or when the pull
    /// request moves to another list.
    pub fn hides(&self, pull: &Pull, place: &Place, now: Timestamp) -> bool {
        let expired = self.until.is_some_and(|until| now >= until);
        !expired && pull.activity <= self.since && place.key() == self.place
    }
}

/// How long a Snooze lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnoozeFor {
    /// Three hours.
    Later,
    /// Nine tomorrow morning.
    Tomorrow,
    /// Nine next Monday morning.
    Monday,
}

impl SnoozeFor {
    pub fn until(self, now: &Zoned) -> Timestamp {
        let morning = |days: i32| {
            let day = now.date().checked_add(days.days()).unwrap_or(now.date());
            day.at(9, 0, 0, 0)
                .to_zoned(now.time_zone().clone())
                .map(|zoned| zoned.timestamp())
                .unwrap_or(now.timestamp())
        };
        match self {
            SnoozeFor::Later => now.timestamp() + 3.hours(),
            SnoozeFor::Tomorrow => morning(1),
            SnoozeFor::Monday => {
                let ahead = now.weekday().until(Weekday::Monday);
                morning(if ahead == 0 { 7 } else { i32::from(ahead) })
            }
        }
    }
}

/// One row in a list.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub pull: Pull,
    pub place: Place,
    /// What's happened on it since you last looked.
    pub changes: Vec<Change>,
    /// The stack it's in, if its base is another open pull request's branch, or another's base is its.
    pub stack: Option<Stack>,
    /// Your marks on it, in the order they went on: from [`MARKS`], or words of your own.
    pub marks: Vec<String>,
}

/// Pull requests stacked on one another: each one's base is the branch of the one below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    /// From the bottom, nearest the default branch, up.
    pub numbers: Vec<u64>,
    /// Where this one is, from 1 at the bottom.
    pub position: usize,
    /// GitHub's own stack, when it keeps one: its number and page.
    pub github: Option<(u64, String)>,
    /// Those already merged, which GitHub's stacks still list.
    pub merged: Vec<u64>,
}

impl Stack {
    pub fn describe(&self) -> String {
        let below = self
            .position
            .checked_sub(2)
            .map(|at| self.numbers[at])
            .filter(|number| !self.merged.contains(number))
            .map(|number| format!(", on #{number}"))
            .unwrap_or_default();
        let which = match &self.github {
            Some((number, _)) => format!("stack {number}"),
            None => "a stack".to_string(),
        };
        let merged = match self.merged.len() {
            0 => String::new(),
            count => format!(" ({count} merged)"),
        };
        format!(
            "{} of {} in {which}{below}{merged}",
            self.position,
            self.numbers.len()
        )
    }
}

/// The stacks among `pulls`, by `Pull::key`, for those in one.
pub fn stacks(pulls: &[Pull]) -> HashMap<String, Stack> {
    let same =
        |a: &Pull, b: &Pull| a.account == b.account && a.repo == b.repo && a.number != b.number;
    let below = |pull: &Pull| {
        pulls
            .iter()
            .find(|other| same(pull, other) && !pull.base.is_empty() && other.branch == pull.base)
    };
    let above = |pull: &Pull| {
        pulls
            .iter()
            .filter(|other| {
                same(pull, other) && !other.base.is_empty() && other.base == pull.branch
            })
            .min_by_key(|other| other.number)
    };
    let mut found = HashMap::new();
    for pull in pulls {
        // GitHub's own stack, where it keeps one, says best.
        if let Some(github) = &pull.github_stack {
            let position = github
                .numbers
                .iter()
                .position(|number| *number == pull.number);
            if let Some(position) = position {
                found.insert(
                    pull.key(),
                    Stack {
                        numbers: github.numbers.clone(),
                        position: position + 1,
                        github: Some((github.number, github.url.clone())),
                        merged: github.merged.clone(),
                    },
                );
                continue;
            }
        }
        // Down from it to the bottom, and up from it through the lowest-numbered pull request on each, so one that
        // branches off a stack is in the stack it branched from. The counts stop a loop of bases going round.
        let mut down = vec![pull];
        for _ in 0..pulls.len() {
            match below(down[down.len() - 1]) {
                Some(next) if !down.iter().any(|seen| seen.number == next.number) => {
                    down.push(next)
                }
                _ => break,
            }
        }
        let mut numbers: Vec<u64> = down.iter().rev().map(|pull| pull.number).collect();
        let mut top = pull;
        for _ in 0..pulls.len() {
            match above(top) {
                Some(next) if !numbers.contains(&next.number) => {
                    numbers.push(next.number);
                    top = next;
                }
                _ => break,
            }
        }
        if numbers.len() < 2 {
            continue;
        }
        let position = down.len();
        found.insert(
            pull.key(),
            Stack {
                numbers,
                position,
                github: None,
                merged: vec![],
            },
        );
    }
    found
}

/// The marks you can put on a pull request: what's written, and what's shown.
pub const MARKS: [(&str, &str); 5] = [
    ("waiting-for-author", "waiting for author"),
    // Ready on your side and waiting for someone else to review it.
    ("waiting-on-review", "waiting on review"),
    ("blocked", "blocked"),
    ("needs-testing", "needs testing"),
    // Done with it, as far as you're concerned, whatever the Forge has; a `marked` hook can log it.
    ("reviewed", "reviewed"),
];

/// A word typed as a mark, as it's kept: lowercase, with a dash for each run of spaces, since the filter bar reads
/// `mark:` up to the next space. None if nothing's left of it.
pub fn mark_word(typed: &str) -> Option<String> {
    let word = typed
        .trim()
        .trim_start_matches(['-', '!', '+'])
        .replace('"', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase();
    (!word.is_empty()).then_some(word)
}

/// How a mark is shown: its words, or itself if it's none of [`MARKS`].
pub fn mark_said(mark: &str) -> String {
    MARKS
        .iter()
        .find(|(key, _)| *key == mark)
        .map_or_else(|| mark.to_string(), |(_, said)| said.to_string())
}

impl Item {
    /// What's worth knowing at a glance, beside the title.
    pub fn status(&self) -> String {
        let said = self.place_said();
        match &self.stack {
            Some(stack) => format!("{said} · {}", stack.describe()),
            None => said,
        }
    }

    fn place_said(&self) -> String {
        match &self.place {
            Place::Review(Waiting::Direct) => format!("from {}", self.pull.author),
            Place::Review(Waiting::Return) => {
                format!("{}: new since your review", self.pull.author)
            }
            Place::Review(Waiting::Team(teams)) => {
                format!("from {}, for {}", self.pull.author, teams.join(", "))
            }
            Place::Yours(Yours::YourMove(why)) => why
                .iter()
                .map(Move::describe)
                .collect::<Vec<_>>()
                .join(", "),
            Place::Yours(Yours::WaitingOnOthers) => {
                let approvals = self
                    .pull
                    .reviews
                    .iter()
                    .filter(|review| review.verdict == crate::pull::Verdict::Approved)
                    .count();
                match approvals {
                    0 if self.pull.reviews.is_empty() => "no reviews yet".to_string(),
                    0 => "being reviewed".to_string(),
                    1 => "1 approval".to_string(),
                    n => format!("{n} approvals"),
                }
            }
            Place::Yours(Yours::Draft) => "draft".to_string(),
            Place::Picked | Place::Following => format!("from {}", self.pull.author),
        }
    }
}

/// Every list, in the order they're shown.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Lists {
    /// Picked to review, though they ask nothing of you.
    pub picked: Vec<Item>,
    /// Direct Requests and Returns: the main part of the Review Queue.
    pub review: Vec<Item>,
    pub team: Vec<Item>,
    pub your_move: Vec<Item>,
    pub waiting: Vec<Item>,
    pub drafts: Vec<Item>,
    /// In repositories you follow, asking nothing of you.
    pub following: Vec<Item>,
    /// How many are Snoozed or Dismissed.
    pub held: usize,
}

/// A section of [`Lists`], for showing them in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Picked,
    Review,
    Team,
    YourMove,
    Waiting,
    Drafts,
    Following,
}

impl Section {
    pub const ALL: [Section; 7] = [
        Section::Picked,
        Section::Review,
        Section::Team,
        Section::YourMove,
        Section::Waiting,
        Section::Drafts,
        Section::Following,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::Picked => "Picked",
            Section::Review => "Review Queue",
            Section::Team => "Team Requests",
            Section::YourMove => "Your Move",
            Section::Waiting => "Waiting on Others",
            Section::Drafts => "Drafts",
            Section::Following => "Following",
        }
    }
}

impl Lists {
    pub fn make(pulls: Vec<Pull>, holds: &HashMap<String, Hold>, now: Timestamp) -> Lists {
        Lists::make_seen(pulls, holds, &HashMap::new(), &HashMap::new(), now)
    }

    /// The lists, each row saying what's changed on it since `seen`, by `Pull::key`.
    pub fn make_seen(
        pulls: Vec<Pull>,
        holds: &HashMap<String, Hold>,
        seen: &HashMap<String, Seen>,
        marks: &HashMap<String, Vec<String>>,
        now: Timestamp,
    ) -> Lists {
        let stacks = stacks(&pulls);
        let mut lists = Lists::default();
        let mut found = std::collections::HashSet::new();
        for pull in pulls {
            // Two Accounts can see the same pull request; the first one wins.
            if !found.insert((pull.url.clone(), pull.account)) {
                continue;
            }
            let Some(place) = pull.place() else {
                continue;
            };
            if holds
                .get(&pull.key())
                .is_some_and(|hold| hold.hides(&pull, &place, now))
            {
                lists.held += 1;
                continue;
            }
            let into = match &place {
                Place::Review(Waiting::Direct | Waiting::Return) => &mut lists.review,
                Place::Review(Waiting::Team(_)) => &mut lists.team,
                Place::Yours(Yours::YourMove(_)) => &mut lists.your_move,
                Place::Yours(Yours::WaitingOnOthers) => &mut lists.waiting,
                Place::Yours(Yours::Draft) => &mut lists.drafts,
                Place::Picked => &mut lists.picked,
                Place::Following => &mut lists.following,
            };
            let changes = changes(&pull, seen.get(&pull.key()));
            let stack = stacks.get(&pull.key()).cloned();
            let marks = marks.get(&pull.key()).cloned().unwrap_or_default();
            into.push(Item {
                pull,
                place,
                changes,
                stack,
                marks,
            });
        }
        // What's waited longest on you comes first; your own, most recently active first.
        for list in [&mut lists.review, &mut lists.team] {
            list.sort_by_key(|item| item.pull.opened);
        }
        for list in [
            &mut lists.picked,
            &mut lists.your_move,
            &mut lists.waiting,
            &mut lists.drafts,
            &mut lists.following,
        ] {
            list.sort_by_key(|item| std::cmp::Reverse(item.pull.activity));
        }
        lists
    }

    /// The lists with each one's pull requests together by repository, the repositories in order of name and each
    /// one's pull requests in the order the list had them.
    pub fn grouped_by_repo(self) -> Lists {
        self.arranged(None, Group::Repo)
    }

    /// The lists in `sort`'s order, or each one's own, then together under `group`'s headings, the headings in order
    /// of name and each one's pull requests in that order.
    pub fn arranged(mut self, sort: Option<Sort>, group: Group) -> Lists {
        for list in [
            &mut self.picked,
            &mut self.review,
            &mut self.team,
            &mut self.your_move,
            &mut self.waiting,
            &mut self.drafts,
            &mut self.following,
        ] {
            if let Some(sort) = sort {
                list.sort_by(|a, b| {
                    let (a, b) = (&a.pull, &b.pull);
                    let order = match sort.by {
                        SortBy::Opened => a.opened.cmp(&b.opened),
                        SortBy::Updated => b.activity.cmp(&a.activity),
                        SortBy::Repo => a.repo.to_lowercase().cmp(&b.repo.to_lowercase()),
                        SortBy::Author => a.author.to_lowercase().cmp(&b.author.to_lowercase()),
                        SortBy::Title => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
                        SortBy::Number => a.number.cmp(&b.number),
                    };
                    if sort.reversed {
                        order.reverse()
                    } else {
                        order
                    }
                });
            }
            // Stable, so each group keeps the order just made.
            if group != Group::Nothing {
                list.sort_by_cached_key(|item| group.of(item).unwrap_or_default().to_lowercase());
            }
        }
        self
    }

    pub fn section(&self, section: Section) -> &[Item] {
        match section {
            Section::Picked => &self.picked,
            Section::Review => &self.review,
            Section::Team => &self.team,
            Section::YourMove => &self.your_move,
            Section::Waiting => &self.waiting,
            Section::Drafts => &self.drafts,
            Section::Following => &self.following,
        }
    }

    /// Every row, in the order shown.
    pub fn rows(&self) -> impl Iterator<Item = &Item> {
        Section::ALL
            .into_iter()
            .flat_map(|section| self.section(section))
    }

    /// What the menu bar counts: what's waiting on you, not on others.
    pub fn waiting_on_you(&self) -> usize {
        self.review.len() + self.your_move.len()
    }
}

/// What the filter bar narrows the lists to. Of the values given for one key (`repo`, `org`, `author`, `label`,
/// `topic`, `mark`, `is`) any will do, and every key must be met; none of the values left out may be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Narrow {
    /// `(key, value)`s to keep.
    pub only: Vec<(String, String)>,
    /// `(key, value)`s to leave out.
    pub not: Vec<(String, String)>,
    /// Words that must all be in the title, repository, author, branch or `#number`, lowercase.
    pub words: Vec<String>,
    /// Words that mustn't be, lowercase.
    pub excluded: Vec<String>,
    /// `sort:`, the order each list is in; none for its own (`-sort:` the other way round).
    pub sort: Option<Sort>,
    /// `group:`, what each list's pull requests are put together under; none for what View › Group by Repository says.
    pub group: Option<Group>,
}

/// An order for a list, from `sort:` in the filter: what by, and whether the other way round (`-sort:opened`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub by: SortBy,
    pub reversed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    /// Oldest first.
    Opened,
    /// Most recently active first.
    Updated,
    Repo,
    Author,
    Title,
    /// Lowest first.
    Number,
}

/// What `sort:` takes, and what the filter bar says of each.
pub const SORTS: [(&str, &str); 6] = [
    ("opened", "Oldest opened first"),
    ("updated", "Most recently active first"),
    ("repo", "By repository"),
    ("author", "By author"),
    ("title", "By title"),
    ("number", "By number"),
];

impl SortBy {
    fn named(name: &str) -> Option<SortBy> {
        Some(match name.to_lowercase().as_str() {
            "opened" | "created" | "age" => SortBy::Opened,
            "updated" | "activity" | "active" => SortBy::Updated,
            "repo" | "repository" => SortBy::Repo,
            "author" => SortBy::Author,
            "title" => SortBy::Title,
            "number" => SortBy::Number,
            _ => return None,
        })
    }
}

/// What a list's pull requests are put together under, each under a heading, from `group:` in the filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Repo,
    Org,
    Author,
    /// Under its first label; those with none together.
    Label,
    /// Under its first mark; those with none together.
    Mark,
    /// No headings, whatever View › Group by Repository says.
    Nothing,
}

/// What `group:` takes, and what the filter bar says of each.
pub const GROUPS: [(&str, &str); 6] = [
    ("repo", "Under each repository"),
    ("org", "Under each organization"),
    ("author", "Under each author"),
    ("label", "Under each one's first label"),
    ("mark", "Under each one's first mark"),
    ("none", "No headings"),
];

impl Group {
    fn named(name: &str) -> Option<Group> {
        Some(match name.to_lowercase().as_str() {
            "repo" | "repository" => Group::Repo,
            "org" | "owner" => Group::Org,
            "author" => Group::Author,
            "label" => Group::Label,
            "mark" => Group::Mark,
            "none" | "nothing" => Group::Nothing,
            _ => return None,
        })
    }

    /// The heading `item` goes under; none with no groups.
    pub fn of(self, item: &Item) -> Option<String> {
        let pull = &item.pull;
        Some(match self {
            Group::Repo => pull.repo.clone(),
            Group::Org => pull.repo.split('/').next().unwrap_or_default().to_string(),
            Group::Author => pull.author.clone(),
            Group::Label => pull
                .labels
                .first()
                .map_or_else(|| "No label".to_string(), |label| label.name.clone()),
            Group::Mark => item
                .marks
                .first()
                .map_or_else(|| "No mark".to_string(), |mark| mark_said(mark)),
            Group::Nothing => return None,
        })
    }
}

/// The filters the filter bar reads, with what each is called and written as: one list for the bar and for
/// [`Narrow::parse`], which the MCP server reads with. `author:` takes anyone, not only those in the lists now.
pub fn filter_kinds() -> Vec<Kind> {
    vec![
        Kind::new("repo", "Repository").alias("in"),
        Kind::new("org", "Organization").alias("owner"),
        Kind::new("author", "Author").alias("from").open(),
        Kind::new("label", "Label").sigil('+'),
        Kind::new("topic", "Topic"),
        Kind::new("mark", "Your Mark"),
        Kind::new("is", "State"),
        Kind::new("sort", "Sort by"),
        Kind::new("group", "Group by"),
    ]
}

/// What `author:` takes for you, on each pull request's own Account.
pub const ME: &str = "me";

/// What `is:` can say of a pull request, and what each means.
pub const IS: [(&str, &str); 18] = [
    ("direct", "Asked of you by name"),
    ("return", "New since your review"),
    ("team", "Asked of a team you're on"),
    ("mine", "Yours"),
    ("your-move", "Waiting on you"),
    ("waiting", "Waiting on others"),
    ("draft", "A draft"),
    ("ready", "Ready to merge"),
    ("mergeable", "GitHub would merge it now"),
    ("following", "In a repository you follow"),
    ("picked", "Picked to review"),
    ("changed", "Changed since you looked"),
    ("bot", "Opened by a bot"),
    ("stacked", "In a stack of pull requests"),
    ("failing", "Checks failing"),
    ("pending", "Checks running"),
    ("passing", "Checks passing"),
    ("conflicts", "Conflicts with its base"),
];

impl Narrow {
    pub fn is_empty(&self) -> bool {
        self.only.is_empty()
            && self.not.is_empty()
            && self.words.is_empty()
            && self.excluded.is_empty()
    }

    /// What a filter written as text says, as the filter bar reads it, with [`filter_kinds`]: `repo:x` (or `in:x`),
    /// `org:x` (or `owner:x`, the part of the repository before the slash), `author:x` (or `from:x`), `label:x` (or
    /// `+x`), `topic:x`, `mark:x`, `is:x`; a `-`, `!` or `NOT` before one leaves it out; other words are searched
    /// for, and a quoted phrase stays together.
    pub fn parse(text: &str) -> Narrow {
        Narrow::from_filters(&Filters::from_query(text, &filter_kinds()))
    }

    /// What the filter bar's filters narrow the lists to.
    pub fn from_filters(filters: &Filters) -> Narrow {
        let pair = |filter: &typecase_query::Filter| (filter.key.clone(), filter.value.clone());
        let search = filters.search();
        // Sorting and grouping arrange the lists rather than narrow them; the last of each counts.
        let arranging = |pill: &&typecase_query::Filter| pill.key == "sort" || pill.key == "group";
        let sort = filters
            .pills
            .iter()
            .rfind(|pill| pill.key == "sort")
            .and_then(|pill| {
                let (reversed, name) = match pill.value.strip_prefix('-') {
                    Some(name) => (!pill.negated, name),
                    None => (pill.negated, pill.value.as_str()),
                };
                SortBy::named(name).map(|by| Sort { by, reversed })
            });
        let group = filters
            .pills
            .iter()
            .rfind(|pill| pill.key == "group")
            .and_then(|pill| Group::named(&pill.value));
        Narrow {
            only: filters
                .pills
                .iter()
                .filter(|pill| !pill.negated && !arranging(pill))
                .map(pair)
                .collect(),
            not: filters
                .pills
                .iter()
                .filter(|pill| pill.negated && !arranging(pill))
                .map(pair)
                .collect(),
            words: search.words,
            excluded: search.excluded,
            sort,
            group,
        }
    }

    /// Whether `item` has `value` for `key`.
    fn has(item: &Item, key: &str, value: &str) -> bool {
        let pull = &item.pull;
        let same = |a: &str| a.eq_ignore_ascii_case(value);
        match key {
            "repo" => same(&pull.repo),
            "org" => same(pull.repo.split('/').next().unwrap_or_default()),
            // `me` is whoever you are on the pull request's Account, so it works across them.
            "author" => {
                same(&pull.author) || (same(ME) && pull.author.eq_ignore_ascii_case(&pull.viewer))
            }
            "label" => pull.labels.iter().any(|label| same(&label.name)),
            "topic" => pull.topics.iter().any(|topic| same(topic)),
            "mark" => item.marks.iter().any(|mark| same(mark)),
            "is" => match value {
                "direct" => item.place == Place::Review(Waiting::Direct),
                "return" => item.place == Place::Review(Waiting::Return),
                "team" => matches!(item.place, Place::Review(Waiting::Team(_))),
                "mine" => matches!(item.place, Place::Yours(_)),
                "your-move" => matches!(item.place, Place::Yours(Yours::YourMove(_))),
                "waiting" => item.place == Place::Yours(Yours::WaitingOnOthers),
                "draft" => pull.draft,
                "mergeable" => pull.merge.mergeable(),
                "ready" => matches!(
                    &item.place,
                    Place::Yours(Yours::YourMove(moves)) if moves.contains(&crate::pull::Move::ReadyToMerge)
                ),
                "following" => item.place == Place::Following,
                "picked" => item.place == Place::Picked,
                "changed" => !item.changes.is_empty(),
                "bot" => pull.bot,
                "stacked" => item.stack.is_some(),
                "failing" => pull.checks == crate::Checks::Failing,
                "pending" => pull.checks == crate::Checks::Pending,
                "passing" => pull.checks == crate::Checks::Passing,
                "conflicts" => pull.conflicts,
                _ => false,
            },
            _ => false,
        }
    }

    pub fn keeps(&self, item: &Item) -> bool {
        let pull = &item.pull;
        let mut keys: Vec<&str> = self.only.iter().map(|(key, _)| key.as_str()).collect();
        keys.dedup();
        let every_key = keys.iter().all(|key| {
            self.only
                .iter()
                .filter(|(only, _)| only == key)
                .any(|(_, value)| Narrow::has(item, key, value))
        });
        let none_left_out = !self
            .not
            .iter()
            .any(|(key, value)| Narrow::has(item, key, value));
        let haystack = format!(
            "{} {} {} {} #{}",
            pull.title, pull.repo, pull.author, pull.branch, pull.number
        )
        .to_lowercase();
        every_key
            && none_left_out
            && self
                .words
                .iter()
                .all(|word| haystack.contains(word.as_str()))
            && !self
                .excluded
                .iter()
                .any(|word| haystack.contains(word.as_str()))
    }
}

impl Lists {
    /// The lists with only what `narrow` keeps.
    pub fn narrowed(&self, narrow: &Narrow) -> Lists {
        if narrow.is_empty() {
            return self.clone();
        }
        let keep = |items: &[Item]| -> Vec<Item> {
            items
                .iter()
                .filter(|item| narrow.keeps(item))
                .cloned()
                .collect()
        };
        Lists {
            picked: keep(&self.picked),
            review: keep(&self.review),
            team: keep(&self.team),
            your_move: keep(&self.your_move),
            waiting: keep(&self.waiting),
            drafts: keep(&self.drafts),
            following: keep(&self.following),
            held: self.held,
        }
    }

    /// The marks the filter bar offers, as what's written and what's shown: the usual ones, then any other on a pull
    /// request in the lists, so a mark of your own can be picked as well as typed.
    pub fn marks(&self) -> Vec<(String, String)> {
        let mut marks: Vec<(String, String)> = MARKS
            .iter()
            .map(|(mark, said)| (mark.to_string(), said.to_string()))
            .collect();
        for mark in self.values("mark") {
            if !marks
                .iter()
                .any(|(known, _)| known.eq_ignore_ascii_case(&mark))
            {
                let said = mark_said(&mark);
                marks.push((mark, said));
            }
        }
        marks
    }

    /// Every value of `key` (`repo`, `org`, `author`, `label` or `topic`) in the lists, sorted, for the filter bar to
    /// offer.
    pub fn values(&self, key: &str) -> Vec<String> {
        let mut values: Vec<String> = self
            .rows()
            .flat_map(|item| -> Vec<String> {
                let pull = &item.pull;
                match key {
                    "repo" => vec![pull.repo.clone()],
                    "org" => pull
                        .repo
                        .split('/')
                        .next()
                        .map(str::to_string)
                        .into_iter()
                        .collect(),
                    "author" => vec![pull.author.clone()],
                    "label" => pull.labels.iter().map(|label| label.name.clone()).collect(),
                    "topic" => pull.topics.clone(),
                    "mark" => item.marks.clone(),
                    _ => vec![],
                }
            })
            .collect();
        values.sort_by_key(|value| value.to_lowercase());
        values.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        values
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Hold, Lists};
    use crate::pull::Reviewer;
    use crate::pull::tests::{at, pull};

    fn asked(number: u64) -> crate::Pull {
        let mut asked = pull(number);
        asked.requested = vec![Reviewer::User("me".to_string())];
        asked
    }

    fn snoozed_until(until: &str) -> HashMap<String, Hold> {
        HashMap::from([(
            asked(1).key(),
            Hold {
                until: Some(at(until)),
                since: at("10:00"),
                place: "direct".to_string(),
            },
        )])
    }

    #[test]
    fn a_snooze_lasts_until_later_tomorrow_or_monday_morning() {
        use super::SnoozeFor;
        // A Wednesday afternoon.
        let now: jiff::Zoned = "2026-11-04T15:00[America/New_York]".parse().unwrap();
        let shown = |choice: SnoozeFor| {
            choice
                .until(&now)
                .to_zoned(now.time_zone().clone())
                .strftime("%a %H:%M")
                .to_string()
        };
        assert_eq!(shown(SnoozeFor::Later), "Wed 18:00");
        assert_eq!(shown(SnoozeFor::Tomorrow), "Thu 09:00");
        assert_eq!(shown(SnoozeFor::Monday), "Mon 09:00");
    }

    fn only(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn narrowing_keeps_any_value_of_a_key_and_every_key() {
        use super::Narrow;
        let mut other = asked(2);
        other.repo = "acme/api".to_string();
        other.title = "Paginate the audit log".to_string();
        let mut failing = asked(3);
        failing.checks = crate::Checks::Failing;
        let lists = Lists::make(vec![asked(1), other, failing], &HashMap::new(), at("12:00"));
        let numbers = |narrow: &Narrow| -> Vec<u64> {
            lists
                .narrowed(narrow)
                .rows()
                .map(|item| item.pull.number)
                .collect()
        };
        let repo = Narrow {
            only: only(&[("repo", "phin-tech/redpen"), ("repo", "nope/nope")]),
            ..Narrow::default()
        };
        assert_eq!(numbers(&repo), [1, 3]);
        let mut failing_here = repo.clone();
        failing_here.only.extend(only(&[("is", "failing")]));
        assert_eq!(numbers(&failing_here), [3]);
        let not_failing = Narrow {
            not: only(&[("is", "failing")]),
            ..Narrow::default()
        };
        assert_eq!(numbers(&not_failing), [1, 2]);
        let words = Narrow {
            words: vec!["audit".to_string(), "acme".to_string()],
            ..Narrow::default()
        };
        assert_eq!(numbers(&words), [2]);
        let without = Narrow {
            excluded: vec!["audit".to_string()],
            ..Narrow::default()
        };
        assert_eq!(numbers(&without), [1, 3]);
        assert_eq!(numbers(&Narrow::default()), [1, 2, 3]);
        assert_eq!(lists.values("repo"), ["acme/api", "phin-tech/redpen"]);
        assert_eq!(lists.values("org"), ["acme", "phin-tech"]);
        let work = Narrow::parse("org:ACME");
        assert_eq!(numbers(&work), [2], "an organization, in any case");
        assert_eq!(numbers(&Narrow::parse("-owner:acme")), [1, 3]);
    }

    #[test]
    fn a_filter_reads_as_the_filter_bar_reads_it() {
        use super::Narrow;
        let narrow = Narrow::parse(r#"in:acme/api -is:draft NOT +wip from:ana "audit log" -flaky"#);
        assert_eq!(
            narrow.only,
            only(&[("repo", "acme/api"), ("author", "ana")])
        );
        assert_eq!(narrow.not, only(&[("is", "draft"), ("label", "wip")]));
        assert_eq!(narrow.words, ["audit log"]);
        assert_eq!(narrow.excluded, ["flaky"]);
        assert!(Narrow::parse("").is_empty());
    }

    #[test]
    fn narrowing_by_label_topic_bot_and_change() {
        use super::Narrow;
        use crate::seen::Seen;
        let mut labelled = asked(1);
        labelled.labels = vec![crate::Label::new("bug", "d73a4a")];
        labelled.topics = vec!["workflows".to_string()];
        let mut bot = asked(2);
        bot.bot = true;
        let seen = HashMap::from([(asked(1).key(), Seen::of(&asked(1), false))]);
        let lists = Lists::make_seen(
            vec![labelled, bot],
            &HashMap::new(),
            &seen,
            &HashMap::new(),
            at("12:00"),
        );
        let numbers = |pairs: &[(&str, &str)]| -> Vec<u64> {
            let narrow = Narrow {
                only: only(pairs),
                ..Narrow::default()
            };
            lists
                .narrowed(&narrow)
                .rows()
                .map(|item| item.pull.number)
                .collect()
        };
        assert_eq!(numbers(&[("label", "BUG")]), [1]);
        assert_eq!(numbers(&[("topic", "nope")]), Vec::<u64>::new());
        assert_eq!(numbers(&[("is", "bot")]), [2]);
        assert_eq!(
            numbers(&[("is", "changed")]),
            [1],
            "new to you counts as changed"
        );
        assert_eq!(lists.values("label"), ["bug"]);
    }

    fn on(number: u64, base: &str) -> crate::Pull {
        let mut pull = asked(number);
        pull.branch = format!("b{number}");
        pull.base = base.to_string();
        pull
    }

    #[test]
    fn pull_requests_on_one_another_are_a_stack() {
        use super::{Stack, stacks};
        let pulls = vec![on(3, "b2"), on(1, "main"), on(2, "b1"), on(9, "main")];
        let found = stacks(&pulls);
        let stack = |number: u64| found.get(&on(number, "").key()).cloned();
        let three = Stack {
            numbers: vec![1, 2, 3],
            position: 3,
            github: None,
            merged: vec![],
        };
        assert_eq!(stack(3), Some(three.clone()));
        assert_eq!(stack(1).map(|s| s.position), Some(1));
        assert_eq!(stack(9), None, "on its own");
        let forked = stacks(&[on(1, "main"), on(2, "b1"), on(4, "b1")]);
        let four = &forked[&on(4, "").key()];
        assert_eq!(
            (four.numbers.clone(), four.position),
            (vec![1, 4], 2),
            "a branch off the stack"
        );
        let looped = stacks(&[on(1, "b2"), on(2, "b1")]);
        assert_eq!(looped.len(), 2, "a loop of bases ends");
        let mut kept = on(12, "main");
        kept.github_stack = Some(crate::GithubStack {
            number: 7,
            url: "https://github.com/phin-tech/redpen/stack/7".to_string(),
            numbers: vec![10, 12, 14],
            merged: vec![10],
        });
        let github = &stacks(std::slice::from_ref(&kept))[&kept.key()];
        assert_eq!(
            github.describe(),
            "2 of 3 in stack 7 (1 merged)",
            "GitHub's says best"
        );
        assert_eq!(three.describe(), "3 of 3 in a stack, on #2");
        assert_eq!(stack(1).unwrap().describe(), "1 of 3 in a stack");
    }

    #[test]
    fn a_typed_mark_is_one_lowercase_word() {
        use super::mark_word;
        assert_eq!(
            mark_word("  Follow Up  later").as_deref(),
            Some("follow-up-later")
        );
        assert_eq!(mark_word("-\"Logged\"").as_deref(), Some("logged"));
        assert_eq!(mark_word("  "), None);
    }

    #[test]
    fn author_me_is_you_on_each_pull_requests_own_account() {
        use super::Narrow;
        let mut work = pull(1);
        work.viewer = "sam-work".to_string();
        work.author = "Sam-Work".to_string();
        let mut home = pull(2);
        home.account = 2;
        home.viewer = "sam-phinizy".to_string();
        home.author = "sam-phinizy".to_string();
        let mut theirs = asked(3);
        theirs.viewer = "sam-work".to_string();
        theirs.requested = vec![Reviewer::User("sam-work".to_string())];
        let lists = Lists::make_seen(
            vec![work, home, theirs],
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            at("12:00"),
        );
        let numbers = |query: &str| -> Vec<u64> {
            let mut numbers: Vec<u64> = lists
                .narrowed(&Narrow::parse(query))
                .rows()
                .map(|item| item.pull.number)
                .collect();
            numbers.sort();
            numbers
        };
        assert_eq!(numbers("author:me"), [1, 2]);
        assert_eq!(numbers("-author:me"), [3]);
        assert_eq!(numbers("author:ana"), [3], "a login is still a login");
    }

    #[test]
    fn a_mark_shows_on_its_row_and_narrows_the_lists() {
        use super::{Narrow, mark_said};
        let marks = HashMap::from([(
            asked(1).key(),
            vec!["waiting-for-author".to_string(), "logged".to_string()],
        )]);
        let lists = Lists::make_seen(
            vec![asked(1), asked(2)],
            &HashMap::new(),
            &HashMap::new(),
            &marks,
            at("12:00"),
        );
        assert_eq!(lists.review[0].marks, ["waiting-for-author", "logged"]);
        let logged: Vec<u64> = lists
            .narrowed(&Narrow::parse("mark:logged"))
            .rows()
            .map(|item| item.pull.number)
            .collect();
        assert_eq!(logged, [1], "any of its marks will do");
        let marked = Narrow::parse("mark:waiting-for-author");
        let numbers: Vec<u64> = lists
            .narrowed(&marked)
            .rows()
            .map(|item| item.pull.number)
            .collect();
        assert_eq!(numbers, [1]);
        let unmarked = Narrow::parse("-mark:waiting-for-author");
        let numbers: Vec<u64> = lists
            .narrowed(&unmarked)
            .rows()
            .map(|item| item.pull.number)
            .collect();
        assert_eq!(numbers, [2]);
        assert_eq!(mark_said("blocked"), "blocked");
        assert_eq!(lists.values("mark"), ["logged", "waiting-for-author"]);
    }

    #[test]
    fn the_filter_bar_offers_the_usual_marks_and_any_other_in_the_lists() {
        let marks = HashMap::from([
            (asked(1).key(), vec!["logged".to_string()]),
            (asked(2).key(), vec!["blocked".to_string()]),
        ]);
        let lists = Lists::make_seen(
            vec![asked(1), asked(2)],
            &HashMap::new(),
            &HashMap::new(),
            &marks,
            at("12:00"),
        );
        let offered: Vec<String> = lists.marks().into_iter().map(|(mark, _)| mark).collect();
        assert_eq!(
            offered,
            [
                "waiting-for-author",
                "waiting-on-review",
                "blocked",
                "needs-testing",
                "reviewed",
                "logged"
            ]
        );
        assert_eq!(
            Lists::default().marks().len(),
            super::MARKS.len(),
            "the usual ones, with nothing marked"
        );
    }

    #[test]
    fn sort_and_group_in_the_filter_arrange_the_lists_and_narrow_nothing() {
        let narrow = super::Narrow::parse("sort:-number group:org is:failing");
        assert_eq!(
            narrow.sort,
            Some(super::Sort {
                by: super::SortBy::Number,
                reversed: true
            })
        );
        assert_eq!(narrow.group, Some(super::Group::Org));
        assert_eq!(narrow.only, [("is".to_string(), "failing".to_string())]);
        let reversed = super::Narrow::parse("-sort:opened");
        assert!(reversed.sort.is_some_and(|sort| sort.reversed));
        assert!(reversed.not.is_empty());
        assert_eq!(super::Narrow::parse("sort:nonsense").sort, None);
    }

    #[test]
    fn a_list_sorted_by_number_and_grouped_by_author_keeps_that_order_under_each() {
        let mut one = asked(1);
        one.author = "zed".to_string();
        let mut two = asked(2);
        two.author = "ana".to_string();
        let mut three = asked(3);
        three.author = "zed".to_string();
        let lists = Lists::make(vec![one, two, three], &HashMap::new(), at("12:00"));
        let sort = Some(super::Sort {
            by: super::SortBy::Number,
            reversed: true,
        });
        let numbers =
            |lists: Lists| -> Vec<u64> { lists.rows().map(|item| item.pull.number).collect() };
        assert_eq!(
            numbers(lists.clone().arranged(sort, super::Group::Nothing)),
            [3, 2, 1]
        );
        assert_eq!(
            numbers(lists.arranged(sort, super::Group::Author)),
            [2, 3, 1]
        );
    }

    #[test]
    fn grouped_by_repository_each_list_keeps_its_order_within_a_repository() {
        let in_repo = |number: u64, repo: &str, opened: &str| {
            let mut pull = asked(number);
            pull.repo = repo.to_string();
            pull.opened = at(opened);
            pull
        };
        let pulls = vec![
            in_repo(1, "acme/web", "08:00"),
            in_repo(2, "acme/api", "09:00"),
            in_repo(3, "acme/web", "07:00"),
            in_repo(4, "Acme/API", "06:00"),
        ];
        let lists = Lists::make(pulls, &HashMap::new(), at("12:00"));
        let numbers = |lists: &Lists| -> Vec<u64> {
            lists.review.iter().map(|item| item.pull.number).collect()
        };
        assert_eq!(numbers(&lists), [4, 3, 1, 2], "longest waiting first");
        assert_eq!(
            numbers(&lists.grouped_by_repo()),
            [4, 2, 3, 1],
            "by repository, in any case, longest waiting first in each"
        );
    }

    #[test]
    fn what_has_waited_longest_comes_first() {
        let mut older = asked(2);
        older.opened = at("08:00");
        let lists = Lists::make(vec![asked(1), older], &HashMap::new(), at("12:00"));
        let numbers: Vec<_> = lists.review.iter().map(|item| item.pull.number).collect();
        assert_eq!(numbers, [2, 1]);
    }

    #[test]
    fn a_snooze_hides_until_its_time() {
        let lists = Lists::make(vec![asked(1)], &snoozed_until("13:00"), at("12:00"));
        assert_eq!((lists.review.len(), lists.held), (0, 1));
        let lists = Lists::make(vec![asked(1)], &snoozed_until("13:00"), at("13:00"));
        assert_eq!((lists.review.len(), lists.held), (1, 0));
    }

    #[test]
    fn anything_new_ends_a_hold() {
        let mut busier = asked(1);
        busier.activity = at("11:00");
        let lists = Lists::make(vec![busier], &snoozed_until("13:00"), at("12:00"));
        assert_eq!(lists.review.len(), 1);
    }

    #[test]
    fn moving_to_another_list_ends_a_hold() {
        let mut dismissed = HashMap::new();
        let mine = crate::Pull {
            author: "me".to_string(),
            checks: crate::Checks::Failing,
            ..pull(1)
        };
        dismissed.insert(
            mine.key(),
            Hold {
                until: None,
                since: at("10:00"),
                place: "your-move".to_string(),
            },
        );
        let lists = Lists::make(vec![mine.clone()], &dismissed, at("12:00"));
        assert_eq!(lists.held, 1);
        let passing = crate::Pull {
            checks: crate::Checks::Passing,
            ..mine
        };
        let lists = Lists::make(vec![passing], &dismissed, at("12:00"));
        assert_eq!(lists.waiting.len(), 1);
    }
}
