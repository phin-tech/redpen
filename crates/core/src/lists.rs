//! The Review Queue and Your Pulls, made from every Account's pull requests, less what's Snoozed or Dismissed.

use std::collections::HashMap;

use jiff::{Timestamp, ToSpan as _, Zoned, civil::Weekday};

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
}

impl Item {
    /// What's worth knowing at a glance, beside the title.
    pub fn status(&self) -> String {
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
            Place::Following => format!("from {}", self.pull.author),
        }
    }
}

/// Every list, in the order they're shown.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Lists {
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
    Review,
    Team,
    YourMove,
    Waiting,
    Drafts,
    Following,
}

impl Section {
    pub const ALL: [Section; 6] = [
        Section::Review,
        Section::Team,
        Section::YourMove,
        Section::Waiting,
        Section::Drafts,
        Section::Following,
    ];

    pub fn title(self) -> &'static str {
        match self {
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
        Lists::make_seen(pulls, holds, &HashMap::new(), now)
    }

    /// The lists, each row saying what's changed on it since `seen`, by `Pull::key`.
    pub fn make_seen(
        pulls: Vec<Pull>,
        holds: &HashMap<String, Hold>,
        seen: &HashMap<String, Seen>,
        now: Timestamp,
    ) -> Lists {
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
                Place::Following => &mut lists.following,
            };
            let changes = changes(&pull, seen.get(&pull.key()));
            into.push(Item {
                pull,
                place,
                changes,
            });
        }
        // What's waited longest on you comes first; your own, most recently active first.
        for list in [&mut lists.review, &mut lists.team] {
            list.sort_by_key(|item| item.pull.opened);
        }
        for list in [
            &mut lists.your_move,
            &mut lists.waiting,
            &mut lists.drafts,
            &mut lists.following,
        ] {
            list.sort_by_key(|item| std::cmp::Reverse(item.pull.activity));
        }
        lists
    }

    pub fn section(&self, section: Section) -> &[Item] {
        match section {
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

/// What the filter bar narrows the lists to. Of the values given for one key (`repo`, `author`, `label`, `topic`,
/// `is`) any will do, and every key must be met; none of the values left out may be.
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
}

/// What `is:` can say of a pull request, and what each means.
pub const IS: [(&str, &str); 14] = [
    ("direct", "Asked of you by name"),
    ("return", "New since your review"),
    ("team", "Asked of a team you're on"),
    ("mine", "Yours"),
    ("your-move", "Waiting on you"),
    ("waiting", "Waiting on others"),
    ("draft", "A draft"),
    ("following", "In a repository you follow"),
    ("changed", "Changed since you looked"),
    ("bot", "Opened by a bot"),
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

    /// What a filter written as text says, as the filter bar reads it: `repo:x` (or `in:x`), `author:x` (or
    /// `from:x`), `label:x` (or `+x`), `topic:x`, `is:x`; a `-`, `!` or `NOT` before one leaves it out; other words
    /// are searched for, and a quoted phrase stays together.
    pub fn parse(text: &str) -> Narrow {
        let mut narrow = Narrow::default();
        let mut not = false;
        let mut rest = text.trim();
        while !rest.is_empty() {
            let (negated, quoted) = match rest.strip_prefix(['-', '!']) {
                Some(after) if after.starts_with('"') => (true, true),
                _ => (false, rest.starts_with('"')),
            };
            let (negated, word, after) = if quoted {
                let inner = rest.trim_start_matches(['-', '!']).trim_start_matches('"');
                let end = inner.find('"').unwrap_or(inner.len());
                (
                    negated,
                    inner[..end].to_string(),
                    inner.get(end + 1..).unwrap_or(""),
                )
            } else {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let word = &rest[..end];
                match word.strip_prefix(['-', '!']) {
                    Some(bare) if !bare.is_empty() => (true, bare.to_string(), &rest[end..]),
                    _ => (false, word.to_string(), &rest[end..]),
                }
            };
            rest = after.trim_start();
            if word == "NOT" && !negated && !quoted {
                not = true;
                continue;
            }
            let negated = negated || std::mem::take(&mut not);
            let filter = if quoted {
                None
            } else if let Some(label) = word.strip_prefix('+') {
                Some(("label", label.to_string()))
            } else {
                word.split_once(':').and_then(|(key, value)| {
                    let key = match key.to_lowercase().as_str() {
                        "repo" | "in" => "repo",
                        "author" | "from" => "author",
                        "label" => "label",
                        "topic" => "topic",
                        "is" => "is",
                        _ => return None,
                    };
                    (!value.is_empty()).then(|| (key, value.to_string()))
                })
            };
            match filter {
                Some((key, value)) if negated => narrow.not.push((key.to_string(), value)),
                Some((key, value)) => narrow.only.push((key.to_string(), value)),
                None if word.trim().is_empty() => {}
                None if negated => narrow.excluded.push(word.to_lowercase()),
                None => narrow.words.push(word.to_lowercase()),
            }
        }
        narrow
    }

    /// Whether `item` has `value` for `key`.
    fn has(item: &Item, key: &str, value: &str) -> bool {
        let pull = &item.pull;
        let same = |a: &str| a.eq_ignore_ascii_case(value);
        match key {
            "repo" => same(&pull.repo),
            "author" => same(&pull.author),
            "label" => pull.labels.iter().any(|label| same(&label.name)),
            "topic" => pull.topics.iter().any(|topic| same(topic)),
            "is" => match value {
                "direct" => item.place == Place::Review(Waiting::Direct),
                "return" => item.place == Place::Review(Waiting::Return),
                "team" => matches!(item.place, Place::Review(Waiting::Team(_))),
                "mine" => matches!(item.place, Place::Yours(_)),
                "your-move" => matches!(item.place, Place::Yours(Yours::YourMove(_))),
                "waiting" => item.place == Place::Yours(Yours::WaitingOnOthers),
                "draft" => pull.draft,
                "following" => item.place == Place::Following,
                "changed" => !item.changes.is_empty(),
                "bot" => pull.bot,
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
            review: keep(&self.review),
            team: keep(&self.team),
            your_move: keep(&self.your_move),
            waiting: keep(&self.waiting),
            drafts: keep(&self.drafts),
            following: keep(&self.following),
            held: self.held,
        }
    }

    /// Every value of `key` (`repo`, `author`, `label` or `topic`) in the lists, sorted, for the filter bar to offer.
    pub fn values(&self, key: &str) -> Vec<String> {
        let mut values: Vec<String> = self
            .rows()
            .flat_map(|item| -> Vec<String> {
                let pull = &item.pull;
                match key {
                    "repo" => vec![pull.repo.clone()],
                    "author" => vec![pull.author.clone()],
                    "label" => pull.labels.iter().map(|label| label.name.clone()).collect(),
                    "topic" => pull.topics.clone(),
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
        let lists = Lists::make_seen(vec![labelled, bot], &HashMap::new(), &seen, at("12:00"));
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
