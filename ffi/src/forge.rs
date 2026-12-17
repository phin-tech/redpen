//! Asking the Forges: fetching the lists, and a pull request's diff, conversation and checks. Every call here reaches
//! the network as the Account it's under, so none is made in a test; what they keep is tested through the database.
//!
//! The database is never held while a Forge is asked, so the app's other calls aren't kept waiting on the network.

use std::sync::Arc;

use jiff::Timestamp;
use redpen_core::pull::{Account, Pull};
use redpen_forges::{Search, Step};

use crate::conversation::{Said, said};
use crate::queue::CheckState;
use crate::{Core, FfiError};

/// Hears what a refresh is doing as it goes, to show more than a spinner while it waits.
#[uniffi::export(with_foreign)]
pub trait Progress: Send + Sync {
    fn said(&self, line: String);
}

/// What a refresh came to.
#[derive(Debug, uniffi::Record)]
pub struct Refreshed {
    /// Pull requests fetched, across every Account that answered.
    pub fetched: u32,
    /// Why each Account that didn't answer didn't, as `login@host: why`.
    pub errors: Vec<String>,
}

/// One check on a pull request's head commit.
#[derive(Debug, uniffi::Record)]
pub struct CheckRow {
    pub name: String,
    pub state: CheckState,
    /// What the Forge called it: `failure`, `in_progress`, `success`…
    pub said: String,
    pub url: Option<String>,
    pub output: String,
    /// The GitHub Actions job it is, whose log `Core::check_log` reads; none for any other check.
    pub job: Option<u64>,
}

fn failed(error: &anyhow::Error) -> FfiError {
    FfiError::Other(format!("{error:#}"))
}

/// A step of a fetch, in words. The GPUI app says these through its translations; these are its English.
pub(crate) fn step_said(host: &str, step: Step) -> String {
    let what = |search: Search| match search {
        Search::AskedOfYou => "pull requests asked of you",
        Search::Reviewed => "pull requests you've reviewed",
        Search::Yours => "your own pull requests",
        Search::Followed => "pull requests in repositories you follow",
    };
    match step {
        Step::Searching { search, found: 0 } => format!("Asking {host} for {}…", what(search)),
        Step::Searching { search, found } => {
            format!("Asking {host} for {}: {found} so far…", what(search))
        }
        Step::Fewer(count) => {
            format!("{host} is slow to answer, so asking for {count} at a time…")
        }
        Step::Checking { done, of } => format!("Asking {host} about each: {done} of {of}…"),
        Step::Stacks => format!("Asking {host} which are stacked…"),
    }
}

impl Core {
    /// The pull request `key` names, as last fetched, and the Account it's under.
    pub(crate) fn pull_and_account(&self, key: &str) -> Result<(Pull, Account), FfiError> {
        let database = self.database();
        let pull = database
            .cached_pulls()?
            .into_iter()
            .find(|pull| pull.key() == key)
            .ok_or_else(|| FfiError::Other(format!("{key} isn't in the lists any more.")))?;
        let account = database
            .accounts()?
            .into_iter()
            .find(|account| account.id == pull.account)
            .ok_or_else(|| FfiError::Other("Its Account has been removed.".into()))?;
        Ok((pull, account))
    }

    /// Keeps what each Account fetched, as the GPUI app's `Queue::take` does, running the Hooks on what's new
    /// (`hooks.rs`), less the repositories Settings leaves out, which come with Settings.
    pub(crate) fn take(
        &self,
        results: Vec<(Account, anyhow::Result<Vec<Pull>>)>,
    ) -> Result<Refreshed, FfiError> {
        let database = self.database();
        let first = database.seen()?.is_empty();
        // New data, rather than Accounts with nothing open so far.
        let fresh = first && database.fetched()?.is_none();
        self.watch_from_cache(&database);
        let mut refreshed = Refreshed {
            fetched: 0,
            errors: vec![],
        };
        for (account, result) in results {
            match result {
                Ok(pulls) => {
                    // A picked pull request that didn't come back is merged, closed or gone, so it's put back.
                    for (repo, number) in &account.picks {
                        let open = pulls.iter().any(|pull| {
                            pull.repo.eq_ignore_ascii_case(repo) && pull.number == *number
                        });
                        if !open {
                            database.unpick(account.id, repo, *number)?;
                        }
                    }
                    let previous = database.cached_pulls()?;
                    self.hooks_for_refresh(&database, account.id, &pulls);
                    database.cache_pulls(account.id, &pulls)?;
                    database.note_unseen(&pulls, first)?;
                    self.evaluate_triggers_for_refresh(
                        &database, account.id, previous, &pulls, fresh,
                    );
                    refreshed.fetched += u32::try_from(pulls.len()).unwrap_or(u32::MAX);
                }
                Err(error) => refreshed
                    .errors
                    .push(format!("{}@{}: {error:#}", account.login, account.host)),
            }
        }
        // Nothing's forgotten while an Account can't be reached, since its pull requests may still be open.
        if refreshed.errors.is_empty() {
            let open: Vec<String> = database.cached_pulls()?.iter().map(Pull::key).collect();
            database.forget_holds_except(&open)?;
        }
        Ok(refreshed)
    }
}

