//! The lists as the filter narrows, sorts and groups them, the Saved Searches, and repositories kept out of the lists.
//! What a filter means is the core's (`Narrow`, `Lists::arranged`); the app only joins the words it's given back.

use std::collections::HashMap;

use jiff::civil::Date;
use jiff::{Timestamp, Zoned};
use redpen_core::{
    ExcludeFor, GROUPS, Group, IS, Lists, ME, Narrow, SORTS, Section, Settings, filter_kinds,
};
use typecase_dates::{Moment, resolve_date};
use typecase_query::Filters;

use crate::queue::{QueueSection, row};
use crate::settings::ExcludedRepo;
use crate::{Core, FfiError};

/// One filter of the filter text, as the search field shows it as a token.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FilterToken {
    pub key: String,
    pub value: String,
    /// Leaves out what has it (`-repo:x`).
    pub negated: bool,
    /// As it's written back into a filter: `-label:"needs review"`.
    pub text: String,
}

/// Filter text read: its filters, and the words left to search for.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReadFilter {
    pub tokens: Vec<FilterToken>,
    pub text: String,
}

/// Something the search field offers as it's typed in: a repository, an author, a label, a state, an order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FilterSuggestion {
    pub key: String,
    pub value: String,
    /// What it's called in the list of suggestions.
    pub label: String,
    /// As it's written in a filter.
    pub text: String,
}

/// A Saved Search, with how many pull requests it finds now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SavedSearchRow {
    pub name: String,
    pub query: String,
    pub count: u32,
}

/// How long to keep a repository out of the lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ExcludeSpan {
    Day,
    Week,
    Month,
    Good,
    /// Until a time chosen, in seconds since 1970.
    Until {
        at: i64,
    },
}

/// What `text` says, as the GPUI app's filter bar reads it: each filter a token, and the words left over.
#[uniffi::export]
pub fn read_filter(text: String) -> ReadFilter {
    let filters = Filters::from_query(&text, &filter_kinds());
    ReadFilter {
        tokens: filters
            .pills
            .iter()
            .map(|pill| FilterToken {
                key: pill.key.clone(),
                value: pill.value.clone(),
                negated: pill.negated,
                text: Filters::new(vec![pill.clone()], "").query(),
            })
            .collect(),
        text: filters.text,
    }
}

/// When a time typed as Red Pen's date prompt reads it (`fri 3pm`, `+2h`, `next mon`, `2026-12-24`) is, in seconds
/// since 1970: a day alone is nine that morning. None if it can't be read or has gone by.
#[uniffi::export]
pub fn read_when(text: String) -> Option<i64> {
    when(&text, &Zoned::now()).map(Timestamp::as_second)
}

/// The hour a day chosen without a time starts at, as Tomorrow and Monday's Snoozes do.
const MORNING: i64 = 9;

/// `text` read at `now`, as the GPUI app's `when.rs` turns the prompt's `Moment` into a time.
fn when(text: &str, now: &Zoned) -> Option<Timestamp> {
    let from = Moment {
        year: i64::from(now.year()),
        month: i64::from(now.month()),
        day: i64::from(now.day()),
        time: Some((i64::from(now.hour()), i64::from(now.minute()))),
    };
    let chosen = resolve_date(text.trim(), from, from)?;
    let (hour, minute) = chosen.time.unwrap_or((MORNING, 0));
    let at = Date::new(
        i16::try_from(chosen.year).ok()?,
        i8::try_from(chosen.month).ok()?,
        i8::try_from(chosen.day).ok()?,
    )
    .ok()?
    .at(i8::try_from(hour).ok()?, i8::try_from(minute).ok()?, 0, 0)
    .to_zoned(now.time_zone().clone())
    .ok()?
    .timestamp();
    (at > now.timestamp()).then_some(at)
}

/// Each list with something in it, a section for each heading the lists are grouped under.
fn sections(lists: &Lists, group: Group, findings: &HashMap<String, usize>) -> Vec<QueueSection> {
    let mut sections = Vec::new();
    for section in Section::ALL {
        let mut current: Option<QueueSection> = None;
        for item in lists.section(section) {
            let heading = group.of(item);
            let same = current.as_ref().is_some_and(|current| {
                current.group.as_deref().map(str::to_lowercase)
                    == heading.as_deref().map(str::to_lowercase)
            });
            if !same {
                sections.extend(current.take());
                current = Some(QueueSection {
                    kind: section.into(),
                    title: section.title().to_string(),
                    group: heading,
                    pulls: Vec::new(),
                });
            }
            let found = findings.get(&item.pull.key()).copied().unwrap_or(0);
            if let Some(current) = current.as_mut() {
                current
                    .pulls
                    .push(row(item, u32::try_from(found).unwrap_or(u32::MAX)));
            }
        }
        sections.extend(current);
    }
    sections
}

