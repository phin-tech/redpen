//! Hooks: programs of your own that Red Pen runs when something happens on a pull request, such as appending it to a
//! worklog once you've reviewed it. They're listed in `hooks.toml`, beside the settings, and each is given the pull
//! request as JSON on its standard input.
//!
//! Your review happens on the Forge, so Red Pen learns of it at the next refresh: [`Watch`] compares each refresh
//! with what it noted before and says what's new. Marks, Snoozes and Dismisses happen in Red Pen, so they're news at
//! once.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pull::{Checks, Pull, Verdict};

/// Something that happened on a pull request, which a Hook can run on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// You reviewed it, with this verdict.
    Reviewed(Verdict),
    /// Your review was asked for by name.
    Requested,
    /// It has new commits or replies since your review.
    Returned,
    /// You put this mark on it.
    Marked(String),
    /// You took this mark off it.
    Unmarked(String),
    Snoozed(Timestamp),
    Dismissed,
}

/// Every event's name, as `on` in `hooks.toml` writes it, and what it means.
pub const EVENTS: [(&str, &str); 7] = [
    ("reviewed", "You reviewed a pull request"),
    ("requested", "Your review was asked for by name"),
    ("returned", "New commits or replies since your review"),
    ("marked", "You put a mark on a pull request"),
    ("unmarked", "You took a mark off a pull request"),
    ("snoozed", "You snoozed a pull request"),
    ("dismissed", "You dismissed a pull request"),
];

impl Event {
    pub fn name(&self) -> &'static str {
        match self {
            Event::Reviewed(_) => "reviewed",
            Event::Requested => "requested",
            Event::Returned => "returned",
            Event::Marked(_) => "marked",
            Event::Unmarked(_) => "unmarked",
            Event::Snoozed(_) => "snoozed",
            Event::Dismissed => "dismissed",
        }
    }
}

/// What Red Pen last noted of one pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Noted {
    /// Its list ([`crate::pull::Place::key`]), if it was in one.
    place: Option<&'static str>,
    /// When your latest review of it was.
    reviewed: Option<Timestamp>,
}

/// What Red Pen has noted of every pull request, to tell what's new at each refresh.
///
/// It remembers a pull request after it leaves an Account's answer, since a search can miss one for a refresh or two
/// (GitHub's lags behind a review), and it shouldn't be news twice when it comes back.
#[derive(Debug, Default)]
pub struct Watch {
    known: HashMap<String, Noted>,
    /// Since when each Account has been watched. A review older than that isn't news, even of a pull request Red Pen
    /// hasn't met, since it happened before Red Pen was looking.
    since: HashMap<i64, Timestamp>,
}

impl Watch {
    /// Starts watching `accounts` from `since`, with `pulls` as they were then, so none of them is news.
    pub fn start(&mut self, accounts: &[i64], pulls: &[Pull], since: Timestamp) {
        for account in accounts {
            self.since.insert(*account, since);
        }
        for pull in pulls {
            self.known.insert(pull.key(), noted(pull));
        }
    }

    /// What's new in `pulls`, the latest from `account`, since Red Pen last noted them. The first time an Account is
    /// seen, nothing is: Red Pen can't tell what's new until it knows what was there.
    pub fn news(&mut self, account: i64, pulls: &[Pull], now: Timestamp) -> Vec<(Event, Pull)> {
        let Some(&since) = self.since.get(&account) else {
            self.start(&[account], pulls, now);
            return vec![];
        };
        let mut news = vec![];
        for pull in pulls {
            let now_noted = noted(pull);
            let before = self.known.get(&pull.key());
            if let Some(review) = your_review(pull) {
                let new = match before {
                    Some(before) => before.reviewed != Some(review.at),
                    None => review.at > since,
                };
                if new {
                    news.push((Event::Reviewed(review.verdict), pull.clone()));
                }
            }
            let was = before.map(|before| before.place);
            if now_noted.place == Some("direct") && was != Some(Some("direct")) {
                news.push((Event::Requested, pull.clone()));
            }
            // One Red Pen hasn't met that's already a Return was reviewed before it was looking.
            if now_noted.place == Some("return") && was.is_some_and(|was| was != Some("return")) {
                news.push((Event::Returned, pull.clone()));
            }
            self.known.insert(pull.key(), now_noted);
        }
        news
    }
}