#[uniffi::export]
impl Core {
    /// Fetches every Account's pull requests and keeps them, saying each step to `progress`.
    pub fn refresh(&self, progress: Arc<dyn Progress>) -> Result<Refreshed, FfiError> {
        self.refuse_made_up()?;
        let (accounts, known) = {
            let database = self.database();
            (database.accounts()?, database.cached_pulls()?)
        };
        if accounts.is_empty() {
            return Err(FfiError::Other(
                "There's no Account to fetch from. Add one in Red Pen’s Settings › Accounts."
                    .into(),
            ));
        }
        let results = accounts
            .into_iter()
            .map(|account| {
                let host = account.host.clone();
                let mine: Vec<Pull> = known
                    .iter()
                    .filter(|pull| pull.account == account.id)
                    .cloned()
                    .collect();
                let pulls = redpen_forges::fetch(&account, &mine, &|step| {
                    progress.said(step_said(&host, step));
                })
                .and_then(|mut pulls| {
                    // A picked pull request that's closed or merged stays listed, with its state (`picks.rs`).
                    self.add_closed_picks(&account, &mine, &mut pulls, &|repo, number| {
                        crate::picks::fetch_with_state(&account, repo, number)
                    })
                    .map_err(|error| anyhow::anyhow!("{error}"))?;
                    Ok(pulls)
                });
                progress.said(match &pulls {
                    Ok(pulls) => format!("{host}: {} pull requests.", pulls.len()),
                    Err(error) => format!("{host}: {error:#}"),
                });
                (account, pulls)
            })
            .collect();
        self.take(results)
    }

    /// The pull request's changes, as a patch, from its Forge.
    pub fn pull_diff(&self, key: String) -> Result<String, FfiError> {
        if let Some(diff) = self.made_up_diff(&key) {
            return Ok(diff);
        }
        let (pull, account) = self.pull_and_account(&key)?;
        redpen_forges::diff(&account, &pull).map_err(|error| failed(&error))
    }

    /// The pull request's head commit, which its notes and tour are kept against.
    pub fn pull_head(&self, key: String) -> Result<String, FfiError> {
        Ok(self.pull_and_account(&key)?.0.head)
    }

    /// What's been said on the pull request, from its Forge, kept so it shows at once next time.
    pub fn fetch_conversation(&self, key: String) -> Result<Vec<Said>, FfiError> {
        if let Some(said) = self.made_up_conversation(&key) {
            return Ok(said);
        }
        let (pull, account) = self.pull_and_account(&key)?;
        let comments =
            redpen_forges::conversation(&account, &pull).map_err(|error| failed(&error))?;
        self.database()
            .cache_conversation(&key, pull.activity, &comments)?;
        Ok(said(comments))
    }

    /// Every check on the pull request's head commit, failing ones first.
    pub fn fetch_checks(&self, key: String) -> Result<Vec<CheckRow>, FfiError> {
        if let Some(checks) = self.made_up_checks(&key) {
            return Ok(checks);
        }
        let (pull, account) = self.pull_and_account(&key)?;
        Ok(redpen_forges::checks(&account, &pull)
            .map_err(|error| failed(&error))?
            .into_iter()
            .map(|check| CheckRow {
                name: check.name,
                state: match check.state {
                    redpen_core::Checks::Failing => CheckState::Failing,
                    redpen_core::Checks::Pending => CheckState::Pending,
                    redpen_core::Checks::Passing => CheckState::Passing,
                    redpen_core::Checks::None => CheckState::None,
                },
                said: check.said,
                url: check.url,
                output: check.output,
                job: check.job,
            })
            .collect())
    }

    /// Notes the pull request as you see it now, so what's new on it stops showing as new.
    pub fn look(&self, key: String) -> Result<(), FfiError> {
        let (pull, _) = self.pull_and_account(&key)?;
        Ok(self.database().look(&pull)?)
    }

    /// When Red Pen last fetched, in seconds since 1970, judged by the newest pull request kept; none if never.
    pub fn newest_activity(&self) -> Result<Option<i64>, FfiError> {
        Ok(self
            .database()
            .cached_pulls()?
            .iter()
            .map(|pull| pull.activity)
            .max()
            .map(Timestamp::as_second))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Deaf;
    impl Progress for Deaf {
        fn said(&self, _: String) {}
    }

    #[test]
    fn with_no_account_a_refresh_asks_no_forge_and_says_why() {
        let error = Core::in_memory().refresh(Arc::new(Deaf)).unwrap_err();
        assert!(error.to_string().contains("no Account"));
    }

    #[test]
    fn a_pull_request_not_in_the_lists_is_said_to_be_gone() {
        let error = Core::in_memory().pull_diff("1:o/r#2".into()).unwrap_err();
        assert!(error.to_string().contains("isn't in the lists"));
    }

    #[test]
    fn an_account_that_fails_keeps_every_hold() {
        let core = Core::in_memory();
        core.hold_pull("1:o/r#2".into(), "review".into(), None)
            .unwrap();
        let account = Account {
            id: 1,
            forge: redpen_core::pull::Forge::GitHub,
            host: "github.com".into(),
            login: "me".into(),
            token: redpen_core::pull::TokenSource::Gh,
            follows: vec![],
            orgs: vec![],
            picks: vec![],
        };
        let refreshed = core
            .take(vec![(account, Err(anyhow::anyhow!("offline")))])
            .unwrap();
        assert_eq!(refreshed.errors.len(), 1);
        assert!(core.database().holds().unwrap().contains_key("1:o/r#2"));
    }
}
