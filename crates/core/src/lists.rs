//! The Review Queue and Your Pulls, made from every Account's pull requests, less what's Snoozed or Dismissed.

use std::collections::HashMap;

use jiff::{Timestamp, ToSpan as _, Zoned, civil::Weekday};

use crate::pull::{Move, Place, Pull, Waiting, Yours};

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
        let mut lists = Lists::default();
        let mut seen = std::collections::HashSet::new();
        for pull in pulls {
            // Two Accounts can see the same pull request; the first one wins.
            if !seen.insert((pull.url.clone(), pull.account)) {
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
            into.push(Item { pull, place });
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

/// What the filter bar narrows the lists to. Within each, any value will do; across them, all must.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Narrow {
    pub repos: Vec<String>,
    pub authors: Vec<String>,
    pub labels: Vec<String>,
    /// The repository's topics.
    pub topics: Vec<String>,
    /// [`IS`] values.
    pub is: Vec<String>,
    /// Words to find in the title, repository, author or branch.
    pub text: String,
}

/// What `is:` can say of a pull request, and what each means.
pub const IS: [(&str, &str); 12] = [
    ("direct", "Asked of you by name"),
    ("return", "New since your review"),
    ("team", "Asked of a team you're on"),
    ("mine", "Yours"),
    ("your-move", "Waiting on you"),
    ("waiting", "Waiting on others"),
    ("draft", "A draft"),
    ("following", "In a repository you follow"),
    ("failing", "Checks failing"),
    ("pending", "Checks running"),
    ("passing", "Checks passing"),
    ("conflicts", "Conflicts with its base"),
];

impl Narrow {
    pub fn is_empty(&self) -> bool {
        self.repos.is_empty()
            && self.authors.is_empty()
            && self.labels.is_empty()
            && self.topics.is_empty()
            && self.is.is_empty()
            && self.text.trim().is_empty()
    }

    fn is(&self, item: &Item, what: &str) -> bool {
        let pull = &item.pull;
        match what {
            "direct" => item.place == Place::Review(Waiting::Direct),
            "return" => item.place == Place::Review(Waiting::Return),
            "team" => matches!(item.place, Place::Review(Waiting::Team(_))),
            "mine" => matches!(item.place, Place::Yours(_)),
            "your-move" => matches!(item.place, Place::Yours(Yours::YourMove(_))),
            "waiting" => item.place == Place::Yours(Yours::WaitingOnOthers),
            "draft" => pull.draft,
            "following" => item.place == Place::Following,
            "failing" => pull.checks == crate::Checks::Failing,
            "pending" => pull.checks == crate::Checks::Pending,
            "passing" => pull.checks == crate::Checks::Passing,
            "conflicts" => pull.conflicts,
            _ => false,
        }
    }

    pub fn keeps(&self, item: &Item) -> bool {
        let pull = &item.pull;
        let any = |values: &[String], test: &dyn Fn(&str) -> bool| {
            values.is_empty() || values.iter().any(|value| test(value))
        };
        let words = self.text.to_lowercase();
        let haystack = format!(
            "{} {} {} {} #{}",
            pull.title, pull.repo, pull.author, pull.branch, pull.number
        )
        .to_lowercase();
        any(&self.repos, &|repo| repo.eq_ignore_ascii_case(&pull.repo))
            && any(&self.authors, &|author| {
                author.eq_ignore_ascii_case(&pull.author)
            })
            && any(&self.labels, &|label| {
                pull.labels
                    .iter()
                    .any(|on| on.name.eq_ignore_ascii_case(label))
            })
            && any(&self.topics, &|topic| {
                pull.topics.iter().any(|on| on.eq_ignore_ascii_case(topic))
            })
            && any(&self.is, &|what| self.is(item, what))
            && words.split_whitespace().all(|word| haystack.contains(word))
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

    #[test]
    fn narrowing_keeps_any_value_of_a_kind_and_every_kind() {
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
            repos: vec!["phin-tech/redpen".to_string(), "nope/nope".to_string()],
            ..Narrow::default()
        };
        assert_eq!(numbers(&repo), [1, 3]);
        let failing_here = Narrow {
            is: vec!["failing".to_string()],
            ..repo
        };
        assert_eq!(numbers(&failing_here), [3]);
        let words = Narrow {
            text: "AUDIT acme".to_string(),
            ..Narrow::default()
        };
        assert_eq!(numbers(&words), [2]);
        assert_eq!(lists.values("repo"), ["acme/api", "phin-tech/redpen"]);
        assert_eq!(numbers(&Narrow::default()), [1, 2, 3]);
    }

    #[test]
    fn narrowing_by_label_and_topic() {
        use super::Narrow;
        let mut labelled = asked(1);
        labelled.labels = vec![crate::Label::new("bug", "d73a4a")];
        labelled.topics = vec!["workflows".to_string()];
        let lists = Lists::make(vec![labelled, asked(2)], &HashMap::new(), at("12:00"));
        let numbers = |narrow: &Narrow| -> Vec<u64> {
            lists
                .narrowed(narrow)
                .rows()
                .map(|item| item.pull.number)
                .collect()
        };
        let bug = Narrow {
            labels: vec!["BUG".to_string()],
            ..Narrow::default()
        };
        assert_eq!(numbers(&bug), [1]);
        let topic = Narrow {
            topics: vec!["nope".to_string()],
            ..Narrow::default()
        };
        assert_eq!(numbers(&topic), Vec::<u64>::new());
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
