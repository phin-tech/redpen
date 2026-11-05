//! The app's database (`redpen_core::database`), opened once at launch: `data.sqlite` beside the settings,
//! or in memory for captures, made-up data and tests, so they never touch anyone's data.

use std::collections::HashMap;

use gpui_kit::*;
use jiff::Timestamp;
use redpen_core::database::{Database, DatabaseError};
use redpen_core::{Account, Comment, Forge, Hold, Pull, Seen, TokenSource};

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
    cx.set_global(Data(database));
}

/// Uses the database, if there is one, saying in the log what went wrong.
fn with<T: Default>(
    cx: &App,
    what: &str,
    use_it: impl FnOnce(&Database) -> Result<T, DatabaseError>,
) -> T {
    let Some(Data(Some(database))) = cx.try_global::<Data>() else {
        return T::default();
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

pub fn mark(key: &str, mark: &str, cx: &App) {
    with(cx, "not marked", |database| database.mark(key, mark));
}

pub fn unmark(key: &str, mark: Option<&str>, cx: &App) {
    with(cx, "not unmarked", |database| database.unmark(key, mark));
}

pub fn holds(cx: &App) -> HashMap<String, Hold> {
    with(cx, "no holds", Database::holds)
}

pub fn hold(pull: &str, hold: &Hold, cx: &App) {
    with(cx, "not held", |database| database.hold(pull, hold));
}

pub fn release(pull: &str, cx: &App) {
    with(cx, "not released", |database| database.release(pull));
}

pub fn forget_holds_except(open: &[String], cx: &App) {
    with(cx, "holds not tidied", |database| {
        database.forget_holds_except(open)
    });
}
