//! The app's data in SQLite: one file in `~/.config/redpen`, opened by the app, brought up to date by [`MIGRATIONS`].
//! Each migration runs once, in order, recorded in SQLite's `user_version`, so a newer app upgrades an older file and
//! an older app refuses a newer one rather than damage it.

use std::path::Path;

use std::collections::HashMap;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension as _, params};

use crate::{Account, Comment, Forge, Hold, Pull, Seen, TokenSource};

/// The schema, a step at a time. Only ever add to the end: a released step has run on someone's data.
const MIGRATIONS: &[&str] = &[
    // 1: Accounts, and the Snoozes and Dismisses on pull requests, by `Pull::key`.
    "CREATE TABLE accounts (
        id INTEGER PRIMARY KEY,
        forge TEXT NOT NULL,
        host TEXT NOT NULL,
        login TEXT NOT NULL,
        token TEXT NOT NULL,
        UNIQUE (host, login)
    );
    CREATE TABLE holds (
        pull TEXT PRIMARY KEY,
        until TEXT,
        since TEXT NOT NULL,
        place TEXT NOT NULL
    );",
    // 2: the repositories each Account follows.
    "CREATE TABLE follows (
        account INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
        repo TEXT NOT NULL,
        PRIMARY KEY (account, repo)
    );",
    // 3: the last of each Account's pull requests and what's been said on them, so a launch shows them at once
    // and an unchanged pull request needn't be asked about again.
    "CREATE TABLE pulls (
        key TEXT PRIMARY KEY,
        account INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
        pull TEXT NOT NULL
    );
    CREATE TABLE conversations (
        key TEXT PRIMARY KEY,
        activity TEXT NOT NULL,
        comments TEXT NOT NULL
    );",
    // 4: what each pull request was like when you last looked at it, by `Pull::key`.
    "CREATE TABLE seen (
        key TEXT PRIMARY KEY,
        seen TEXT NOT NULL
    );",
    // 5: your marks on pull requests, such as waiting-for-author, by `Pull::key`.
    "CREATE TABLE marks (
        key TEXT PRIMARY KEY,
        mark TEXT NOT NULL
    );",
    // 6: when each Account's pull requests were last fetched, so a launch soon after needn't ask again.
    "CREATE TABLE fetched (
        account INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
        at TEXT NOT NULL
    );",
    // 7: several marks on one pull request, each a row, kept in the order they were put on.
    "CREATE TABLE marked (
        key TEXT NOT NULL,
        mark TEXT NOT NULL,
        PRIMARY KEY (key, mark)
    );
    INSERT INTO marked (key, mark) SELECT key, mark FROM marks;
    DROP TABLE marks;
    ALTER TABLE marked RENAME TO marks;",
    // 8: the organizations an Account brings pull requests from, when it's not every one.
    "CREATE TABLE orgs (
        account INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
        org TEXT NOT NULL,
        PRIMARY KEY (account, org)
    );",
];

#[derive(Debug, thiserror::Error)]
pub enum DatabaseError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("the data is from a newer version of Red Pen (schema {found}, this one knows {known})")]
    TooNew { found: usize, known: usize },
}

pub struct Database {
    connection: Connection,
}

impl Database {
    /// Opens the database at `path`, making it if need be, and brings it up to date.
    pub fn open(path: &Path) -> Result<Database, DatabaseError> {
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        Database::migrate(Connection::open(path)?)
    }

    /// A database that lives only as long as it's held, for tests.
    pub fn in_memory() -> Result<Database, DatabaseError> {
        Database::migrate(Connection::open_in_memory()?)
    }

    fn migrate(mut connection: Connection) -> Result<Database, DatabaseError> {
        // Several windows, or a second copy of the app, may write at once.
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let found: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let found = usize::try_from(found).unwrap_or(0);
        if found > MIGRATIONS.len() {
            return Err(DatabaseError::TooNew {
                found,
                known: MIGRATIONS.len(),
            });
        }
        for (step, sql) in MIGRATIONS.iter().enumerate().skip(found) {
            let transaction = connection.transaction()?;
            transaction.execute_batch(sql)?;
            transaction.pragma_update(None, "user_version", step as i64 + 1)?;
            transaction.commit()?;
        }
        Ok(Database { connection })
    }

