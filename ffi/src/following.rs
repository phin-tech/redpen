//! What each Account brings: the organizations it's kept to, the repositories it follows, and refreshing one Account
//! or one pull request rather than all. Keeping and following only touch the database; the next refresh brings what
//! they change, as `redpen_forges::fetch` reads both from the Account.
//!
//! A scripted run never asks a Forge, so `keep_fetched` and `keep_fetched_pull` take what a refresh would have brought
//! from a fixture file and keep it the way a refresh keeps the Forge's answer.

use std::sync::Arc;

use redpen_core::{Pull, orgs_from, repo_to_follow};

use crate::forge::{Progress, Refreshed, step_said};
use crate::{Core, FfiError};

/// A repository followed, and the Account it's followed through.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FollowRow {
    pub account: i64,
    pub repo: String,
    /// `login @ host`, for telling Accounts apart.
    pub through: String,
}

impl Core {
    fn account(&self, id: i64) -> Result<redpen_core::Account, FfiError> {
        self.database()
            .accounts()?
            .into_iter()
            .find(|account| account.id == id)
            .ok_or_else(|| FfiError::Other("That Account has been removed.".into()))
    }
}

/// Pull requests as a fixture file writes them: a JSON list of the core's `Pull`.
fn read_pulls(json: &str) -> Result<Vec<Pull>, FfiError> {
    serde_json::from_str(json)
        .map_err(|error| FfiError::Other(format!("Not pull requests: {error}")))
}

#[uniffi::export]
impl Core {
    /// Keeps the Account to the organizations typed (`acme acme-labs`, `@acme`, `org:acme`), or with none, to every
    /// one. Gives them as they're kept. The next refresh brings only theirs, and whatever's followed or picked.
    pub fn set_account_orgs(&self, account: i64, typed: String) -> Result<Vec<String>, FfiError> {
        let orgs = orgs_from(&typed);
        self.account(account)?;
        self.database().set_orgs(account, &orgs)?;
        Ok(orgs)
    }

    /// Every repository followed, by Account and then name.
    pub fn follows(&self) -> Result<Vec<FollowRow>, FfiError> {
        Ok(self
            .database()
            .accounts()?
            .into_iter()
            .flat_map(|account| {
                let through = format!("{} @ {}", account.login, account.host);
                account.follows.into_iter().map(move |repo| FollowRow {
                    account: account.id,
                    repo,
                    through: through.clone(),
                })
            })
            .collect())
    }

    /// Follows the repository typed (`owner/name`, or its address) through the Account on its address's host, or with
    /// no host, through `account` or else the first.
    pub fn follow_repository(
        &self,
        typed: String,
        account: Option<i64>,
    ) -> Result<FollowRow, FfiError> {
        let (host, repo) = repo_to_follow(&typed).ok_or_else(|| {
            FfiError::Other("That isn’t owner/name, or a repository’s address.".into())
        })?;
        let accounts = self.database().accounts()?;
        let through = match &host {
            Some(host) => accounts.iter().find(|kept| kept.host == *host),
            None => account
                .and_then(|id| accounts.iter().find(|kept| kept.id == id))
                .or(accounts.first()),
        };
        let through = through.ok_or_else(|| {
            FfiError::Other(match host {
                Some(host) => format!("There’s no Account on {host} to follow it through."),
                None => "Add an Account first.".into(),
            })
        })?;
        self.database().follow(through.id, &repo)?;
        Ok(FollowRow {
            account: through.id,
            repo,
            through: format!("{} @ {}", through.login, through.host),
        })
    }

    /// Stops following `repo` through `account`. Its pull requests leave Following at the next refresh.
    pub fn unfollow_repository(&self, account: i64, repo: String) -> Result<(), FfiError> {
        Ok(self.database().unfollow(account, &repo)?)
    }

