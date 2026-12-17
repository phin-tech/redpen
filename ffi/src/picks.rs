//! Review a Pull Request…: a pull request that asks nothing of you, picked by `owner/name#12` or its address, kept per
//! Account and listed under Picked, as the GPUI app's `picks.rs` and `Queue::pick` do.
//!
//! Unlike the GPUI app, a picked pull request that's closed or merged stays listed, with its state, so it can be
//! reopened from here or looked back on; Stop Reviewing lets it go. The core's `Pull` has no state, so a picked one's
//! is kept beside the database, in `picked.toml` in the data folder, by key, for those that aren't open. While it's
//! closed it asks nothing of anyone, so it's listed only as picked, even if it's yours or still asks for a review.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use jiff::Timestamp;
use redpen_core::pull::{Account, Forge, Pull};
use redpen_core::{Checks, Merge};

use crate::queue::QueueSection;
use crate::{Core, FfiError};

/// Asks the Forge for one picked pull request, merged or closed too, and which it is.
type FetchPick<'a> = &'a dyn Fn(&str, u64) -> anyhow::Result<(Pull, PullState)>;

/// Whether a pull request is still open, or how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PullState {
    Open,
    Closed,
    Merged,
}

impl PullState {
    fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
        }
    }

    fn from_word(word: &str) -> Option<Self> {
        match word {
            "open" => Some(Self::Open),
            "closed" => Some(Self::Closed),
            "merged" => Some(Self::Merged),
            _ => None,
        }
    }
}

/// Whether `text` names a pull request to pick (`owner/name#12`, or its address), so the sheet can be filled from
/// what was copied.
#[uniffi::export]
pub fn names_pull(text: String) -> bool {
    redpen_core::pull_to_pick(&text).is_some()
}

/// The state a Forge's REST answer for one pull request says: GitHub's, Forgejo's and Gitea's all have `state` and
/// `merged`.
fn state_in(json: &serde_json::Value) -> PullState {
    let merged = json.get("merged").and_then(serde_json::Value::as_bool) == Some(true)
        || json
            .get("merged_at")
            .is_some_and(|at| !at.is_null() && at.as_str() != Some(""));
    if merged {
        return PullState::Merged;
    }
    match json.get("state").and_then(serde_json::Value::as_str) {
        Some(state) if state.eq_ignore_ascii_case("closed") => PullState::Closed,
        _ => PullState::Open,
    }
}