    pub fn accounts(&self) -> Result<Vec<Account>, DatabaseError> {
        let mut statement = self
            .connection
            .prepare("SELECT id, forge, host, login, token FROM accounts ORDER BY id")?;
        let rows = statement.query_map([], |row| {
            let forge: String = row.get(1)?;
            let token: String = row.get(4)?;
            Ok(Account {
                id: row.get(0)?,
                forge: Forge::from_key(&forge).unwrap_or(Forge::GitHub),
                host: row.get(2)?,
                login: row.get(3)?,
                token: if token == "gh" {
                    TokenSource::Gh
                } else {
                    TokenSource::Keychain
                },
                follows: vec![],
                orgs: vec![],
            })
        })?;
        let mut accounts: Vec<Account> = rows.collect::<Result<_, _>>()?;
        let mut follows = self
            .connection
            .prepare("SELECT repo FROM follows WHERE account = ?1 ORDER BY repo")?;
        let mut orgs = self
            .connection
            .prepare("SELECT org FROM orgs WHERE account = ?1 ORDER BY rowid")?;
        for account in &mut accounts {
            account.follows = follows
                .query_map(params![account.id], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            account.orgs = orgs
                .query_map(params![account.id], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
        }
        Ok(accounts)
    }

    /// Has an Account bring pull requests from only `orgs`' repositories, or with none, from every one.
    pub fn set_orgs(&self, account: i64, orgs: &[String]) -> Result<(), DatabaseError> {
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute("DELETE FROM orgs WHERE account = ?1", params![account])?;
        for org in orgs {
            transaction.execute(
                "INSERT OR IGNORE INTO orgs (account, org) VALUES (?1, ?2)",
                params![account, org],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Forgets an Account, and the repositories it follows.
    pub fn remove_account(&self, id: i64) -> Result<(), DatabaseError> {
        self.connection
            .execute("DELETE FROM accounts WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Follows `repo` (`owner/name`) through an Account.
    pub fn follow(&self, account: i64, repo: &str) -> Result<(), DatabaseError> {
        self.connection.execute(
            "INSERT OR IGNORE INTO follows (account, repo) VALUES (?1, ?2)",
            params![account, repo],
        )?;
        Ok(())
    }

    pub fn unfollow(&self, account: i64, repo: &str) -> Result<(), DatabaseError> {
        self.connection.execute(
            "DELETE FROM follows WHERE account = ?1 AND repo = ?2",
            params![account, repo],
        )?;
        Ok(())
    }

    /// Adds an Account, or finds the one already there for the same user on the same host. Gives its id.
    pub fn add_account(
        &self,
        forge: Forge,
        host: &str,
        login: &str,
        token: TokenSource,
    ) -> Result<i64, DatabaseError> {
        let token = match token {
            TokenSource::Gh => "gh",
            TokenSource::Keychain => "keychain",
        };
        let found: Option<i64> = self
            .connection
            .query_row(
                "SELECT id FROM accounts WHERE host = ?1 AND login = ?2",
                params![host, login],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = found {
            return Ok(id);
        }
        self.connection.execute(
            "INSERT INTO accounts (forge, host, login, token) VALUES (?1, ?2, ?3, ?4)",
            params![forge.key(), host, login, token],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    /// Every Account's pull requests as they were last fetched. One that no longer reads is left out.
    pub fn cached_pulls(&self) -> Result<Vec<Pull>, DatabaseError> {
        let mut statement = self.connection.prepare("SELECT pull FROM pulls")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut pulls = vec![];
        for json in rows {
            if let Ok(pull) = serde_json::from_str(&json?) {
                pulls.push(pull);
            }
        }
        Ok(pulls)
    }

    /// When the Account fetched longest ago last fetched its pull requests: how old the cache is. None if an Account
    /// hasn't fetched yet, or there are none, since then there's nothing to go on.
    pub fn fetched(&self) -> Result<Option<Timestamp>, DatabaseError> {
        let mut statement = self.connection.prepare(
            "SELECT fetched.at FROM accounts LEFT JOIN fetched ON fetched.account = accounts.id",
        )?;
        let times: Vec<Option<String>> = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        // Compared as times, not text, since a timestamp's text varies in length with its fraction of a second.
        let mut oldest: Option<Timestamp> = None;
        for at in &times {
            let Some(at) = at.as_deref().and_then(|at| at.parse().ok()) else {
                return Ok(None);
            };
            oldest = Some(oldest.map_or(at, |oldest: Timestamp| oldest.min(at)));
        }
        Ok(oldest)
    }

    /// Keeps `pulls` as all of `account`'s, in place of what was kept before, fetched now.
    pub fn cache_pulls(&self, account: i64, pulls: &[Pull]) -> Result<(), DatabaseError> {
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute(
            "INSERT OR REPLACE INTO fetched (account, at) VALUES (?1, ?2)",
            params![account, Timestamp::now().to_string()],
        )?;
        transaction.execute("DELETE FROM pulls WHERE account = ?1", params![account])?;
        for pull in pulls {
            let json = serde_json::to_string(pull).unwrap_or_default();
            transaction.execute(
                "INSERT OR REPLACE INTO pulls (key, account, pull) VALUES (?1, ?2, ?3)",
                params![pull.key(), account, json],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// What was said on the pull request `key` names, if it was kept as of `activity`.
    pub fn conversation(
        &self,
        key: &str,
        activity: Timestamp,
    ) -> Result<Option<Vec<Comment>>, DatabaseError> {
        let found: Option<String> = self
            .connection
            .query_row(
                "SELECT comments FROM conversations WHERE key = ?1 AND activity = ?2",
                params![key, activity.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.and_then(|json| serde_json::from_str(&json).ok()))
    }

    pub fn cache_conversation(
        &self,
        key: &str,
        activity: Timestamp,
        comments: &[Comment],
    ) -> Result<(), DatabaseError> {
        self.connection.execute(
            "INSERT OR REPLACE INTO conversations (key, activity, comments) VALUES (?1, ?2, ?3)",
            params![
                key,
                activity.to_string(),
                serde_json::to_string(comments).unwrap_or_default()
            ],
        )?;
        Ok(())
    }

    /// What every pull request was like when you last looked, by `Pull::key`.
    pub fn seen(&self) -> Result<HashMap<String, Seen>, DatabaseError> {
        let mut statement = self.connection.prepare("SELECT key, seen FROM seen")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut seen = HashMap::new();
        for row in rows {
            let (key, json) = row?;
            if let Ok(snapshot) = serde_json::from_str(&json) {
                seen.insert(key, snapshot);
            }
        }
        Ok(seen)
    }

    /// Notes `pull` as you see it now.
    pub fn look(&self, pull: &Pull) -> Result<(), DatabaseError> {
        let json = serde_json::to_string(&Seen::of(pull, true)).unwrap_or_default();
        self.connection.execute(
            "INSERT OR REPLACE INTO seen (key, seen) VALUES (?1, ?2)",
            params![pull.key(), json],
        )?;
        Ok(())
    }

    /// Notes each of `pulls` that hasn't been, as it is now, so later changes show. With `looked` false, they show as
    /// new; the first time Red Pen fetches, nothing is new, so it's true then.
    pub fn note_unseen(&self, pulls: &[Pull], looked: bool) -> Result<(), DatabaseError> {
        let transaction = self.connection.unchecked_transaction()?;
        for pull in pulls {
            let json = serde_json::to_string(&Seen::of(pull, looked)).unwrap_or_default();
            transaction.execute(
                "INSERT OR IGNORE INTO seen (key, seen) VALUES (?1, ?2)",
                params![pull.key(), json],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Your marks on pull requests, by `Pull::key`, each pull request's in the order they were put on.
    pub fn marks(&self) -> Result<HashMap<String, Vec<String>>, DatabaseError> {
        let mut statement = self
            .connection
            .prepare("SELECT key, mark FROM marks ORDER BY rowid")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut marks: HashMap<String, Vec<String>> = HashMap::new();
        for row in rows {
            let (key, mark) = row?;
            marks.entry(key).or_default().push(mark);
        }
        Ok(marks)
    }

    /// Puts `mark` on the pull request `key` names, beside any others. One it has already stays where it was.
    pub fn mark(&self, key: &str, mark: &str) -> Result<(), DatabaseError> {
        self.connection.execute(
            "INSERT OR IGNORE INTO marks (key, mark) VALUES (?1, ?2)",
            params![key, mark],
        )?;
        Ok(())
    }

    /// Takes `mark` off the pull request `key` names, or with none, every mark.
    pub fn unmark(&self, key: &str, mark: Option<&str>) -> Result<(), DatabaseError> {
        match mark {
            Some(mark) => self.connection.execute(
                "DELETE FROM marks WHERE key = ?1 AND mark = ?2",
                params![key, mark],
            )?,
            None => self
                .connection
                .execute("DELETE FROM marks WHERE key = ?1", params![key])?,
        };
        Ok(())
    }

    pub fn holds(&self) -> Result<HashMap<String, Hold>, DatabaseError> {
        let mut statement = self
            .connection
            .prepare("SELECT pull, until, since, place FROM holds")?;
        let time = |text: String| text.parse().unwrap_or(Timestamp::UNIX_EPOCH);
        let rows = statement.query_map([], |row| {
            let until: Option<String> = row.get(1)?;
            Ok((
                row.get::<_, String>(0)?,
                Hold {
                    until: until.map(time),
                    since: time(row.get(2)?),
                    place: row.get(3)?,
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Snoozes or Dismisses the pull request `pull` names, in place of any hold it had.
    pub fn hold(&self, pull: &str, hold: &Hold) -> Result<(), DatabaseError> {
        self.connection.execute(
            "INSERT OR REPLACE INTO holds (pull, until, since, place) VALUES (?1, ?2, ?3, ?4)",
            params![
                pull,
                hold.until.map(|until| until.to_string()),
                hold.since.to_string(),
                hold.place
            ],
        )?;
        Ok(())
    }

    /// Takes a hold off, as Undo does.
    pub fn release(&self, pull: &str) -> Result<(), DatabaseError> {
        self.connection
            .execute("DELETE FROM holds WHERE pull = ?1", params![pull])?;
        Ok(())
    }

    /// Forgets the holds and conversations of pull requests no longer open, the ones not in `open`.
    pub fn forget_holds_except(&self, open: &[String]) -> Result<(), DatabaseError> {
        let holds = self.holds()?;
        for pull in holds.keys().filter(|pull| !open.contains(pull)) {
            self.release(pull)?;
        }
        let mut statement = self.connection.prepare("SELECT DISTINCT key FROM marks")?;
        let marked: Vec<String> = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for key in marked.iter().filter(|key| !open.contains(key)) {
            self.connection
                .execute("DELETE FROM marks WHERE key = ?1", params![key])?;
        }
        let mut statement = self.connection.prepare("SELECT key FROM seen")?;
        let noted: Vec<String> = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for key in noted.iter().filter(|key| !open.contains(key)) {
            self.connection
                .execute("DELETE FROM seen WHERE key = ?1", params![key])?;
        }
        let mut statement = self.connection.prepare("SELECT key FROM conversations")?;
        let kept: Vec<String> = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for key in kept.iter().filter(|key| !open.contains(key)) {
            self.connection
                .execute("DELETE FROM conversations WHERE key = ?1", params![key])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Database, DatabaseError, MIGRATIONS};
    use crate::{Forge, Hold, TokenSource};
    use jiff::Timestamp;

    #[test]
    fn an_account_is_added_once() {
        let database = Database::in_memory().unwrap();
        let first = database
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        let again = database
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        assert_eq!(first, again);
        let accounts = database.accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].token, TokenSource::Gh);
    }

    #[test]
    fn an_account_follows_repositories_until_it_is_removed() {
        let database = Database::in_memory().unwrap();
        let id = database
            .add_account(
                Forge::Forgejo,
                "git.phin.tech",
                "sam",
                TokenSource::Keychain,
            )
            .unwrap();
        database.follow(id, "sam/redpen").unwrap();
        database.follow(id, "sam/redpen").unwrap();
        database.follow(id, "sam/gpu-template").unwrap();
        database.unfollow(id, "sam/gpu-template").unwrap();
        assert_eq!(database.accounts().unwrap()[0].follows, ["sam/redpen"]);
        database.remove_account(id).unwrap();
        assert!(database.accounts().unwrap().is_empty());
        let left: i64 = database
            .connection
            .query_row("SELECT count(*) FROM follows", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn pulls_and_conversations_are_kept_until_they_close() {
        let database = Database::in_memory().unwrap();
        let id = database
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        let mut pull = crate::pull::tests::pull(1);
        pull.account = id;
        database.cache_pulls(id, &[pull.clone()]).unwrap();
        assert_eq!(database.cached_pulls().unwrap(), [pull.clone()]);
        let said = vec![crate::Comment {
            author: "ana".to_string(),
            at: pull.activity,
            body: "Looks good".to_string(),
            kind: crate::CommentKind::Reply,
            bot: false,
        }];
        database
            .cache_conversation(&pull.key(), pull.activity, &said)
            .unwrap();
        assert_eq!(
            database.conversation(&pull.key(), pull.activity).unwrap(),
            Some(said)
        );
        let later = pull.activity + jiff::SignedDuration::from_secs(60);
        assert_eq!(
            database.conversation(&pull.key(), later).unwrap(),
            None,
            "stale after news"
        );
        database.forget_holds_except(&[]).unwrap();
        assert_eq!(
            database.conversation(&pull.key(), pull.activity).unwrap(),
            None
        );
        database.cache_pulls(id, &[]).unwrap();
        assert!(database.cached_pulls().unwrap().is_empty());
    }

    #[test]
    fn the_cache_is_as_old_as_the_account_fetched_longest_ago() {
        let database = Database::in_memory().unwrap();
        assert_eq!(database.fetched().unwrap(), None, "no accounts");
        let work = database
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        let home = database
            .add_account(
                Forge::Forgejo,
                "git.example.com",
                "me",
                TokenSource::Keychain,
            )
            .unwrap();
        let before = Timestamp::now();
        database.cache_pulls(work, &[]).unwrap();
        assert_eq!(database.fetched().unwrap(), None, "one hasn't fetched");
        database.cache_pulls(home, &[]).unwrap();
        let first = database.fetched().unwrap().expect("both have");
        assert!(first >= before);
        database.cache_pulls(home, &[]).unwrap();
        assert_eq!(
            database.fetched().unwrap(),
            Some(first),
            "the older one counts"
        );
        database.remove_account(work).unwrap();
        assert!(database.fetched().unwrap().unwrap() >= first);
    }

    #[test]
    fn what_you_saw_is_noted_once_and_updated_when_you_look() {
        let database = Database::in_memory().unwrap();
        let mut pull = crate::pull::tests::pull(1);
        database
            .note_unseen(std::slice::from_ref(&pull), false)
            .unwrap();
        assert!(!database.seen().unwrap()[&pull.key()].looked);
        pull.head = "c".to_string();
        database
            .note_unseen(std::slice::from_ref(&pull), true)
            .unwrap();
        assert_eq!(
            database.seen().unwrap()[&pull.key()].head,
            "b",
            "noted once"
        );
        database.look(&pull).unwrap();
        let seen = &database.seen().unwrap()[&pull.key()];
        assert!(seen.looked && seen.head == "c");
        database.forget_holds_except(&[]).unwrap();
        assert!(database.seen().unwrap().is_empty());
    }

    #[test]
    fn an_account_keeps_the_organizations_it_brings_until_they_change() {
        let database = Database::in_memory().unwrap();
        let id = database
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        assert!(database.accounts().unwrap()[0].orgs.is_empty());
        let work = ["PrefectHQ".to_string(), "prefect-labs".to_string()];
        database.set_orgs(id, &work).unwrap();
        assert_eq!(database.accounts().unwrap()[0].orgs, work);
        database.set_orgs(id, &[]).unwrap();
        assert!(
            database.accounts().unwrap()[0].orgs.is_empty(),
            "every one again"
        );
        database.set_orgs(id, &work).unwrap();
        database.remove_account(id).unwrap();
        let left: i64 = database
            .connection
            .query_row("SELECT count(*) FROM orgs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0, "gone with the Account");
    }

    #[test]
    fn a_pull_keeps_several_marks_in_the_order_they_went_on() {
        let database = Database::in_memory().unwrap();
        database.mark("1:a/b#1", "blocked").unwrap();
        database.mark("1:a/b#1", "needs-testing").unwrap();
        database.mark("1:a/b#1", "blocked").unwrap();
        assert_eq!(
            database.marks().unwrap()["1:a/b#1"],
            ["blocked", "needs-testing"]
        );
        database.unmark("1:a/b#1", Some("blocked")).unwrap();
        assert_eq!(database.marks().unwrap()["1:a/b#1"], ["needs-testing"]);
        database.mark("1:a/b#1", "logged").unwrap();
        database.unmark("1:a/b#1", None).unwrap();
        assert!(database.marks().unwrap().is_empty());
        database.mark("1:a/b#2", "blocked").unwrap();
        database.mark("1:a/b#2", "logged").unwrap();
        database.forget_holds_except(&[]).unwrap();
        assert!(database.marks().unwrap().is_empty(), "gone once it closes");
    }

    #[test]
    fn a_mark_from_before_several_were_allowed_is_kept() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        for sql in &MIGRATIONS[..6] {
            connection.execute_batch(sql).unwrap();
        }
        connection
            .execute(
                "INSERT INTO marks (key, mark) VALUES ('1:a/b#1', 'blocked')",
                [],
            )
            .unwrap();
        connection.pragma_update(None, "user_version", 6).unwrap();
        let database = Database::migrate(connection).unwrap();
        assert_eq!(database.marks().unwrap()["1:a/b#1"], ["blocked"]);
        database.mark("1:a/b#1", "logged").unwrap();
        assert_eq!(database.marks().unwrap()["1:a/b#1"], ["blocked", "logged"]);
    }

    #[test]
    fn a_hold_is_kept_replaced_and_released() {
        let database = Database::in_memory().unwrap();
        let since: Timestamp = "2026-11-04T10:00:00Z".parse().unwrap();
        let snooze = Hold {
            until: Some("2026-11-05T09:00:00Z".parse().unwrap()),
            since,
            place: "direct".to_string(),
        };
        database.hold("1:a/b#1", &snooze).unwrap();
        assert_eq!(database.holds().unwrap()["1:a/b#1"], snooze);
        let dismiss = Hold {
            until: None,
            ..snooze
        };
        database.hold("1:a/b#1", &dismiss).unwrap();
        database.hold("1:a/b#2", &dismiss).unwrap();
        assert_eq!(database.holds().unwrap()["1:a/b#1"], dismiss);
        database
            .forget_holds_except(&["1:a/b#2".to_string()])
            .unwrap();
        assert_eq!(database.holds().unwrap().len(), 1);
        database.release("1:a/b#2").unwrap();
        assert!(database.holds().unwrap().is_empty());
    }

    #[test]
    fn a_file_is_migrated_once_and_a_newer_one_is_refused() {
        let path =
            std::env::temp_dir().join(format!("redpen-db-{}/data.sqlite", std::process::id()));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        Database::open(&path)
            .unwrap()
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap();
        // Opening again runs nothing twice and keeps the data.
        assert_eq!(Database::open(&path).unwrap().accounts().unwrap().len(), 1);
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "user_version", MIGRATIONS.len() as i64 + 1)
            .unwrap();
        drop(connection);
        assert!(matches!(
            Database::open(&path),
            Err(DatabaseError::TooNew { .. })
        ));
    }
}
