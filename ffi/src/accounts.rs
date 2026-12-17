//! Accounts: the Forge logins Red Pen fetches as. Listing and removing one only touch the database. Adding one asks
//! the Forge who the token belongs to and files the token in the Keychain, so those calls are made only when someone
//! adds an Account in the app; tests reach the database half, [`Core::keep_account`].

use redpen_core::{Forge, TokenSource};

use crate::{Core, FfiError};

/// A kind of Forge an Account can be on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ForgeKind {
    GitHub,
    Forgejo,
    Gitea,
}

impl From<ForgeKind> for Forge {
    fn from(kind: ForgeKind) -> Forge {
        match kind {
            ForgeKind::GitHub => Forge::GitHub,
            ForgeKind::Forgejo => Forge::Forgejo,
            ForgeKind::Gitea => Forge::Gitea,
        }
    }
}

impl From<Forge> for ForgeKind {
    fn from(forge: Forge) -> ForgeKind {
        match forge {
            Forge::GitHub => ForgeKind::GitHub,
            Forge::Forgejo => ForgeKind::Forgejo,
            Forge::Gitea => ForgeKind::Gitea,
        }
    }
}

/// An Account as Settings lists it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountRow {
    pub id: i64,
    pub forge: ForgeKind,
    /// `GitHub`, `Forgejo` or `Gitea`.
    pub forge_name: String,
    pub host: String,
    pub login: String,
    /// Its token is `gh`'s rather than one kept in the Keychain.
    pub through_gh: bool,
    /// The organizations it brings pull requests from; none for every one.
    pub orgs: Vec<String>,
    /// The repositories it follows, as `owner/name`.
    pub follows: Vec<String>,
}

/// The host an Account is added on, from what was typed: GitHub's when nothing was, and no scheme or trailing slash.
fn host_for(forge: ForgeKind, typed: &str) -> Result<String, FfiError> {
    let typed = typed.trim().to_lowercase();
    let host = typed
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    match (host, forge) {
        ("", ForgeKind::GitHub) => Ok("github.com".into()),
        ("", _) => Err(FfiError::Other(
            "Say which host it’s on, like git.example.com.".into(),
        )),
        (host, _) => Ok(host.to_string()),
    }
}

fn failed(error: &anyhow::Error) -> FfiError {
    FfiError::Other(format!("{error:#}"))
}

impl Core {
    /// Adds the Account to the database, or finds the one already there for that login on that host.
    fn keep_account(
        &self,
        forge: Forge,
        host: &str,
        login: &str,
        token: TokenSource,
    ) -> Result<AccountRow, FfiError> {
        let id = self.database().add_account(forge, host, login, token)?;
        self.accounts()?
            .into_iter()
            .find(|account| account.id == id)
            .ok_or_else(|| FfiError::Other("The Account wasn’t kept.".into()))
    }
}

#[uniffi::export]
impl Core {
    /// What Add Account asks before it asks the Forge: the host the Account would be on, as it's kept, or why it can't
    /// be added as typed. Reaches nothing, so the sheet can say what's missing at once.
    pub fn check_account(
        &self,
        forge: ForgeKind,
        host: String,
        token: String,
    ) -> Result<String, FfiError> {
        let host = host_for(forge, &host)?;
        if token.trim().is_empty() {
            return Err(FfiError::Other("Paste a token first.".into()));
        }
        Ok(host)
    }

    /// Every Account, in the order they were added.
    pub fn accounts(&self) -> Result<Vec<AccountRow>, FfiError> {
        Ok(self
            .database()
            .accounts()?
            .into_iter()
            .map(|account| AccountRow {
                id: account.id,
                forge: account.forge.into(),
                forge_name: account.forge.name().to_string(),
                host: account.host,
                login: account.login,
                through_gh: account.token == TokenSource::Gh,
                orgs: account.orgs,
                follows: account.follows,
            })
            .collect())
    }

    /// Removes an Account. Its token stays in the Keychain, as the GPUI app leaves it, in case it's added again.
    pub fn remove_account(&self, id: i64) -> Result<(), FfiError> {
        self.database().remove_account(id)?;
        self.forget_triggers_account(id);
        Ok(())
    }

    /// Checks `token` by asking the Forge whose it is, files it in the Keychain, and adds that Account. Reaches the
    /// network and the Keychain, so it's never run by a test or a scripted run.
    pub fn add_account(
        &self,
        forge: ForgeKind,
        host: String,
        token: String,
    ) -> Result<AccountRow, FfiError> {
        self.refuse_made_up()?;
        let host = self.check_account(forge, host, token.clone())?;
        let token = token.trim();
        let login = redpen_forges::viewer(forge.into(), &host, token).map_err(|e| failed(&e))?;
        redpen_forges::token::save(&host, &login, token).map_err(|e| failed(&e))?;
        self.keep_account(forge.into(), &host, &login, TokenSource::Keychain)
    }