/// Asks the Forge whether pull request `number` of `repo` is open, closed or merged.
fn ask_state(account: &Account, repo: &str, number: u64) -> anyhow::Result<PullState> {
    let token = redpen_forges::token::get(account)?;
    let base = match account.forge {
        Forge::GitHub if account.host == "github.com" => "https://api.github.com".to_string(),
        Forge::GitHub => format!("https://{}/api/v3", account.host),
        Forge::Forgejo | Forge::Gitea => format!("https://{}/api/v1", account.host),
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("Red Pen")
        .build()
        .into();
    let json: serde_json::Value = agent
        .get(&format!("{base}/repos/{repo}/pulls/{number}"))
        .header("Authorization", &format!("token {token}"))
        .header("Accept", "application/json")
        .call()?
        .body_mut()
        .read_json()?;
    Ok(state_in(&json))
}

/// Pull request `number` of `repo` as its Forge has it now, merged or closed too, and which it is.
pub(crate) fn fetch_with_state(
    account: &Account,
    repo: &str,
    number: u64,
) -> anyhow::Result<(Pull, PullState)> {
    let pull = redpen_forges::fetch_pick_closed(account, repo, number)?.ok_or_else(|| {
        anyhow::anyhow!("there's no pull request {repo}#{number} that you can see")
    })?;
    let state = ask_state(account, repo, number)?;
    Ok((pull, state))
}

fn failed(error: &anyhow::Error) -> FfiError {
    FfiError::Other(format!("{error:#}"))
}

/// What a typed pick names: the Account it's picked through, and the pull request.
struct Target {
    account: Account,
    repo: String,
    number: u64,
}

/// A pull request made up from what was typed, as a driven run feeds one in place of its Forge.
fn made_up(target: &Target, title: &str) -> Pull {
    // An hour ago, so it reads as something that happened rather than something about to.
    let now = Timestamp::now() - jiff::SignedDuration::from_hours(1);
    Pull {
        account: target.account.id,
        viewer: target.account.login.clone(),
        repo: target.repo.clone(),
        number: target.number,
        title: title.to_string(),
        body: String::new(),
        branch: format!("pick-{}", target.number),
        base: "main".into(),
        url: format!(
            "https://{}/{}/pull/{}",
            target.account.host, target.repo, target.number
        ),
        author: "someone-else".into(),
        draft: false,
        opened: now,
        activity: now,
        head: String::new(),
        last_commit_at: None,
        last_reply: None,
        requested: vec![],
        reviews: vec![],
        checks: Checks::None,
        conflicts: false,
        followed: false,
        picked: true,
        labels: vec![],
        topics: vec![],
        comments: 0,
        bot: false,
        github_stack: None,
        merge: Merge::Unknown,
    }
}

/// Makes a closed or merged picked pull request list as picked alone: it asks nothing of anyone now, so neither being
/// yours nor a request for your review should put it anywhere else. Only what's listed changes, never what's kept.
pub(crate) fn settle_closed(pulls: &mut [Pull], states: &HashMap<String, PullState>) {
    for pull in pulls.iter_mut().filter(|pull| pull.picked) {
        if states
            .get(&pull.key())
            .is_some_and(|state| *state != PullState::Open)
        {
            // No login is empty, so nothing on it is yours.
            pull.viewer = String::new();
            pull.requested.clear();
        }
    }
}

/// Puts each row's state on it, and says it's closed or merged in place of why it's listed.
pub(crate) fn show_states(sections: &mut [QueueSection], states: &HashMap<String, PullState>) {
    for row in sections
        .iter_mut()
        .flat_map(|section| section.pulls.iter_mut())
    {
        if !row.picked {
            continue;
        }
        if let Some(state) = states.get(&row.key) {
            row.state = *state;
            match state {
                PullState::Closed => row.reason = "Closed · picked for review".into(),
                PullState::Merged => row.reason = "Merged · picked for review".into(),
                PullState::Open => {}
            }
        }
    }
}

impl Core {
    fn states_file(&self) -> PathBuf {
        self.folder.join("picked.toml")
    }

    /// The state of each picked pull request that isn't open, by key.
    pub(crate) fn pick_states(&self) -> HashMap<String, PullState> {
        let Ok(text) = std::fs::read_to_string(self.states_file()) else {
            return HashMap::new();
        };
        let Ok(table) = text.parse::<toml::Table>() else {
            return HashMap::new();
        };
        table
            .iter()
            .filter_map(|(key, value)| Some((key.clone(), PullState::from_word(value.as_str()?)?)))
            .collect()
    }

    /// Keeps `state` for the pull request `key` names, which for an open one is forgetting it.
    fn set_state(&self, key: &str, state: PullState) -> Result<(), FfiError> {
        let mut states = self.pick_states();
        let had = states.get(key).copied();
        if state == PullState::Open {
            states.remove(key);
        } else {
            states.insert(key.to_string(), state);
        }
        if had == (state != PullState::Open).then_some(state) {
            return Ok(());
        }
        self.write_states(&states)
    }

    fn write_states(&self, states: &HashMap<String, PullState>) -> Result<(), FfiError> {
        let mut table = toml::Table::new();
        for (key, state) in states {
            table.insert(key.clone(), toml::Value::String(state.word().into()));
        }
        std::fs::create_dir_all(&self.folder)
            .and_then(|()| {
                redpen_core::write_atomically(&self.states_file(), table.to_string().as_bytes())
            })
            .map_err(|error| {
                FfiError::Other(format!("The picked pull requests weren't kept: {error}"))
            })
    }

    /// Reads what was typed, and finds the Account to pick it through: the one on its host, or with no host, the only
    /// Account there is, else GitHub's.
    fn target(&self, text: &str) -> Result<Target, FfiError> {
        let (host, repo, number) = redpen_core::pull_to_pick(text).ok_or_else(|| {
            FfiError::Other(
                "That isn't a pull request. Write owner/name#12, or paste its address.".into(),
            )
        })?;
        let accounts = self.database().accounts()?;
        let account = match &host {
            Some(host) => accounts
                .iter()
                .find(|account| account.host.eq_ignore_ascii_case(host)),
            None if accounts.len() == 1 => accounts.first(),
            None => accounts.iter().find(|account| account.host == "github.com"),
        };
        let account = account.cloned().ok_or_else(|| {
            FfiError::Other(format!(
                "There's no Account on {}. Add one in Settings › Accounts.",
                host.unwrap_or_else(|| "github.com".into())
            ))
        })?;
        Ok(Target {
            account,
            repo,
            number,
        })
    }

    /// Keeps `pull` as picked through `account`, with its state, so it's listed at once and the agent's tools know it.
    fn keep_pick(
        &self,
        account: &Account,
        mut pull: Pull,
        state: PullState,
    ) -> Result<String, FfiError> {
        pull.picked = true;
        pull.followed = account
            .follows
            .iter()
            .any(|repo| repo.eq_ignore_ascii_case(&pull.repo));
        let key = pull.key();
        {
            let database = self.database();
            database.pick(account.id, &pull.repo, pull.number)?;
            database.cache_pull(&pull)?;
        }
        self.set_state(&key, state)?;
        Ok(key)
    }

    /// Adds to `pulls`, what a refresh brought for `account`, each picked pull request it didn't bring: the Forge's
    /// searches find only open ones, so a closed or merged one is asked for alone, by `fetched`, and kept with its
    /// state. One that can't be asked for keeps what was known of it in `known`; one that's gone is left out, and
    /// the refresh lets its pick go. The rest came back open, so they're open.
    pub(crate) fn add_closed_picks(
        &self,
        account: &Account,
        known: &[Pull],
        pulls: &mut Vec<Pull>,
        fetched: FetchPick<'_>,
    ) -> Result<(), FfiError> {
        let mut states = self.pick_states();
        for pull in pulls.iter() {
            states.remove(&pull.key());
        }
        let same = |pull: &Pull, repo: &str, number: u64| {
            pull.repo.eq_ignore_ascii_case(repo) && pull.number == number
        };
        for (repo, number) in &account.picks {
            if pulls.iter().any(|pull| same(pull, repo, *number)) {
                continue;
            }
            match fetched(repo, *number) {
                Ok((mut pull, state)) => {
                    pull.picked = true;
                    pull.followed = account
                        .follows
                        .iter()
                        .any(|followed| followed.eq_ignore_ascii_case(&pull.repo));
                    if state == PullState::Open {
                        states.remove(&pull.key());
                    } else {
                        states.insert(pull.key(), state);
                    }
                    pulls.push(pull);
                }
                Err(error) => {
                    let gone = format!("{error:#}").contains("that you can see");
                    match known.iter().find(|pull| same(pull, repo, *number)) {
                        Some(pull) if !gone => pulls.push(pull.clone()),
                        _ => {
                            states.remove(&format!("{}:{repo}#{number}", account.id));
                        }
                    }
                }
            }
        }
        self.write_states(&states)
    }

    /// Fetches a picked pull request again, closed or merged too, and keeps it with its state, as an action on the
    /// Forge (Close, Reopen, a merge) changes it.
    pub(crate) fn refresh_pick(
        &self,
        key: &str,
        old: &Pull,
        account: &Account,
    ) -> Result<String, FfiError> {
        let (fresh, state) =
            fetch_with_state(account, &old.repo, old.number).map_err(|error| failed(&error))?;
        let said = self.keep_refreshed(key, old, Some(fresh))?;
        self.set_state(key, state)?;
        Ok(match state {
            PullState::Open => said,
            _ => format!("{}#{} is {}.", old.repo, old.number, state.word()),
        })
    }
}

#[uniffi::export]
impl Core {
    /// Picks the pull request `text` names (`owner/name#12`, or its address) to review, through the Account on its
    /// host: fetched from its Forge, merged or closed too, and kept, so it's listed under Picked. Says its key.
    pub fn pick_pull(&self, text: String) -> Result<String, FfiError> {
        self.refuse_made_up()?;
        let target = self.target(&text)?;
        let (pull, state) = fetch_with_state(&target.account, &target.repo, target.number)
            .map_err(|error| failed(&error))?;
        self.keep_pick(&target.account, pull, state)
    }

    /// Picks the pull request `text` names as `pick_pull` does, made up as `title` in `state` rather than fetched:
    /// for driven runs and tests, which never ask a Forge.
    pub fn pick_made_up(
        &self,
        text: String,
        title: String,
        state: PullState,
    ) -> Result<String, FfiError> {
        let target = self.target(&text)?;
        let pull = made_up(&target, &title);
        self.keep_pick(&target.account, pull, state)
    }

    /// Stops reviewing a picked pull request: it's no longer picked, and listed only if it concerns you. A closed or
    /// merged one leaves the lists.
    pub fn unpick_pull(&self, key: String) -> Result<(), FfiError> {
        let (mut pull, _) = self.pull_and_account(&key)?;
        let closed = self.pick_states().contains_key(&key);
        {
            let database = self.database();
            database.unpick(pull.account, &pull.repo, pull.number)?;
            if closed {
                // The database keeps an Account's pull requests as a whole, so the rest are kept again without it.
                let rest: Vec<Pull> = database
                    .cached_pulls()?
                    .into_iter()
                    .filter(|kept| kept.account == pull.account && kept.key() != key)
                    .collect();
                database.cache_pulls(pull.account, &rest)?;
            } else {
                pull.picked = false;
                database.cache_pull(&pull)?;
            }
        }
        self.set_state(&key, PullState::Open)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use redpen_core::database::Database;
    use redpen_core::pull::TokenSource;

    use super::*;

    /// `Core::in_memory()`, over a folder of its own, since tests run at once and each keeps its picks' states there.
    fn core() -> Core {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let folder = std::env::temp_dir().join(format!(
            "redpen-ffi-picks-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&folder);
        Core::over(Database::in_memory().unwrap(), folder)
    }

    fn with_github() -> Core {
        let core = core();
        core.database()
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        core
    }

    fn rows(core: &Core) -> Vec<crate::PullRow> {
        core.load_lists(String::new())
            .unwrap()
            .into_iter()
            .flat_map(|section| section.pulls)
            .collect()
    }

    fn account(core: &Core) -> Account {
        core.database().accounts().unwrap().remove(0)
    }

    #[test]
    fn text_naming_a_pull_request_is_told_from_text_that_doesnt() {
        assert!(names_pull("o/r#4".into()));
        assert!(names_pull(" https://github.com/o/r/pull/4/files ".into()));
        assert!(names_pull("https://git.phin.tech/o/r/pulls/4".into()));
        assert!(!names_pull("o/r".into()));
        assert!(!names_pull("hello".into()));
        assert!(!names_pull("o/r#0".into()));
    }

    #[test]
    fn a_forges_answer_says_whether_it_is_open_closed_or_merged() {
        let state = |json: &str| state_in(&serde_json::from_str(json).unwrap());
        assert_eq!(state(r#"{"state":"open","merged":false}"#), PullState::Open);
        assert_eq!(
            state(r#"{"state":"closed","merged":false,"merged_at":null}"#),
            PullState::Closed
        );
        assert_eq!(
            state(r#"{"state":"closed","merged":true}"#),
            PullState::Merged
        );
        assert_eq!(
            state(r#"{"state":"closed","merged_at":"2026-01-01T00:00:00Z"}"#),
            PullState::Merged
        );
    }

    #[test]
    fn picking_something_that_isnt_a_pull_request_says_how_to_write_one() {
        let error = with_github()
            .pick_made_up("hello".into(), "x".into(), PullState::Open)
            .unwrap_err();
        assert!(error.to_string().contains("owner/name#12"));
    }

    #[test]
    fn picking_on_a_host_with_no_account_says_to_add_one() {
        let error = with_github()
            .pick_made_up(
                "https://git.phin.tech/o/r/pulls/4".into(),
                "x".into(),
                PullState::Open,
            )
            .unwrap_err();
        assert!(error.to_string().contains("no Account on git.phin.tech"));
        let error = core()
            .pick_made_up("o/r#4".into(), "x".into(), PullState::Open)
            .unwrap_err();
        assert!(error.to_string().contains("no Account on github.com"));
    }

    #[test]
    fn a_picked_pull_request_is_kept_and_listed_under_picked() {
        let core = with_github();
        let key = core
            .pick_made_up(
                "https://github.com/o/r/pull/4".into(),
                "Pool".into(),
                PullState::Open,
            )
            .unwrap();
        assert_eq!(key, "1:o/r#4");
        assert_eq!(account(&core).picks, vec![("o/r".to_string(), 4)]);
        let sections = core.load_lists(String::new()).unwrap();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].kind, crate::SectionKind::Picked);
        let row = &sections[0].pulls[0];
        assert!(row.picked);
        assert_eq!(row.state, PullState::Open);
        assert_eq!(row.reason, "Picked for review");
    }

    #[test]
    fn a_closed_or_merged_pick_stays_listed_under_picked_with_its_state_even_when_its_yours() {
        let core = with_github();
        core.pick_made_up("o/r#4".into(), "Pool".into(), PullState::Closed)
            .unwrap();
        // Yours, and asking for your review: closed, it's listed as picked all the same.
        let mut mine = core.pull_and_account("1:o/r#4").unwrap().0;
        mine.author = "me".into();
        mine.requested = vec![redpen_core::pull::Reviewer::User("me".into())];
        core.database().cache_pull(&mine).unwrap();
        core.pick_made_up("o/r#1".into(), "Retry".into(), PullState::Merged)
            .unwrap();
        let sections = core.load_queue().unwrap();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].kind, crate::SectionKind::Picked);
        let states: Vec<(u64, PullState, String)> = rows(&core)
            .into_iter()
            .map(|row| (row.number, row.state, row.reason))
            .collect();
        assert!(states.contains(&(4, PullState::Closed, "Closed · picked for review".into())));
        assert!(states.contains(&(1, PullState::Merged, "Merged · picked for review".into())));
    }

    #[test]
    fn picking_it_again_once_its_open_forgets_that_it_was_closed() {
        let core = with_github();
        core.pick_made_up("o/r#4".into(), "Pool".into(), PullState::Closed)
            .unwrap();
        core.pick_made_up("o/r#4".into(), "Pool".into(), PullState::Open)
            .unwrap();
        assert!(core.pick_states().is_empty());
        assert_eq!(rows(&core)[0].state, PullState::Open);
    }

    #[test]
    fn stopping_reviewing_an_open_pick_unpicks_it_and_it_leaves_the_lists() {
        let core = with_github();
        let key = core
            .pick_made_up("o/r#4".into(), "Pool".into(), PullState::Open)
            .unwrap();
        core.unpick_pull(key.clone()).unwrap();
        assert!(account(&core).picks.is_empty());
        assert!(rows(&core).is_empty());
        // Still kept, as anything fetched is, until the next refresh.
        assert!(!core.pull_and_account(&key).unwrap().0.picked);
    }

    #[test]
    fn stopping_reviewing_a_closed_pick_lets_it_go_and_forgets_its_state() {
        let core = with_github();
        let key = core
            .pick_made_up("o/r#4".into(), "Pool".into(), PullState::Closed)
            .unwrap();
        core.pick_made_up("o/r#5".into(), "Other".into(), PullState::Open)
            .unwrap();
        core.unpick_pull(key.clone()).unwrap();
        assert!(core.pull_and_account(&key).is_err());
        assert!(core.pick_states().is_empty());
        assert_eq!(rows(&core).len(), 1);
    }

    #[test]
    fn a_refresh_keeps_a_pick_that_closed_with_its_state_and_lets_a_gone_one_go() {
        let core = with_github();
        for (number, state) in [
            (4, PullState::Open),
            (5, PullState::Open),
            (6, PullState::Closed),
        ] {
            core.pick_made_up(format!("o/r#{number}"), format!("Pull {number}"), state)
                .unwrap();
        }
        let account = account(&core);
        let known = core.database().cached_pulls().unwrap();
        let target = |number| Target {
            account: account.clone(),
            repo: "o/r".into(),
            number,
        };
        // The searches bring #6, reopened; #4 has closed since, and #5 is gone.
        let mut pulls = vec![made_up(&target(6), "Pull 6")];
        let fetched = |repo: &str, number: u64| match number {
            4 => Ok((made_up(&target(4), "Pull 4"), PullState::Closed)),
            _ => anyhow::bail!("there's no pull request {repo}#{number} that you can see"),
        };
        core.add_closed_picks(&account, &known, &mut pulls, &fetched)
            .unwrap();
        let numbers: Vec<u64> = pulls.iter().map(|pull| pull.number).collect();
        assert_eq!(numbers, vec![6, 4]);
        let refreshed = core.take(vec![(account, Ok(pulls))]).unwrap();
        assert_eq!(refreshed.fetched, 2);
        let states: Vec<(u64, PullState)> = rows(&core)
            .into_iter()
            .map(|row| (row.number, row.state))
            .collect();
        assert!(states.contains(&(4, PullState::Closed)));
        assert!(states.contains(&(6, PullState::Open)));
        assert_eq!(states.len(), 2);
        assert_eq!(
            self::account(&core).picks,
            vec![("o/r".to_string(), 4), ("o/r".to_string(), 6)]
        );
    }

    #[test]
    fn a_pick_the_forge_cant_be_asked_about_keeps_what_was_known() {
        let core = with_github();
        core.pick_made_up("o/r#4".into(), "Pool".into(), PullState::Closed)
            .unwrap();
        let account = account(&core);
        let known = core.database().cached_pulls().unwrap();
        let mut pulls = vec![];
        let offline = |_: &str, _: u64| anyhow::bail!("github.com didn't answer");
        core.add_closed_picks(&account, &known, &mut pulls, &offline)
            .unwrap();
        assert_eq!(pulls.len(), 1);
        assert_eq!(core.pick_states().get("1:o/r#4"), Some(&PullState::Closed));
    }
}
