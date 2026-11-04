//! Asks each Forge for the open pull requests that concern you, and turns its answer into `redpen_core::Pull`s. Every
//! call blocks, so the app makes them off its main thread.

mod gitea;
mod github;
pub mod token;

use std::time::Duration;

use redpen_core::{Account, Comment, Forge, Pull};

pub use github::viewer as github_viewer;

/// Every open pull request that might concern you on `account`: asked of you or a team, reviewed by you, or yours.
/// Which list each goes in is `Pull::place`'s to say.
pub fn fetch(account: &Account) -> anyhow::Result<Vec<Pull>> {
    let token = token::get(account)?;
    match account.forge {
        Forge::GitHub => github::fetch(account, &token),
        Forge::Forgejo | Forge::Gitea => gitea::fetch(account, &token),
    }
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