    /// Fetches one Account's pull requests and keeps them, leaving the others' as they were.
    pub fn refresh_account(
        &self,
        account: i64,
        progress: Arc<dyn Progress>,
    ) -> Result<Refreshed, FfiError> {
        self.refuse_made_up()?;
        let account = self.account(account)?;
        let known: Vec<Pull> = self
            .database()
            .cached_pulls()?
            .into_iter()
            .filter(|pull| pull.account == account.id)
            .collect();
        let host = account.host.clone();
        let pulls = redpen_forges::fetch(&account, &known, &|step| {
            progress.said(step_said(&host, step));
        });
        self.take(vec![(account, pulls)])
    }

    /// Keeps `pulls`, a fixture file's JSON list of pull requests, as what a refresh of `account` brought, marked
    /// picked and followed and kept to its organizations as `redpen_forges::fetch` marks and keeps what it finds. For
    /// a scripted run, which never asks a Forge.
    pub fn keep_fetched(&self, account: i64, pulls: String) -> Result<Refreshed, FfiError> {
        let account = self.account(account)?;
        let mut pulls = read_pulls(&pulls)?;
        for pull in &mut pulls {
            pull.account = account.id;
            pull.picked = account.picks.iter().any(|(repo, number)| {
                repo.eq_ignore_ascii_case(&pull.repo) && *number == pull.number
            });
            pull.followed = account
                .follows
                .iter()
                .any(|repo| repo.eq_ignore_ascii_case(&pull.repo));
        }
        pulls.retain(|pull| pull.followed || pull.picked || account.brings(&pull.repo));
        self.take(vec![(account, Ok(pulls))])
    }

    /// Keeps `pull`, a fixture file's JSON pull request, as what refreshing the one `key` names brought, or with none,
    /// as its Forge saying it's merged or closed. For a scripted run, which never asks a Forge.
    pub fn keep_fetched_pull(&self, key: String, pull: Option<String>) -> Result<String, FfiError> {
        let (old, _) = self.pull_and_account(&key)?;
        let fresh = match pull {
            Some(json) => {
                let mut fresh: Pull = serde_json::from_str(&json)
                    .map_err(|error| FfiError::Other(format!("Not a pull request: {error}")))?;
                fresh.account = old.account;
                Some(fresh)
            }
            None => None,
        };
        self.keep_refreshed(&key, &old, fresh)
    }
}

#[cfg(test)]
mod tests {
    use redpen_core::{Forge, TokenSource};

    use super::*;

    const FIXTURE: &str = include_str!("../fixtures/stack.json");

    fn core_with_accounts() -> (Core, i64, i64) {
        let core = Core::in_memory();
        let github = core
            .database()
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        let forgejo = core
            .database()
            .add_account(
                Forge::Forgejo,
                "git.example.com",
                "bender",
                TokenSource::Keychain,
            )
            .unwrap();
        (core, github, forgejo)
    }

    fn rows(core: &Core) -> Vec<crate::PullRow> {
        core.load_queue()
            .unwrap()
            .into_iter()
            .flat_map(|section| section.pulls)
            .collect()
    }

    #[test]
    fn organizations_typed_are_kept_on_the_account_and_listed_with_it() {
        let (core, github, _) = core_with_accounts();
        let kept = core
            .set_account_orgs(github, "@acme, org:acme-labs acme".into())
            .unwrap();
        assert_eq!(kept, ["acme", "acme-labs"]);
        assert_eq!(core.accounts().unwrap()[0].orgs, kept);
        assert!(
            core.set_account_orgs(github, " ".into())
                .unwrap()
                .is_empty()
        );
        assert!(core.set_account_orgs(99, "acme".into()).is_err());
    }

    #[test]
    fn a_repository_is_followed_through_the_account_on_its_host_or_the_one_chosen() {
        let (core, github, forgejo) = core_with_accounts();
        let by_address = core
            .follow_repository("https://git.example.com/sam/tool".into(), Some(github))
            .unwrap();
        assert_eq!(by_address.account, forgejo);
        assert_eq!(by_address.repo, "sam/tool");
        let chosen = core
            .follow_repository("zed-industries/zed".into(), Some(github))
            .unwrap();
        assert_eq!(chosen.through, "me @ github.com");
        assert_eq!(core.follows().unwrap().len(), 2);
        assert_eq!(core.accounts().unwrap()[0].follows, ["zed-industries/zed"]);
        core.unfollow_repository(github, "zed-industries/zed".into())
            .unwrap();
        assert_eq!(core.follows().unwrap(), vec![by_address]);
    }