fn noted(pull: &Pull) -> Noted {
    Noted {
        place: pull.place().map(|place| place.key()),
        reviewed: your_review(pull).map(|review| review.at),
    }
}

fn your_review(pull: &Pull) -> Option<&crate::Review> {
    pull.reviews
        .iter()
        .find(|review| review.author.eq_ignore_ascii_case(&pull.viewer))
}

/// A program to run on one kind of event.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Hook {
    /// The event's name, from [`EVENTS`].
    pub on: String,
    /// A command line, run by your login shell, so `~`, arguments and your `PATH` work as in a terminal.
    pub run: String,
}

#[derive(Debug, thiserror::Error)]
pub enum HooksError {
    #[error("couldn't read {path}")]
    Read {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("{path} isn't a hooks file Red Pen can read")]
    Parse {
        path: String,
        #[source]
        source: toml::de::Error,
    },
}

#[derive(Debug, Default, Deserialize)]
struct HooksFile {
    #[serde(default)]
    hook: Vec<Hook>,
}

impl Hook {
    /// The hooks in `path`: none if there's no file there.
    pub fn load(path: &Path) -> Result<Vec<Hook>, HooksError> {
        let shown = || path.display().to_string();
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            Err(source) => {
                return Err(HooksError::Read {
                    path: shown(),
                    source,
                });
            }
        };
        let file: HooksFile = toml::from_str(&text).map_err(|source| HooksError::Parse {
            path: shown(),
            source,
        })?;
        Ok(file.hook)
    }

    /// Whether `on` names an event Red Pen has. One that doesn't never runs, which the log should say.
    pub fn knows_its_event(&self) -> bool {
        EVENTS.iter().any(|(name, _)| *name == self.on)
    }
}

fn verdict_name(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Approved => "approved",
        Verdict::ChangesRequested => "changes-requested",
        Verdict::Commented => "commented",
    }
}

fn checks_name(checks: Checks) -> &'static str {
    match checks {
        Checks::None => "none",
        Checks::Pending => "pending",
        Checks::Passing => "passing",
        Checks::Failing => "failing",
    }
}

/// What a hook is given on its standard input: the event, when Red Pen noticed it, what it says, the pull request,
/// and every mark on it now, after the event. Its own shape, not the cache's, so the cache can change without
/// breaking anyone's scripts.
pub fn payload(event: &Event, pull: &Pull, marks: &[String], at: Timestamp) -> Value {
    let mut payload = json!({
        "event": event.name(),
        "at": at.to_string(),
        "marks": marks,
        "pull": {
            "repo": pull.repo,
            "number": pull.number,
            "title": pull.title,
            "url": pull.url,
            "author": pull.author,
            "branch": pull.branch,
            "base": pull.base,
            "draft": pull.draft,
            "labels": pull.labels.iter().map(|label| &label.name).collect::<Vec<_>>(),
            "checks": checks_name(pull.checks),
            "opened": pull.opened.to_string(),
        },
    });
    if let (Some((key, value)), Some(object)) = (said(event), payload.as_object_mut()) {
        object.insert(key.to_string(), value);
    }
    payload
}

/// What the event itself says, beside the pull request: the verdict, the mark or when a Snooze ends.
fn said(event: &Event) -> Option<(&'static str, Value)> {
    match event {
        Event::Reviewed(verdict) => Some(("verdict", json!(verdict_name(*verdict)))),
        Event::Marked(mark) | Event::Unmarked(mark) => Some(("mark", json!(mark))),
        Event::Snoozed(until) => Some(("until", json!(until.to_string()))),
        Event::Requested | Event::Returned | Event::Dismissed => None,
    }
}