    /// Adds the GitHub account `gh` is signed in to, using its token rather than keeping one. Runs `gh` and asks
    /// GitHub, so as with [`Core::add_account`] it's left to the app.
    pub fn add_gh_account(&self) -> Result<AccountRow, FfiError> {
        self.refuse_made_up()?;
        let token = redpen_forges::token::gh("github.com").map_err(|e| failed(&e))?;
        let login = redpen_forges::github_viewer("github.com", &token).map_err(|e| failed(&e))?;
        self.keep_account(Forge::GitHub, "github.com", &login, TokenSource::Gh)
    }

    /// Whether `gh` is installed and already has a token for GitHub, without reaching the network.
    pub fn gh_signed_in(&self) -> bool {
        redpen_forges::token::gh("github.com").is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_kept_is_listed_with_its_forge_and_host() {
        let core = Core::in_memory();
        let kept = core
            .keep_account(
                Forge::Forgejo,
                "git.example.com",
                "bender",
                TokenSource::Keychain,
            )
            .unwrap();
        assert_eq!(core.accounts().unwrap(), vec![kept.clone()]);
        assert_eq!(kept.forge, ForgeKind::Forgejo);
        assert_eq!(kept.forge_name, "Forgejo");
        assert_eq!(kept.login, "bender");
        assert!(!kept.through_gh);
    }

    #[test]
    fn keeping_the_same_login_on_the_same_host_twice_adds_one_account() {
        let core = Core::in_memory();
        let first = core
            .keep_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        let second = core
            .keep_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        assert_eq!(first.id, second.id);
        assert!(second.through_gh);
        assert_eq!(core.accounts().unwrap().len(), 1);
    }

    #[test]
    fn a_removed_account_is_no_longer_listed() {
        let core = Core::in_memory();
        let kept = core
            .keep_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        core.remove_account(kept.id).unwrap();
        assert!(core.accounts().unwrap().is_empty());
    }

    #[test]
    fn a_removed_accounts_pull_requests_leave_the_lists() {
        let core = Core::in_memory();
        let kept = core
            .keep_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        let at: jiff::Timestamp = "2026-11-04T09:00:00Z".parse().unwrap();
        let pull = redpen_core::Pull {
            account: kept.id,
            viewer: "me".into(),
            repo: "o/r".into(),
            number: 2,
            title: "Mine".into(),
            body: String::new(),
            branch: "b".into(),
            base: "main".into(),
            url: "https://github.com/o/r/pull/2".into(),
            author: "me".into(),
            draft: false,
            opened: at,
            activity: at,
            head: "h".into(),
            last_commit_at: Some(at),
            last_reply: None,
            requested: vec![],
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
        };
        core.database().cache_pulls(kept.id, &[pull]).unwrap();
        let rows = |core: &Core| -> usize {
            core.load_queue()
                .unwrap()
                .iter()
                .map(|section| section.pulls.len())
                .sum()
        };
        assert_eq!(rows(&core), 1);
        core.remove_account(kept.id).unwrap();
        assert_eq!(rows(&core), 0);
    }

    #[test]
    fn a_host_is_typed_as_an_address_or_left_out_for_github() {
        assert_eq!(host_for(ForgeKind::GitHub, " ").unwrap(), "github.com");
        assert_eq!(
            host_for(ForgeKind::Forgejo, "https://Git.Example.com/").unwrap(),
            "git.example.com"
        );
        assert!(host_for(ForgeKind::Gitea, "").is_err());
    }

    #[test]
    fn a_forgejo_or_gitea_account_is_checked_for_its_host_and_token_before_its_forge_is_asked() {
        let core = Core::in_memory();
        let no_host = core
            .check_account(ForgeKind::Forgejo, String::new(), "t".into())
            .unwrap_err();
        assert!(no_host.to_string().contains("which host"));
        assert_eq!(
            core.check_account(
                ForgeKind::Gitea,
                "https://Gitea.Example.com/".into(),
                " t ".into()
            )
            .unwrap(),
            "gitea.example.com"
        );
        assert_eq!(
            core.check_account(ForgeKind::GitHub, String::new(), "t".into())
                .unwrap(),
            "github.com"
        );
    }

    #[test]
    fn adding_an_account_with_no_token_asks_for_one_before_asking_the_forge() {
        let error = Core::in_memory()
            .add_account(ForgeKind::GitHub, String::new(), "  ".into())
            .unwrap_err();
        assert!(error.to_string().contains("Paste a token"));
    }

    #[test]
    fn checking_whether_gh_is_signed_in_returns_without_error() {
        let _ = Core::in_memory().gh_signed_in();
    }
}