    #[test]
    fn following_what_isnt_a_repository_or_has_no_account_says_why() {
        let (core, _, _) = core_with_accounts();
        assert!(core.follow_repository("redpen".into(), None).is_err());
        let error = core
            .follow_repository("https://gitlab.com/a/b".into(), None)
            .unwrap_err();
        assert!(error.to_string().contains("no Account on gitlab.com"));
        let error = Core::in_memory()
            .follow_repository("a/b".into(), None)
            .unwrap_err();
        assert!(error.to_string().contains("Add an Account"));
    }

    #[test]
    fn what_one_account_brought_is_kept_and_a_followed_repository_is_listed_under_following() {
        let (core, github, _) = core_with_accounts();
        core.follow_repository("upstream/lib".into(), Some(github))
            .unwrap();
        let refreshed = core.keep_fetched(github, FIXTURE.into()).unwrap();
        assert!(refreshed.errors.is_empty());
        let sections = core.load_queue().unwrap();
        let following = sections
            .iter()
            .find(|section| section.kind == crate::SectionKind::Following)
            .unwrap();
        assert_eq!(following.pulls.len(), 1);
        assert_eq!(following.pulls[0].repo, "upstream/lib");
    }

    #[test]
    fn an_account_kept_to_organizations_keeps_only_theirs_and_what_it_follows() {
        let (core, github, _) = core_with_accounts();
        core.follow_repository("upstream/lib".into(), Some(github))
            .unwrap();
        core.set_account_orgs(github, "nobody".into()).unwrap();
        core.keep_fetched(github, FIXTURE.into()).unwrap();
        let rows = rows(&core);
        assert_eq!(rows.len(), 1, "only the followed one");
        assert_eq!(rows[0].repo, "upstream/lib");
    }

    #[test]
    fn a_stack_brought_by_a_refresh_shows_on_each_of_its_rows() {
        let (core, github, _) = core_with_accounts();
        core.keep_fetched(github, FIXTURE.into()).unwrap();
        let rows = rows(&core);
        let stacked: Vec<_> = rows.iter().filter_map(|row| row.stack.as_ref()).collect();
        assert_eq!(stacked.len(), 3);
        assert!(
            stacked
                .iter()
                .any(|stack| stack.said == "2 of 3 in stack 4, on #20")
        );
    }

    #[test]
    fn one_pull_request_refreshed_from_a_fixture_is_kept_or_lets_go() {
        let (core, github, _) = core_with_accounts();
        core.keep_fetched(github, FIXTURE.into()).unwrap();
        let before = rows(&core).len();
        let key = format!("{github}:phin-tech/redpen#21");
        let mut fresh: Vec<Pull> = serde_json::from_str(FIXTURE).unwrap();
        let mut one = fresh.remove(1);
        one.title = "Faster still".into();
        let said = core
            .keep_fetched_pull(key.clone(), Some(serde_json::to_string(&one).unwrap()))
            .unwrap();
        assert_eq!(said, "Refreshed phin-tech/redpen#21.");
        assert!(rows(&core).iter().any(|row| row.title == "Faster still"));
        core.keep_fetched_pull(key, None).unwrap();
        assert_eq!(rows(&core).len(), before - 1);
    }

    #[test]
    fn refreshing_an_account_that_was_removed_says_so_before_asking_its_forge() {
        struct Deaf;
        impl Progress for Deaf {
            fn said(&self, _: String) {}
        }
        let error = Core::in_memory()
            .refresh_account(7, Arc::new(Deaf))
            .unwrap_err();
        assert!(error.to_string().contains("removed"));
    }
}