/// The same, less the details, as environment variables, for a hook that's a line or two of shell: `REDPEN_EVENT`,
/// the pull request's `REDPEN_REPO`, `REDPEN_NUMBER`, `REDPEN_TITLE`, `REDPEN_URL` and `REDPEN_AUTHOR`, its
/// `REDPEN_MARKS` with a space between each, and what the event says, as `REDPEN_VERDICT`, `REDPEN_MARK` or
/// `REDPEN_UNTIL`.
pub fn environment(event: &Event, pull: &Pull, marks: &[String]) -> Vec<(String, String)> {
    let mut variables = vec![
        ("REDPEN_EVENT".to_string(), event.name().to_string()),
        ("REDPEN_REPO".to_string(), pull.repo.clone()),
        ("REDPEN_NUMBER".to_string(), pull.number.to_string()),
        ("REDPEN_TITLE".to_string(), pull.title.clone()),
        ("REDPEN_URL".to_string(), pull.url.clone()),
        ("REDPEN_AUTHOR".to_string(), pull.author.clone()),
        ("REDPEN_MARKS".to_string(), marks.join(" ")),
    ];
    if let Some((key, value)) = said(event) {
        let value = value.as_str().unwrap_or_default().to_string();
        variables.push((format!("REDPEN_{}", key.to_uppercase()), value));
    }
    variables
}

#[cfg(test)]
mod tests {
    use super::{Event, Hook, Watch, environment, payload};
    use crate::pull::tests::{at, pull};
    use crate::{Label, Review, Reviewer, Verdict};

    fn asked(number: u64) -> crate::Pull {
        let mut asked = pull(number);
        asked.requested = vec![Reviewer::User("me".to_string())];
        asked
    }

    fn reviewed(number: u64, when: &str) -> crate::Pull {
        let mut reviewed = pull(number);
        reviewed.reviews = vec![Review {
            author: "me".to_string(),
            verdict: Verdict::Approved,
            at: at(when),
            commit: Some(reviewed.head.clone()),
        }];
        reviewed
    }

    fn names(news: &[(Event, crate::Pull)]) -> Vec<(String, u64)> {
        news.iter()
            .map(|(event, pull)| (event.name().to_string(), pull.number))
            .collect()
    }

    fn watching(pulls: &[crate::Pull]) -> Watch {
        let mut watch = Watch::default();
        watch.start(&[1], pulls, at("10:00"));
        watch
    }

    #[test]
    fn nothing_is_news_the_first_time_an_account_is_seen() {
        let mut watch = Watch::default();
        assert!(
            watch
                .news(1, &[asked(1), reviewed(2, "11:00")], at("12:00"))
                .is_empty()
        );
        assert!(
            watch
                .news(1, &[asked(1), reviewed(2, "11:00")], at("12:05"))
                .is_empty()
        );
    }

    #[test]
    fn your_review_is_news_once() {
        let mut watch = watching(&[asked(1)]);
        let news = watch.news(1, &[reviewed(1, "11:00")], at("11:03"));
        assert_eq!(news[0].0, Event::Reviewed(Verdict::Approved));
        assert!(
            watch
                .news(1, &[reviewed(1, "11:00")], at("11:06"))
                .is_empty()
        );
        assert_eq!(
            names(&watch.news(1, &[reviewed(1, "11:30")], at("11:33"))),
            [("reviewed".to_string(), 1)],
            "another review is news again"
        );
    }

    #[test]
    fn a_review_the_search_missed_for_a_while_is_still_news_once_it_shows() {
        let mut watch = watching(&[]);
        assert!(watch.news(1, &[], at("11:03")).is_empty());
        assert_eq!(
            names(&watch.news(1, &[reviewed(1, "11:00")], at("11:06"))),
            [("reviewed".to_string(), 1)]
        );
        assert!(
            watch.news(1, &[], at("11:09")).is_empty(),
            "gone from the search"
        );
        assert!(
            watch
                .news(1, &[reviewed(1, "11:00")], at("11:12"))
                .is_empty(),
            "and back is no news"
        );
    }

    #[test]
    fn a_review_from_before_red_pen_was_looking_is_no_news() {
        let mut watch = watching(&[]);
        assert!(
            watch
                .news(1, &[reviewed(1, "09:00")], at("11:00"))
                .is_empty()
        );
    }

    #[test]
    fn being_asked_by_name_is_news_whether_the_pull_is_new_or_known() {
        let mut watch = watching(&[pull(2)]);
        let news = watch.news(1, &[asked(1), asked(2)], at("11:00"));
        assert_eq!(
            names(&news),
            [("requested".to_string(), 1), ("requested".to_string(), 2)]
        );
        assert!(watch.news(1, &[asked(1), asked(2)], at("11:03")).is_empty());
    }