/// What a pull request can be suggested by for `key`, as the filter writes it.
fn suggestion(key: &str, value: &str, label: &str) -> FilterSuggestion {
    let pill = typecase_query::Filter::new(key, value);
    FilterSuggestion {
        key: key.to_string(),
        value: value.to_string(),
        label: label.to_string(),
        text: Filters::new(vec![pill], "").query(),
    }
}

fn excluded_repo(excluded: &redpen_core::Excluded) -> ExcludedRepo {
    ExcludedRepo {
        repo: excluded.repo.clone(),
        until: excluded.until.map(Timestamp::as_second),
    }
}

impl Core {
    /// The lists as they're shown, from what Red Pen last fetched: a removed Account's pull requests and those of
    /// repositories excluded, or outside the ones the lists are limited to, left out as the GPUI app leaves them.
    fn shown(&self, settings: &Settings) -> Result<(Lists, HashMap<String, usize>), FfiError> {
        let now = Timestamp::now();
        let database = self.database();
        let accounts: Vec<i64> = database
            .accounts()?
            .iter()
            .map(|account| account.id)
            .collect();
        let mut pulls = database.cached_pulls()?;
        // One you picked or follow is yours to see, so a limit lets it through; an Exclude still keeps it out.
        pulls.retain(|pull| {
            accounts.contains(&pull.account)
                && !settings.leaves_out(&pull.repo, pull.picked || pull.followed, now)
        });
        crate::picks::settle_closed(&mut pulls, &self.pick_states());
        let lists = Lists::make_seen(
            pulls,
            &database.holds()?,
            &database.seen()?,
            &database.marks()?,
            now,
        );
        Ok((lists, database.open_findings()?))
    }
}

#[uniffi::export]
impl Core {
    /// The lists `filter` narrows them to, in its `sort:` order and under its `group:` headings (or, with none, by
    /// repository if the settings say so). An empty filter is every list as it's shown.
    pub fn load_lists(&self, filter: String) -> Result<Vec<QueueSection>, FfiError> {
        let settings = Settings::load(&self.settings_file());
        let narrow = Narrow::parse(&filter);
        let group = narrow.group.unwrap_or(if settings.group_by_repo {
            Group::Repo
        } else {
            Group::Nothing
        });
        let (lists, findings) = self.shown(&settings)?;
        // Arranged even with nothing narrowed, since `sort:` and `group:` alone leave the narrowing empty.
        let lists = lists.narrowed(&narrow).arranged(narrow.sort, group);
        let mut sections = sections(&lists, group, &findings);
        crate::picks::show_states(&mut sections, &self.pick_states());
        Ok(sections)
    }

    /// What the search field offers: the repositories, organizations, authors, labels, topics and marks in the lists,
    /// then each state, order and grouping.
    pub fn filter_suggestions(&self) -> Result<Vec<FilterSuggestion>, FfiError> {
        let settings = Settings::load(&self.settings_file());
        let (lists, _) = self.shown(&settings)?;
        let mut offered = Vec::new();
        for key in ["repo", "org", "author", "label", "topic"] {
            offered.extend(
                lists
                    .values(key)
                    .iter()
                    .map(|value| suggestion(key, value, value)),
            );
        }
        offered.push(suggestion("author", ME, "You"));
        offered.extend(
            lists
                .marks()
                .iter()
                .map(|(mark, said)| suggestion("mark", mark, said)),
        );
        offered.extend(IS.iter().map(|(value, said)| suggestion("is", value, said)));
        offered.extend(
            SORTS
                .iter()
                .map(|(value, said)| suggestion("sort", value, said)),
        );
        offered.extend(
            GROUPS
                .iter()
                .map(|(value, said)| suggestion("group", value, said)),
        );
        Ok(offered)
    }

    /// Whether the lists are grouped by repository when a filter doesn't say (View › Group by Repository).
    pub fn groups_by_repo(&self) -> bool {
        Settings::load(&self.settings_file()).group_by_repo
    }

