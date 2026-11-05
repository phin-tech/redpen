//! Asks each Forge for the open pull requests that concern you, and turns its answer into `redpen_core::Pull`s. Every
//! call blocks, so the app makes them off its main thread.

mod gitea;
mod github;
pub mod token;

use std::time::Duration;

use redpen_core::{Account, Comment, Forge, Pull};

pub use github::viewer as github_viewer;

/// Who `token` signs in as on `host`: how a token pasted into Settings is checked before it's kept.
pub fn viewer(forge: Forge, host: &str, token: &str) -> anyhow::Result<String> {
    match forge {
        Forge::GitHub => github::viewer(host, token),
        Forge::Forgejo | Forge::Gitea => gitea::viewer(host, token),
    }
}

/// Which of a fetch's searches a [`Step`] is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    AskedOfYou,
    Reviewed,
    Yours,
    Followed,
}

/// What a fetch is doing, said as it goes, so the app can show more than a spinner while it waits, and the log says
/// how far a slow one got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Asking for a search's pull requests, with how many it's found so far.
    Searching { search: Search, found: usize },
    /// The Forge was too slow with a page, so it's asked again for this many.
    Fewer(u32),
    /// Asking about each pull request in turn, as Forgejo and Gitea take a call apiece.
    Checking { done: usize, of: usize },
    /// Asking which pull requests are in stacks GitHub keeps.
    Stacks,
}

/// Every open pull request that might concern you on `account`: asked of you or a team, reviewed by you, or yours.
/// Which list each goes in is `Pull::place`'s to say. `known` is what was fetched last time, which a Forge that
/// takes a call per pull request uses in place of asking again about one that hasn't changed. `say` hears each
/// [`Step`] as it's taken.
pub fn fetch(account: &Account, known: &[Pull], say: &dyn Fn(Step)) -> anyhow::Result<Vec<Pull>> {
    let token = token::get(account)?;
    let mut pulls = match account.forge {
        Forge::GitHub => github::fetch(account, &token, say)?,
        Forge::Forgejo | Forge::Gitea => gitea::fetch(account, &token, known, say)?,
    };
    // However a pull request was found, it's in a followed repository if its repository is followed.
    for pull in &mut pulls {
        pull.followed = account
            .follows
            .iter()
            .any(|repo| repo.eq_ignore_ascii_case(&pull.repo));
    }
    // Only the organizations named, for a Forge whose searches can't be narrowed to them, but whatever's followed.
    pulls.retain(|pull| pull.followed || account.brings(&pull.repo));
    Ok(pulls)
}

/// Everything said on `pull`, oldest first: replies, reviews and comments on lines.
pub fn conversation(account: &Account, pull: &Pull) -> anyhow::Result<Vec<Comment>> {
    let token = token::get(account)?;
    let comments = match account.forge {
        Forge::GitHub => github::conversation(account, &token, pull)?,
        Forge::Forgejo | Forge::Gitea => gitea::conversation(account, &token, pull)?,
    };
    Ok(redpen_core::conversation(comments))
}

/// An agent that gives up rather than hang the refresh.
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent(concat!("Red Pen/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// The later of two times, either of which may be missing.
fn latest(times: impl IntoIterator<Item = jiff::Timestamp>) -> Option<jiff::Timestamp> {
    times.into_iter().max()
}