    #[test]
    fn new_commits_after_your_review_are_a_return() {
        let mut watch = watching(&[reviewed(1, "10:00")]);
        let mut pushed = reviewed(1, "10:00");
        pushed.head = "c".to_string();
        assert_eq!(
            names(&watch.news(1, &[pushed.clone()], at("11:00"))),
            [("returned".to_string(), 1)]
        );
        assert!(watch.news(1, &[pushed], at("11:03")).is_empty());
        let mut returned_already = reviewed(2, "09:00");
        returned_already.head = "c".to_string();
        assert!(
            watch.news(1, &[returned_already], at("11:06")).is_empty(),
            "already a Return when Red Pen met it"
        );
    }

    /// `value` with every object's keys in order, since whether serde_json keeps them as written depends on what
    /// else in the build asks it to.
    fn sorted(value: serde_json::Value) -> serde_json::Value {
        use serde_json::Value;
        match value {
            Value::Object(object) => {
                let mut entries: Vec<_> = object.into_iter().collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(
                    entries
                        .into_iter()
                        .map(|(key, value)| (key, sorted(value)))
                        .collect(),
                )
            }
            Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
            other => other,
        }
    }

    #[test]
    fn a_hook_is_given_the_pull_request_as_json() {
        let mut pull = reviewed(1, "11:00");
        pull.labels = vec![Label::new("bug", "d73a4a")];
        let marks = ["logged".to_string()];
        let given = payload(
            &Event::Reviewed(Verdict::Approved),
            &pull,
            &marks,
            at("11:03"),
        );
        insta::assert_snapshot!(serde_json::to_string_pretty(&sorted(given)).unwrap(), @r#"
        {
          "at": "2026-11-04T11:03:00Z",
          "event": "reviewed",
          "marks": [
            "logged"
          ],
          "pull": {
            "author": "ana",
            "base": "main",
            "branch": "branch-1",
            "checks": "passing",
            "draft": false,
            "labels": [
              "bug"
            ],
            "number": 1,
            "opened": "2026-11-04T09:00:00Z",
            "repo": "phin-tech/redpen",
            "title": "Pull 1",
            "url": "https://github.com/phin-tech/redpen/pull/1"
          },
          "verdict": "approved"
        }
        "#);
        let unmarked = payload(
            &Event::Unmarked("blocked".to_string()),
            &pull,
            &[],
            at("11:03"),
        );
        assert_eq!(
            (unmarked["event"].as_str(), unmarked["mark"].as_str()),
            (Some("unmarked"), Some("blocked"))
        );
        let snoozed = payload(&Event::Snoozed(at("15:00")), &pull, &[], at("11:03"));
        assert_eq!(snoozed["until"], "2026-11-04T15:00:00Z");
        let shell: Vec<String> = environment(&Event::Dismissed, &pull, &marks)
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        assert_eq!(shell[0], "REDPEN_EVENT=dismissed");
        assert_eq!(shell[3], "REDPEN_TITLE=Pull 1");
        assert_eq!(shell[6], "REDPEN_MARKS=logged");
        let verdict = environment(&Event::Reviewed(Verdict::ChangesRequested), &pull, &[]);
        assert_eq!(
            verdict.last().unwrap(),
            &(
                "REDPEN_VERDICT".to_string(),
                "changes-requested".to_string()
            )
        );
        let marked = environment(&Event::Marked("reviewed".to_string()), &pull, &[]);
        assert_eq!(
            marked.last().unwrap(),
            &("REDPEN_MARK".to_string(), "reviewed".to_string())
        );
    }

    #[test]
    fn hooks_are_read_from_their_file() {
        let folder = std::env::temp_dir().join(format!("hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("hooks.toml");
        assert_eq!(Hook::load(&path).unwrap(), [], "no file, no hooks");
        std::fs::write(
            &path,
            "[[hook]]\non = \"reviewed\"\nrun = \"~/bin/worklog\"\n\n[[hook]]\non = \"merged\"\nrun = \"true\"\n",
        )
        .unwrap();
        let hooks = Hook::load(&path).unwrap();
        assert_eq!(hooks[0].run, "~/bin/worklog");
        assert!(hooks[0].knows_its_event());
        assert!(!hooks[1].knows_its_event(), "not an event Red Pen has");
        std::fs::write(&path, "[[hook]]\non = 3\n").unwrap();
        let error = Hook::load(&path).unwrap_err();
        assert!(
            error
                .to_string()
                .ends_with("isn't a hooks file Red Pen can read")
        );
    }
}
