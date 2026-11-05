//! The app's database (`redpen_core::database`), opened once at launch: `data.sqlite` beside the settings,
//! or in memory for captures, made-up data and tests, so they never touch anyone's data.

use std::collections::HashMap;

use gpui_kit::*;
use jiff::Timestamp;
use redpen_core::database::{Database, DatabaseError};
use redpen_core::{Account, Comment, Forge, Pull, Seen, TokenSource};

use crate::{queue, settings};

struct Data(Option<Database>);

impl Global for Data {}

pub fn init(cx: &mut App) {
    let path = settings::file("data.sqlite").filter(|_| !queue::showing_sample() && !cfg!(test));
    let opened = match path {
        Some(path) => Database::open(&path),
        None => Database::in_memory(),
    };
    let database = opened
        .inspect_err(|error| tracing::error!("no database: {error}"))
        .ok();
    // The made-up pull requests come through a made-up Account, so Settings has one to show too.
    if queue::showing_sample()
        && let Some(database) = &database
    {
        let _ = database.add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh);
    }
    cx.set_global(Data(database));
}

/// Uses the database, if there is one, saying in the log what went wrong.
fn with<T: Default>(
    cx: &App,
    what: &str,
    use_it: impl FnOnce(&Database) -> Result<T, DatabaseError>,
) -> T {
    with_in(None, cx, what, use_it)
}

/// Uses `own`, a database apart from the app's such as the examples keep, or else the app's.
pub fn with_in<T: Default>(
    own: Option<&Database>,
    cx: &App,
    what: &str,
    use_it: impl FnOnce(&Database) -> Result<T, DatabaseError>,
) -> T {
    let database = match (own, cx.try_global::<Data>()) {
        (Some(own), _) => own,
        (None, Some(Data(Some(database)))) => database,
        (None, _) => return T::default(),
    };
    use_it(database)
        .inspect_err(|error| tracing::warn!("{what}: {error}"))
        .unwrap_or_default()
}

pub fn accounts(cx: &App) -> Vec<Account> {
    with(cx, "no accounts", Database::accounts)
}

pub fn add_account(forge: Forge, host: &str, login: &str, token: TokenSource, cx: &App) {
    with(cx, "account not added", |database| {
        database.add_account(forge, host, login, token).map(|_| ())
    });
}

pub fn remove_account(id: i64, cx: &App) {
    with(cx, "account not removed", |database| {
        database.remove_account(id)
    });
}

pub fn follow(account: i64, repo: &str, cx: &App) {
    with(cx, "not followed", |database| {
        database.follow(account, repo)
    });
}

pub fn set_orgs(account: i64, orgs: &[String], cx: &App) {
    with(cx, "organizations not kept", |database| {
        database.set_orgs(account, orgs)
    });
}

pub fn unfollow(account: i64, repo: &str, cx: &App) {
    with(cx, "not unfollowed", |database| {
        database.unfollow(account, repo)
    });
}

pub fn cached_pulls(cx: &App) -> Vec<Pull> {
    with(cx, "nothing cached", Database::cached_pulls)
}

/// When the cache was last brought up to date by every Account, if it has been.
pub fn fetched(cx: &App) -> Option<Timestamp> {
    with(cx, "no fetch time", Database::fetched)
}

pub fn cache_pulls(account: i64, pulls: &[Pull], cx: &App) {
    with(cx, "pull requests not cached", |database| {
        database.cache_pulls(account, pulls)
    });
}

pub fn conversation(key: &str, activity: Timestamp, cx: &App) -> Option<Vec<Comment>> {
    with(cx, "no cached conversation", |database| {
        database.conversation(key, activity)
    })
}

pub fn cache_conversation(key: &str, activity: Timestamp, comments: &[Comment], cx: &App) {
    with(cx, "conversation not cached", |database| {
        database.cache_conversation(key, activity, comments)
    });
}

pub fn seen(cx: &App) -> HashMap<String, Seen> {
    with(cx, "nothing seen", Database::seen)
}

/// Notes `pull` as you've seen it, as a test that starts from what you'd seen before does.
#[cfg(test)]
pub fn look(pull: &Pull, cx: &App) {
    with(cx, "not noted as seen", |database| database.look(pull));
}

pub fn note_unseen(pulls: &[Pull], looked: bool, cx: &App) {
    with(cx, "not noted", |database| {
        database.note_unseen(pulls, looked)
    });
}

pub fn marks(cx: &App) -> HashMap<String, Vec<String>> {
    with(cx, "no marks", Database::marks)
}

pub fn forget_holds_except(open: &[String], cx: &App) {
    with(cx, "holds not tidied", |database| {
        database.forget_holds_except(open)
    });
}