    pub fn set_group_by_repo(&self, grouped: bool) -> Result<(), FfiError> {
        let mut settings = Settings::load(&self.settings_file());
        settings.group_by_repo = grouped;
        self.write_settings(&settings)
    }

    /// The Saved Searches in their order, each with how many pull requests it finds in the lists now.
    pub fn saved_searches(&self) -> Result<Vec<SavedSearchRow>, FfiError> {
        let settings = Settings::load(&self.settings_file());
        let (lists, _) = self.shown(&settings)?;
        Ok(settings
            .searches
            .iter()
            .map(|search| {
                let narrow = Narrow::parse(&search.query);
                let count = lists.rows().filter(|item| narrow.keeps(item)).count();
                SavedSearchRow {
                    name: search.name.clone(),
                    query: search.query.clone(),
                    count: u32::try_from(count).unwrap_or(u32::MAX),
                }
            })
            .collect())
    }

    /// Keeps `query` as a Saved Search called `name`, in place of one already called that.
    pub fn save_search(&self, name: String, query: String) -> Result<(), FfiError> {
        if name.trim().is_empty() {
            return Err(FfiError::Other("A Saved Search needs a name.".into()));
        }
        let mut settings = Settings::load(&self.settings_file());
        settings.save_search(&name, &query);
        self.write_settings(&settings)
    }

    /// Forgets the Saved Search called `name`.
    pub fn delete_search(&self, name: String) -> Result<(), FfiError> {
        let mut settings = Settings::load(&self.settings_file());
        settings
            .searches
            .retain(|search| !search.name.eq_ignore_ascii_case(name.trim()));
        self.write_settings(&settings)
    }

    /// Keeps `repo`'s pull requests out of the lists for `span`, returning how it was excluded before, if it was, for
    /// Undo to put back.
    pub fn exclude_repository(
        &self,
        repo: String,
        span: ExcludeSpan,
    ) -> Result<Option<ExcludedRepo>, FfiError> {
        let now = Zoned::now();
        let until = match span {
            ExcludeSpan::Day => ExcludeFor::Day.until(&now),
            ExcludeSpan::Week => ExcludeFor::Week.until(&now),
            ExcludeSpan::Month => ExcludeFor::Month.until(&now),
            ExcludeSpan::Good => ExcludeFor::Good.until(&now),
            ExcludeSpan::Until { at } => {
                let at = Timestamp::from_second(at)
                    .map_err(|error| FfiError::Other(format!("{error}")))?;
                if at <= now.timestamp() {
                    return Err(FfiError::Other("That time’s already gone.".into()));
                }
                Some(at)
            }
        };
        let mut settings = Settings::load(&self.settings_file());
        let before = settings
            .excluded
            .iter()
            .find(|kept| {
                kept.repo.eq_ignore_ascii_case(&repo)
                    && kept.until.is_none_or(|until| now.timestamp() < until)
            })
            .map(excluded_repo);
        settings.exclude(&repo, until, now.timestamp());
        self.write_settings(&settings)?;
        Ok(before)
    }

    /// Limits the lists to `repos` (each `owner/name` or `owner/*`; none for every repository), returning the ones
    /// they were limited to before, for Undo.
    pub fn limit_to_repositories(&self, repos: Vec<String>) -> Result<Vec<String>, FfiError> {
        let mut settings = Settings::load(&self.settings_file());
        let before = std::mem::replace(
            &mut settings.limited_to,
            repos
                .iter()
                .map(|repo| repo.trim().to_string())
                .filter(|repo| !repo.is_empty())
                .collect(),
        );
        self.write_settings(&settings)?;
        Ok(before)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use redpen_core::database::Database;
    use redpen_core::{Forge, Label, Reviewer, TokenSource};

    use jiff::ToSpan as _;
    use redpen_core::mark_said;

    use super::*;

    /// A month on, for an Exclude that's still in force.
    fn month_on() -> i64 {
        (Timestamp::now() + 720.hours()).as_second()
    }

    /// A Core over a folder of its own, since tests run at once and each writes its settings file.
    fn core_with(settings: &str) -> Core {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let folder = std::env::temp_dir().join(format!(
            "redpen-ffi-lists-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("settings.toml"), settings).unwrap();
        Core::over(Database::in_memory().unwrap(), folder)
    }

    fn pull(account: i64, repo: &str, number: u64, author: &str) -> redpen_core::Pull {
        let at: Timestamp = "2026-11-04T09:00:00Z".parse().unwrap();
        redpen_core::Pull {
            account,
            viewer: "me".into(),
            repo: repo.into(),
            number,
            title: format!("Change {number}"),
            body: String::new(),
            branch: format!("b{number}"),
            base: "main".into(),
            url: format!("https://github.com/{repo}/pull/{number}"),
            author: author.into(),
            draft: false,
            opened: at + (number as i64).hours(),
            activity: at,
            head: "h".into(),
            last_commit_at: Some(at),
            last_reply: None,
            // Asked of you, so each is in the Review Queue.
            requested: vec![Reviewer::User("me".into())],
            reviews: vec![],
            checks: redpen_core::Checks::Passing,
            conflicts: false,
            followed: false,
            picked: false,
            labels: vec![],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
            merge: redpen_core::Merge::Unknown,
        }
    }

    /// A Core whose lists are four pull requests in two repositories.
    fn core_with_pulls(settings: &str) -> Core {
        let core = core_with(settings);
        let account = core
            .database()
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        let mut labelled = pull(account, "acme/api", 3, "carol");
        labelled.labels = vec![Label::new("bug", "d73a4a")];
        let mut followed = pull(account, "zeta/docs", 4, "dan");
        followed.requested = vec![];
        followed.followed = true;
        let pulls = [
            pull(account, "acme/web", 1, "alice"),
            pull(account, "acme/web", 2, "bob"),
            labelled,
            followed,
        ];
        core.database().cache_pulls(account, &pulls).unwrap();
        core
    }

    fn numbers(sections: &[QueueSection]) -> Vec<u64> {
        sections
            .iter()
            .flat_map(|section| section.pulls.iter().map(|pull| pull.number))
            .collect()
    }

    #[test]
    fn filter_text_is_read_into_tokens_and_the_words_left() {
        let read = read_filter("repo:acme/web -author:bob +bug \"needs care\" fix".into());
        let texts: Vec<&str> = read
            .tokens
            .iter()
            .map(|token| token.text.as_str())
            .collect();
        assert_eq!(texts, ["repo:acme/web", "-author:bob", "label:bug"]);
        assert!(read.tokens[1].negated);
        assert_eq!(read.text, "\"needs care\" fix");
    }

    #[test]
    fn a_typed_time_is_read_as_the_date_prompt_reads_it_and_one_gone_by_is_none() {
        let now: Zoned = "2026-11-04T15:20[America/New_York]".parse().unwrap();
        let shown = |typed: &str| {
            when(typed, &now).map(|at| {
                at.to_zoned(now.time_zone().clone())
                    .strftime("%a %-d %b %H:%M")
                    .to_string()
            })
        };
        assert_eq!(shown("fri 3pm").as_deref(), Some("Fri 6 Nov 15:00"));
        assert_eq!(shown("fri").as_deref(), Some("Fri 6 Nov 09:00"));
        assert_eq!(shown("+2h").as_deref(), Some("Wed 4 Nov 17:20"));
        assert_eq!(shown("2026-11-01"), None, "gone by");
        assert_eq!(shown("not a time"), None);
        assert!(read_when("+1d".into()).is_some());
    }

    #[test]
    fn the_lists_are_narrowed_by_the_cores_reading_of_the_filter() {
        let core = core_with_pulls("");
        assert_eq!(
            numbers(&core.load_lists(String::new()).unwrap()),
            [1, 2, 3, 4]
        );
        assert_eq!(
            numbers(&core.load_lists("repo:acme/web".into()).unwrap()),
            [1, 2]
        );
        assert_eq!(
            numbers(&core.load_lists("-author:bob".into()).unwrap()),
            [1, 3, 4]
        );
        assert_eq!(numbers(&core.load_lists("label:bug".into()).unwrap()), [3]);
        assert_eq!(
            numbers(&core.load_lists("is:following".into()).unwrap()),
            [4]
        );
        assert_eq!(
            numbers(&core.load_lists("Change -2".into()).unwrap()),
            [1, 3, 4]
        );
    }

    #[test]
    fn sort_orders_each_list_and_group_puts_it_under_headings() {
        let core = core_with_pulls("");
        assert_eq!(
            numbers(&core.load_lists("is:direct -sort:number".into()).unwrap()),
            [3, 2, 1]
        );
        let grouped = core.load_lists("is:direct group:repo".into()).unwrap();
        let headings: Vec<(String, usize)> = grouped
            .iter()
            .map(|section| (section.group.clone().unwrap(), section.pulls.len()))
            .collect();
        assert_eq!(
            headings,
            [("acme/api".to_string(), 1), ("acme/web".to_string(), 2)]
        );
        assert!(core.load_lists(String::new()).unwrap()[0].group.is_none());
    }

    #[test]
    fn with_no_group_in_the_filter_the_lists_group_by_repository_if_the_settings_say_so() {
        let core = core_with_pulls("");
        core.set_group_by_repo(true).unwrap();
        assert!(core.groups_by_repo());
        let review = core.load_lists("is:direct".into()).unwrap();
        assert_eq!(review.len(), 2);
        assert_eq!(review[0].group.as_deref(), Some("acme/api"));
        let flat = core.load_lists("is:direct group:none".into()).unwrap();
        assert_eq!(flat.len(), 1);
    }

    #[test]
    fn suggestions_offer_what_is_in_the_lists_and_every_state() {
        let core = core_with_pulls("");
        let offered = core.filter_suggestions().unwrap();
        let has = |text: &str| offered.iter().any(|offer| offer.text == text);
        assert!(has("repo:acme/web"));
        assert!(has("org:zeta"));
        assert!(has("author:carol"));
        assert!(has("label:bug"));
        assert!(has("is:failing"));
        assert!(has("sort:updated"));
        assert!(has("group:repo"));
        let mark = offered.iter().find(|offer| offer.key == "mark").unwrap();
        assert_eq!(mark.label, mark_said(&mark.value));
    }

    #[test]
    fn saved_searches_are_kept_in_the_settings_with_what_they_find_now() {
        let core = core_with_pulls("hotkey = \"ctrl+Space\"\n");
        core.save_search("Web".into(), "repo:acme/web".into())
            .unwrap();
        core.save_search("Bugs".into(), "label:bug".into()).unwrap();
        core.save_search("web".into(), "repo:acme/web -author:bob".into())
            .unwrap();
        let searches = core.saved_searches().unwrap();
        let shown: Vec<(&str, u32)> = searches
            .iter()
            .map(|search| (search.name.as_str(), search.count))
            .collect();
        assert_eq!(
            shown,
            [("web", 1), ("Bugs", 1)],
            "saved again by name, in place"
        );
        core.delete_search("WEB".into()).unwrap();
        assert_eq!(core.saved_searches().unwrap().len(), 1);
        let text = std::fs::read_to_string(core.settings_file()).unwrap();
        assert!(text.contains("hotkey"), "{text}");
        assert!(core.save_search(" ".into(), "x".into()).is_err());
    }

    #[test]
    fn an_excluded_repository_leaves_the_lists_until_undone() {
        let core = core_with_pulls("");
        let before = core
            .exclude_repository("acme/web".into(), ExcludeSpan::Week)
            .unwrap();
        assert_eq!(before, None);
        assert_eq!(numbers(&core.load_lists(String::new()).unwrap()), [3, 4]);
        let again = core
            .exclude_repository("acme/web".into(), ExcludeSpan::Until { at: month_on() })
            .unwrap();
        assert!(again.unwrap().until.is_some(), "how it was, for Undo");
        core.include_repository("acme/web".into()).unwrap();
        assert_eq!(
            numbers(&core.load_lists(String::new()).unwrap()),
            [1, 2, 3, 4]
        );
        assert!(
            core.exclude_repository("acme/web".into(), ExcludeSpan::Until { at: 1 })
                .is_err()
        );
    }

    #[test]
    fn a_limit_shows_only_its_repositories_and_those_you_follow_but_an_exclude_still_wins() {
        let core = core_with_pulls("");
        let before = core.limit_to_repositories(vec!["acme/api".into()]).unwrap();
        assert!(before.is_empty());
        assert_eq!(numbers(&core.load_lists(String::new()).unwrap()), [3, 4]);
        core.exclude_repository("zeta/docs".into(), ExcludeSpan::Good)
            .unwrap();
        assert_eq!(numbers(&core.load_lists(String::new()).unwrap()), [3]);
        let undone = core.limit_to_repositories(before).unwrap();
        assert_eq!(undone, vec!["acme/api".to_string()]);
        assert_eq!(numbers(&core.load_lists(String::new()).unwrap()), [1, 2, 3]);
    }
}
