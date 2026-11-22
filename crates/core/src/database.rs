//! The app's data in SQLite: one file in `~/.config/redpen`, opened by the app, brought up to date by [`MIGRATIONS`].
//! Each migration runs once, in order, recorded in SQLite's `user_version`, so a newer app upgrades an older file and
//! an older app refuses a newer one rather than damage it.

use std::path::Path;

use std::collections::HashMap;

use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension as _, params};

use crate::conflicts::{ConflictProposal, NewProposal, ProposalChoice};
use crate::notes::{Ink, Lines, NewNote, Note, Side};
use crate::rounds::{Round, verdict_from_key, verdict_key};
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
    // 9: notes on pull requests' changes, and House notes on a repository's code, which have no pull request.
    "CREATE TABLE notes (
        id INTEGER PRIMARY KEY,
        repo TEXT NOT NULL,
        pull TEXT,
        head TEXT NOT NULL,
        path TEXT NOT NULL,
        side TEXT,
        start INTEGER,
        end INTEGER,
        code TEXT NOT NULL,
        ink TEXT NOT NULL,
        body TEXT NOT NULL,
        by TEXT NOT NULL,
        at TEXT NOT NULL,
        reply_to INTEGER REFERENCES notes (id) ON DELETE CASCADE,
        resolved TEXT
    );
    CREATE INDEX notes_by_pull ON notes (pull);
    CREATE INDEX notes_by_repo ON notes (repo);",
    // 10: notes promoted to go in your next review on the Forge, and the review each went in.
    "ALTER TABLE notes ADD COLUMN promoted INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE notes ADD COLUMN posted TEXT;",
    // 11: the head commit each pull request's changes were last looked at, to show only what's new since.
    "CREATE TABLE changes_seen (
        pull TEXT PRIMARY KEY,
        head TEXT NOT NULL,
        at TEXT NOT NULL
    );",
    // 12: rounds of feedback sent to the agent writing Local Changes, by their key, and when each was handed over.
    "CREATE TABLE rounds (
        id INTEGER PRIMARY KEY,
        key TEXT NOT NULL,
        verdict TEXT NOT NULL,
        text TEXT NOT NULL,
        at TEXT NOT NULL,
        taken TEXT
    );
    CREATE INDEX rounds_by_key ON rounds (key);",
    // 13: the code a note suggests in place of the lines it's on, which goes to the Forge as a suggested change.
    "ALTER TABLE notes ADD COLUMN suggestion TEXT;",
    // 14: the Forge's review comment a note is a draft answer to, by the Forge's number for it.
    "ALTER TABLE notes ADD COLUMN answers INTEGER;",
    // 15: the tour an agent made of a pull request's changes, or of Local Changes, by their key: one each, as JSON.
    "CREATE TABLE tours (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        pull TEXT NOT NULL UNIQUE,
        tour TEXT NOT NULL,
        seen INTEGER NOT NULL DEFAULT 0
    );",
    // 16: what's been said at a tour's stops, which goes with the tour.
    "CREATE TABLE tour_thread (
        id INTEGER PRIMARY KEY,
        tour INTEGER NOT NULL REFERENCES tours (id) ON DELETE CASCADE,
        stop INTEGER NOT NULL,
        by TEXT NOT NULL,
        body TEXT NOT NULL,
        at TEXT NOT NULL
    );
    CREATE INDEX tour_thread_by_tour ON tour_thread (tour);",
    // 17: pull requests you picked to review through an Account, though they ask nothing of you, as `owner/name` and
    // their number.
    "CREATE TABLE picked (
        account INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
        repo TEXT NOT NULL,
        number INTEGER NOT NULL,
        PRIMARY KEY (account, repo, number)
    );",
    // 18: the prompts `redpen review` has had an Agent answer about a pull request (by `Pull::key`), each at the head
    // it was asked at, so a queue reviewed again asks only about what's new.
    "CREATE TABLE prompted (
        pull TEXT NOT NULL,
        prompt TEXT NOT NULL,
        head TEXT NOT NULL,
        at TEXT NOT NULL,
        PRIMARY KEY (pull, prompt)
    );",
    // 19: how many times a note's words have been changed since it was written, so an agent's note you've reworded
    // says so, and every change moves `notes_changed`.
    "ALTER TABLE notes ADD COLUMN edits INTEGER NOT NULL DEFAULT 0;",
    // 20: files of a pull request's or Local Changes' diff (by their key) marked Viewed, each with the fingerprint of
    // its part of the diff then (`diffs::fingerprint`), so a file whose changes change is no longer Viewed.
    "CREATE TABLE viewed (
        subject TEXT NOT NULL,
        path TEXT NOT NULL,
        fingerprint TEXT NOT NULL,
        PRIMARY KEY (subject, path)
    );",
    // 21: Agent-proposed conflict resolutions for a subject's conflicted hunks, keyed by hunk fingerprint so stale
    // proposals never apply to a different hunk.
    "CREATE TABLE conflict_proposals (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        subject TEXT NOT NULL,
        path TEXT NOT NULL,
        hunk_index INTEGER NOT NULL,
        hunk_hash TEXT NOT NULL,
        choice TEXT NOT NULL,
        code TEXT,
        rationale TEXT NOT NULL,
        by TEXT NOT NULL,
        at TEXT NOT NULL,
        dismissed INTEGER NOT NULL DEFAULT 0,
        UNIQUE (subject, path, hunk_hash)
    );
    CREATE INDEX conflict_proposals_by_subject ON conflict_proposals (subject);",
    // 22: how many times a tour has been updated in place (e.g. attaching a diagram), moving `notes_changed`.
    "ALTER TABLE tours ADD COLUMN edits INTEGER NOT NULL DEFAULT 0;",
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

    /// The id of the newest note, or 0: what's after it is what's been written since.
    pub fn last_note_id(&self) -> Result<i64, DatabaseError> {
        Ok(self
            .connection
            .query_row("SELECT COALESCE(MAX(id), 0) FROM notes", [], |row| {
                row.get(0)
            })?)
    }

    /// A copy of everything in this database, made at `path`, which mustn't exist yet.
    pub fn copy_to(&self, path: &Path) -> Result<(), DatabaseError> {
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        self.connection
            .execute("VACUUM INTO ?1", [path.to_string_lossy().as_ref()])?;
        Ok(())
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
                picks: vec![],
            })
        })?;
        let mut accounts: Vec<Account> = rows.collect::<Result<_, _>>()?;
        let mut follows = self
            .connection
            .prepare("SELECT repo FROM follows WHERE account = ?1 ORDER BY repo")?;
        let mut orgs = self
            .connection
            .prepare("SELECT org FROM orgs WHERE account = ?1 ORDER BY rowid")?;
        let mut picks = self
            .connection
            .prepare("SELECT repo, number FROM picked WHERE account = ?1 ORDER BY repo, number")?;
        for account in &mut accounts {
            account.picks = picks
                // SQLite keeps whole numbers signed; a pull request's number is never past them.
                .query_map(params![account.id], |row| {
                    Ok((row.get(0)?, row.get::<_, i64>(1)?.unsigned_abs()))
                })?
                .collect::<Result<_, _>>()?;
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

    /// Picks pull request `number` of `repo` (`owner/name`) to review through an Account, though it asks nothing of
    /// you, so it's fetched with the rest and listed under Picked until it closes or is put back.
    pub fn pick(&self, account: i64, repo: &str, number: u64) -> Result<(), DatabaseError> {
        self.connection.execute(
            "INSERT OR IGNORE INTO picked (account, repo, number) VALUES (?1, ?2, ?3)",
            params![account, repo, number as i64],
        )?;
        Ok(())
    }

    /// Puts back a pull request picked to review, as when it's closed or you're done with it.
    pub fn unpick(&self, account: i64, repo: &str, number: u64) -> Result<(), DatabaseError> {
        self.connection.execute(
            "DELETE FROM picked WHERE account = ?1 AND repo = ?2 AND number = ?3",
            params![account, repo, number as i64],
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

    /// Keeps `pull` with the rest of its Account's, as when it's picked between refreshes, so the agent's tools, which
    /// read what's kept, know it at once. When the Account was fetched is left as it was.
    pub fn cache_pull(&self, pull: &Pull) -> Result<(), DatabaseError> {
        let json = serde_json::to_string(pull).unwrap_or_default();
        self.connection.execute(
            "INSERT OR REPLACE INTO pulls (key, account, pull) VALUES (?1, ?2, ?3)",
            params![pull.key(), pull.account, json],
        )?;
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

    /// Keeps `note`, and says its id. A reply is kept on the lines of the note it answers.
    pub fn add_note(&self, note: &NewNote) -> Result<i64, DatabaseError> {
        let mut note = note.clone();
        if let Some(parent) = note.reply_to.and_then(|id| self.note(id).ok().flatten()) {
            note.repo = parent.repo;
            note.pull = parent.pull;
            note.path = parent.path;
            note.lines = parent.lines;
            note.code = parent.code;
        }
        self.connection.execute(
            "INSERT INTO notes (repo, pull, head, path, side, start, end, code, ink, body, by, at, reply_to, suggestion, answers)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                note.repo,
                note.pull,
                note.head,
                note.path,
                note.lines.map(|lines| lines.side.key()),
                note.lines.map(|lines| lines.start),
                note.lines.map(|lines| lines.end),
                note.code,
                note.ink.key(),
                note.body,
                note.by,
                Timestamp::now().to_string(),
                note.reply_to,
                note.suggestion,
                note.answers.map(|id| id as i64),
            ],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    /// The note with `id`, if there is one.
    pub fn note(&self, id: i64) -> Result<Option<Note>, DatabaseError> {
        Ok(self.notes_where("id = ?1", params![id])?.into_iter().next())
    }

    /// The notes on the pull request `pull` (by `Pull::key`), and the House notes on `repo`'s code, oldest first.
    pub fn notes(&self, pull: &str, repo: &str) -> Result<Vec<Note>, DatabaseError> {
        self.notes_where(
            "pull = ?1 OR (pull IS NULL AND repo = ?2 COLLATE NOCASE)",
            params![pull, repo],
        )
    }

    fn notes_where(
        &self,
        condition: &str,
        values: impl rusqlite::Params,
    ) -> Result<Vec<Note>, DatabaseError> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT id, repo, pull, head, path, side, start, end, code, ink, body, by, at, reply_to, resolved,
                    promoted, posted, suggestion, answers, edits
             FROM notes WHERE {condition} ORDER BY id"
        ))?;
        let rows = statement.query_map(values, |row| {
            let side: Option<String> = row.get(5)?;
            let start: Option<u32> = row.get(6)?;
            let end: Option<u32> = row.get(7)?;
            let lines = match (side.as_deref().and_then(Side::from_key), start, end) {
                (Some(side), Some(start), Some(end)) => Some(Lines { side, start, end }),
                _ => None,
            };
            let ink: String = row.get(9)?;
            let at: String = row.get(12)?;
            let resolved: Option<String> = row.get(14)?;
            Ok(Note {
                id: row.get(0)?,
                repo: row.get(1)?,
                pull: row.get(2)?,
                head: row.get(3)?,
                path: row.get(4)?,
                lines,
                code: row.get(8)?,
                ink: Ink::from_key(&ink).unwrap_or(Ink::Note),
                body: row.get(10)?,
                by: row.get(11)?,
                at: at.parse().unwrap_or_default(),
                reply_to: row.get(13)?,
                resolved: resolved.and_then(|at| at.parse().ok()),
                promoted: row.get(15)?,
                posted: row.get(16)?,
                suggestion: row.get(17)?,
                answers: row.get::<_, Option<i64>>(18)?.map(|id| id as u64),
                edited: row.get::<_, i64>(19)? > 0,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Resolves the note with `id` now, or with `resolved` false, opens it again.
    pub fn resolve_note(&self, id: i64, resolved: bool) -> Result<(), DatabaseError> {
        let at = resolved.then(|| Timestamp::now().to_string());
        self.connection.execute(
            "UPDATE notes SET resolved = ?2 WHERE id = ?1",
            params![id, at],
        )?;
        Ok(())
    }

    /// Puts `body` and `ink` in place of the words and ink of the note with `id`, keeping who wrote it. A House note
    /// belongs to the repository's code rather than to `pull` (by `Pull::key`), so the ink decides which it's kept on.
    pub fn edit_note(
        &self,
        id: i64,
        body: &str,
        ink: Ink,
        pull: &str,
    ) -> Result<(), DatabaseError> {
        let pull = (ink != Ink::House).then_some(pull);
        self.connection.execute(
            "UPDATE notes SET body = ?2, ink = ?3, pull = ?4, edits = edits + 1 WHERE id = ?1",
            params![id, body, ink.key(), pull],
        )?;
        Ok(())
    }

    /// The head commit `pull`'s changes were last looked at, if they have been.
    pub fn changes_seen(&self, pull: &str) -> Result<Option<String>, DatabaseError> {
        Ok(self
            .connection
            .query_row(
                "SELECT head FROM changes_seen WHERE pull = ?1",
                params![pull],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Notes that `pull`'s changes have been looked at with `head` as its head commit.
    pub fn see_changes(&self, pull: &str, head: &str) -> Result<(), DatabaseError> {
        self.connection.execute(
            "INSERT INTO changes_seen (pull, head, at) VALUES (?1, ?2, ?3)
             ON CONFLICT (pull) DO UPDATE SET head = ?2, at = ?3",
            params![pull, head, Timestamp::now().to_string()],
        )?;
        Ok(())
    }

    /// The head `pull` was at when an Agent last answered `prompt` about it, if one has.
    pub fn prompted(&self, pull: &str, prompt: &str) -> Result<Option<String>, DatabaseError> {
        Ok(self
            .connection
            .query_row(
                "SELECT head FROM prompted WHERE pull = ?1 AND prompt = ?2",
                params![pull, prompt],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Notes that an Agent answered `prompt` about `pull` with `head` as its head commit.
    pub fn set_prompted(&self, pull: &str, prompt: &str, head: &str) -> Result<(), DatabaseError> {
        self.connection.execute(
            "INSERT INTO prompted (pull, prompt, head, at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (pull, prompt) DO UPDATE SET head = ?3, at = ?4",
            params![pull, prompt, head, Timestamp::now().to_string()],
        )?;
        Ok(())
    }

    /// The files of `subject`'s diff marked Viewed, by path, each with the fingerprint of its changes then.
    pub fn viewed(&self, subject: &str) -> Result<HashMap<String, String>, DatabaseError> {
        let mut statement = self
            .connection
            .prepare("SELECT path, fingerprint FROM viewed WHERE subject = ?1")?;
        let rows = statement.query_map(params![subject], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Marks `path` in `subject`'s diff Viewed with its changes as `fingerprint` names them, or, with None, not.
    pub fn set_viewed(
        &self,
        subject: &str,
        path: &str,
        fingerprint: Option<&str>,
    ) -> Result<(), DatabaseError> {
        match fingerprint {
            Some(fingerprint) => self.connection.execute(
                "INSERT INTO viewed (subject, path, fingerprint) VALUES (?1, ?2, ?3)
                 ON CONFLICT (subject, path) DO UPDATE SET fingerprint = ?3",
                params![subject, path, fingerprint],
            )?,
            None => self.connection.execute(
                "DELETE FROM viewed WHERE subject = ?1 AND path = ?2",
                params![subject, path],
            )?,
        };
        Ok(())
    }

    /// How many open Findings each pull request has, by `Pull::key`: notes in red ink not yet resolved, not replies.
    pub fn open_findings(&self) -> Result<HashMap<String, usize>, DatabaseError> {
        let mut statement = self.connection.prepare(
            "SELECT pull, COUNT(*) FROM notes
             WHERE pull IS NOT NULL AND reply_to IS NULL AND resolved IS NULL AND ink IN ('wrong', 'consider')
             GROUP BY pull",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Puts the note with `id` in your next review on the Forge, or with `promoted` false, takes it out.
    pub fn promote_note(&self, id: i64, promoted: bool) -> Result<(), DatabaseError> {
        self.connection.execute(
            "UPDATE notes SET promoted = ?2 WHERE id = ?1",
            params![id, promoted],
        )?;
        Ok(())
    }

    /// Says the notes `ids` went in the review at `url`, and so are no longer waiting to.
    pub fn posted_notes(&self, ids: &[i64], url: &str) -> Result<(), DatabaseError> {
        for id in ids {
            self.connection.execute(
                "UPDATE notes SET posted = ?2, promoted = 0 WHERE id = ?1",
                params![id, url],
            )?;
        }
        Ok(())
    }

    /// Keeps a round of feedback on the Local Changes `key` names, saying `text`, and says its id.
    pub fn send_round(
        &self,
        key: &str,
        verdict: crate::Verdict,
        text: &str,
    ) -> Result<i64, DatabaseError> {
        self.connection.execute(
            "INSERT INTO rounds (key, verdict, text, at) VALUES (?1, ?2, ?3, ?4)",
            params![
                key,
                verdict_key(verdict),
                text,
                Timestamp::now().to_string()
            ],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    /// The oldest round on `key` not yet handed over, now noted as handed over, so a second poller or a restarted
    /// one doesn't act on it again.
    pub fn take_round(&self, key: &str) -> Result<Option<Round>, DatabaseError> {
        let transaction = self.connection.unchecked_transaction()?;
        let round = transaction
            .query_row(
                "SELECT id, key, verdict, text, at FROM rounds
                 WHERE key = ?1 AND taken IS NULL ORDER BY id LIMIT 1",
                params![key],
                |row| {
                    let verdict: String = row.get(2)?;
                    let at: String = row.get(4)?;
                    Ok(Round {
                        id: row.get(0)?,
                        key: row.get(1)?,
                        verdict: verdict_from_key(&verdict),
                        text: row.get(3)?,
                        at: at.parse().unwrap_or_default(),
                        taken: None,
                    })
                },
            )
            .optional()?;
        let Some(mut round) = round else {
            return Ok(None);
        };
        let now = Timestamp::now();
        transaction.execute(
            "UPDATE rounds SET taken = ?2 WHERE id = ?1",
            params![round.id, now.to_string()],
        )?;
        transaction.commit()?;
        round.taken = Some(now);
        Ok(Some(round))
    }

    /// Forgets the note with `id`, and its replies.
    pub fn delete_note(&self, id: i64) -> Result<(), DatabaseError> {
        self.connection
            .execute("DELETE FROM notes WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// A number that changes whenever a note is added, edited, resolved or deleted, or a tour made or ended, so a view
    /// can tell when to read them again.
    pub fn notes_changed(&self) -> Result<i64, DatabaseError> {
        Ok(self.connection.query_row(
            "SELECT COUNT(*) * 1000003 + COALESCE(MAX(id), 0) * 31 + COUNT(resolved)
                    + COALESCE(SUM(promoted), 0) * 7919 + COUNT(posted) * 104729
                    + COALESCE(SUM(edits), 0) * 179424673
                    + (SELECT COALESCE(MAX(id), 0) * 1299709 + COUNT(*) * 15485863 + COALESCE(SUM(edits), 0) * 19999999 FROM tours)
                    + (SELECT COALESCE(MAX(id), 0) * 32452843 + COUNT(*) * 49979687 FROM tour_thread)
                    + (SELECT COALESCE(MAX(id), 0) * 67867967 + COUNT(*) * 86028121 + COALESCE(SUM(dismissed), 0) * 104395301 FROM conflict_proposals)
             FROM notes",
            [],
            |row| row.get(0),
        )?)
    }

    /// Saves or replaces an Agent's proposed conflict resolution for a hunk on `subject`.
    pub fn propose_conflict(
        &self,
        subject: &str,
        proposal: &NewProposal,
    ) -> Result<i64, DatabaseError> {
        self.connection.execute(
            "INSERT INTO conflict_proposals (subject, path, hunk_index, hunk_hash, choice, code, rationale, by, at, dismissed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)
             ON CONFLICT (subject, path, hunk_hash) DO UPDATE SET
                hunk_index = excluded.hunk_index,
                choice = excluded.choice,
                code = excluded.code,
                rationale = excluded.rationale,
                by = excluded.by,
                at = excluded.at,
                dismissed = 0",
            params![
                subject,
                proposal.path,
                proposal.hunk_index as i64,
                proposal.hunk_hash,
                proposal.choice.key(),
                proposal.code,
                proposal.rationale,
                proposal.by,
                Timestamp::now().to_string(),
            ],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    /// Active (non-dismissed) conflict resolution proposals for `subject`.
    pub fn conflict_proposals(
        &self,
        subject: &str,
    ) -> Result<Vec<ConflictProposal>, DatabaseError> {
        let mut statement = self.connection.prepare(
            "SELECT id, subject, path, hunk_index, hunk_hash, choice, code, rationale, by, at, dismissed
             FROM conflict_proposals
             WHERE subject = ?1 AND dismissed = 0
             ORDER BY path, hunk_index, id",
        )?;
        let rows = statement.query_map(params![subject], |row| {
            let choice: String = row.get(5)?;
            let at: String = row.get(9)?;
            let dismissed: i64 = row.get(10)?;
            Ok(ConflictProposal {
                id: row.get(0)?,
                subject: row.get(1)?,
                path: row.get(2)?,
                hunk_index: row.get::<_, i64>(3)?.max(0) as usize,
                hunk_hash: row.get(4)?,
                choice: ProposalChoice::from_key(&choice).unwrap_or(ProposalChoice::Custom),
                code: row.get(6)?,
                rationale: row.get(7)?,
                by: row.get(8)?,
                at: at.parse().unwrap_or(Timestamp::UNIX_EPOCH),
                dismissed: dismissed != 0,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Dismisses a conflict proposal so it no longer shows on the hunk.
    pub fn dismiss_conflict_proposal(&self, id: i64) -> Result<(), DatabaseError> {
        self.connection.execute(
            "UPDATE conflict_proposals SET dismissed = 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    /// Clears all conflict proposals for `subject` once its conflicts finish or abort.
    pub fn clear_conflict_proposals(&self, subject: &str) -> Result<(), DatabaseError> {
        self.connection.execute(
            "DELETE FROM conflict_proposals WHERE subject = ?1",
            params![subject],
        )?;
        Ok(())
    }

    /// Keeps `tour` as the tour of the changes `pull` names (by `Pull::key`, or a Local Changes key), in place of any
    /// before it, and says its id.
    pub fn set_tour(&self, pull: &str, tour: &crate::tours::NewTour) -> Result<i64, DatabaseError> {
        let kept = crate::tours::Tour {
            id: 0,
            title: tour.title.clone(),
            summary: tour.summary.clone(),
            changes: tour.changes.clone(),
            watch_out: tour.watch_out.clone(),
            skipped: tour.skipped.clone(),
            diagram: tour.diagram.clone(),
            by: tour.by.clone(),
            at: Timestamp::now(),
            head: tour.head.clone(),
            seen: false,
            stops: tour.stops.clone(),
        };
        let json = serde_json::to_string(&kept).expect("a tour is plain data");
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute("DELETE FROM tours WHERE pull = ?1", params![pull])?;
        transaction.execute(
            "INSERT INTO tours (pull, tour) VALUES (?1, ?2)",
            params![pull, json],
        )?;
        let id = transaction.last_insert_rowid();
        transaction.commit()?;
        Ok(id)
    }

    /// The tour of the changes `pull` names, if there is one made on `head`, their head commit now. One made on
    /// another is forgotten, since new commits may have moved its stops.
    pub fn tour(
        &self,
        pull: &str,
        head: &str,
    ) -> Result<Option<crate::tours::Tour>, DatabaseError> {
        let row: Option<(i64, String, bool)> = self
            .connection
            .query_row(
                "SELECT id, tour, seen FROM tours WHERE pull = ?1",
                params![pull],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        // A tour that can't be read, from a newer app, is as good as none.
        let tour = row.and_then(|(id, json, seen)| {
            serde_json::from_str::<crate::tours::Tour>(&json)
                .ok()
                .map(|tour| crate::tours::Tour { id, seen, ..tour })
        });
        match tour {
            Some(tour) if tour.head == head => Ok(Some(tour)),
            Some(_) => {
                self.end_tour(pull)?;
                Ok(None)
            }
            None => Ok(None),
        }
    }

    /// Attaches or replaces the diagram on the current tour for `(pull, head)` in place, keeping its stops and
    /// thread intact. Returns `false` if there is no active tour on `head`.
    pub fn set_tour_diagram(
        &self,
        pull: &str,
        head: &str,
        diagram: crate::tours::Diagram,
    ) -> Result<bool, DatabaseError> {
        let Some(mut tour) = self.tour(pull, head)? else {
            return Ok(false);
        };
        let id = tour.id;
        tour.diagram = Some(diagram);
        let json = serde_json::to_string(&tour).expect("a tour is plain data");
        self.connection.execute(
            "UPDATE tours SET tour = ?1, edits = edits + 1 WHERE id = ?2",
            params![json, id],
        )?;
        Ok(true)
    }

    /// Says `body` at stop `stop` (from zero) of the tour with id `tour`, as `by`, and says its id.
    pub fn add_tour_said(
        &self,
        tour: i64,
        stop: usize,
        by: &str,
        body: &str,
    ) -> Result<i64, DatabaseError> {
        self.connection.execute(
            "INSERT INTO tour_thread (tour, stop, by, body, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![tour, stop as i64, by, body, Timestamp::now().to_string()],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    /// What's been said at the stops of the tour with id `tour`, oldest first.
    pub fn tour_thread(&self, tour: i64) -> Result<Vec<crate::tours::Said>, DatabaseError> {
        let mut statement = self.connection.prepare(
            "SELECT id, stop, by, body, at FROM tour_thread WHERE tour = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map(params![tour], |row| {
            let at: String = row.get(4)?;
            Ok(crate::tours::Said {
                id: row.get(0)?,
                stop: row.get::<_, i64>(1)? as usize,
                by: row.get(2)?,
                body: row.get(3)?,
                at: at.parse().unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Notes that you've been shown the tour of `pull`'s changes.
    pub fn see_tour(&self, pull: &str) -> Result<(), DatabaseError> {
        self.connection
            .execute("UPDATE tours SET seen = 1 WHERE pull = ?1", params![pull])?;
        Ok(())
    }

    /// Forgets the tour of `pull`'s changes.
    pub fn end_tour(&self, pull: &str) -> Result<(), DatabaseError> {
        self.connection
            .execute("DELETE FROM tours WHERE pull = ?1", params![pull])?;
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
    use crate::notes::{Ink, Lines, NewNote, Side};
    use crate::{Forge, Hold, TokenSource};
    use jiff::Timestamp;

    #[test]
    fn a_file_marked_viewed_is_kept_with_its_fingerprint_until_unmarked() {
        let database = Database::in_memory().unwrap();
        database
            .set_viewed("1:acme/api#1", "src/a.rs", Some("aaa"))
            .unwrap();
        database
            .set_viewed("1:acme/api#1", "src/a.rs", Some("bbb"))
            .unwrap();
        database
            .set_viewed("1:acme/api#2", "src/a.rs", Some("ccc"))
            .unwrap();
        let viewed = database.viewed("1:acme/api#1").unwrap();
        assert_eq!(viewed.get("src/a.rs").map(String::as_str), Some("bbb"));
        assert_eq!(viewed.len(), 1);
        database
            .set_viewed("1:acme/api#1", "src/a.rs", None)
            .unwrap();
        assert!(database.viewed("1:acme/api#1").unwrap().is_empty());
    }

    #[test]
    fn conflict_proposals_are_kept_replaced_dismissed_and_cleared() {
        use crate::conflicts::{NewProposal, ProposalChoice};
        let database = Database::in_memory().unwrap();
        let before = database.notes_changed().unwrap();
        let id = database
            .propose_conflict(
                "local:/src/app#feat",
                &NewProposal {
                    path: "src/lib.rs".into(),
                    hunk_index: 0,
                    hunk_hash: "h1".into(),
                    choice: ProposalChoice::Incoming,
                    code: None,
                    rationale: "Incoming handles timeouts.".into(),
                    by: "Claude Code".into(),
                },
            )
            .unwrap();
        assert_ne!(database.notes_changed().unwrap(), before);
        let list = database.conflict_proposals("local:/src/app#feat").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].choice, ProposalChoice::Incoming);

        // Replacing same hunk updates in place.
        database
            .propose_conflict(
                "local:/src/app#feat",
                &NewProposal {
                    path: "src/lib.rs".into(),
                    hunk_index: 0,
                    hunk_hash: "h1".into(),
                    choice: ProposalChoice::Custom,
                    code: Some("retry(4)\n".into()),
                    rationale: "Keep both values averaged.".into(),
                    by: "Claude Code".into(),
                },
            )
            .unwrap();
        let list = database.conflict_proposals("local:/src/app#feat").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].choice, ProposalChoice::Custom);
        assert_eq!(list[0].code.as_deref(), Some("retry(4)\n"));

        let mid = database.notes_changed().unwrap();
        database.dismiss_conflict_proposal(id).unwrap();
        assert_ne!(database.notes_changed().unwrap(), mid);
        assert!(
            database
                .conflict_proposals("local:/src/app#feat")
                .unwrap()
                .is_empty()
        );
        database
            .clear_conflict_proposals("local:/src/app#feat")
            .unwrap();
    }

    #[test]
    fn a_prompt_answered_is_kept_by_pull_request_and_prompt_at_the_latest_head() {
        let database = Database::in_memory().unwrap();
        assert_eq!(database.prompted("1:acme/api#1", "review").unwrap(), None);
        database
            .set_prompted("1:acme/api#1", "review", "aaa")
            .unwrap();
        database
            .set_prompted("1:acme/api#1", "review", "bbb")
            .unwrap();
        database
            .set_prompted("1:acme/api#1", "risks", "aaa")
            .unwrap();
        assert_eq!(
            database
                .prompted("1:acme/api#1", "review")
                .unwrap()
                .as_deref(),
            Some("bbb")
        );
        assert_eq!(
            database
                .prompted("1:acme/api#1", "risks")
                .unwrap()
                .as_deref(),
            Some("aaa")
        );
    }

    #[test]
    fn a_tour_is_kept_for_its_changes_replaced_by_the_next_and_ends() {
        use crate::tours::{NewTour, Stop};
        let database = Database::in_memory().unwrap();
        let tour = |title: &str| NewTour {
            title: title.into(),
            summary: String::new(),
            changes: vec![],
            watch_out: vec![],
            skipped: None,
            diagram: None,
            by: "Claude Code".into(),
            head: "h1".into(),
            stops: vec![Stop {
                chapter: None,
                path: "src/pool.rs".into(),
                lines: Some(Lines {
                    side: Side::New,
                    start: 3,
                    end: 4,
                }),
                code: "pub struct Pool {".into(),
                title: "The pool".into(),
                body: "Start here.".into(),
                watch_out: None,
            }],
        };
        assert_eq!(database.tour("acme/api#1", "h1").unwrap(), None);
        let before = database.notes_changed().unwrap();
        let first = database
            .set_tour("acme/api#1", &tour("Moving to tokio"))
            .unwrap();
        let kept = database.tour("acme/api#1", "h1").unwrap().unwrap();
        assert_eq!(
            (kept.id, kept.title.as_str(), kept.stops.len()),
            (first, "Moving to tokio", 1)
        );
        assert_eq!(kept.stops[0].lines.map(|lines| lines.end), Some(4));
        assert_ne!(
            database.notes_changed().unwrap(),
            before,
            "a view should read it"
        );
        // Another for the same changes takes its place, as a new tour, and another pull request has its own.
        let second = database.set_tour("acme/api#1", &tour("Again")).unwrap();
        assert!(second > first);
        assert_eq!(
            database.tour("acme/api#1", "h1").unwrap().unwrap().title,
            "Again"
        );
        database.set_tour("acme/api#2", &tour("Other")).unwrap();
        // What's said at its stops goes with it, to the next tour or the end of this one.
        let tour_id = database.tour("acme/api#2", "h1").unwrap().unwrap().id;
        database
            .add_tour_said(tour_id, 0, "you", "Why a JoinSet?")
            .unwrap();
        database
            .add_tour_said(tour_id, 0, "Claude Code", "It cancels on drop.")
            .unwrap();
        let said = database.tour_thread(tour_id).unwrap();
        assert_eq!(
            said.iter()
                .map(|said| (said.stop, said.by.as_str(), said.body.as_str()))
                .collect::<Vec<_>>(),
            [
                (0, "you", "Why a JoinSet?"),
                (0, "Claude Code", "It cancels on drop.")
            ]
        );
        // Kept until you've seen it, and told so, and after that for as long as the head commit is the same.
        assert!(!database.tour("acme/api#2", "h1").unwrap().unwrap().seen);
        database.see_tour("acme/api#2").unwrap();
        assert!(database.tour("acme/api#2", "h1").unwrap().unwrap().seen);
        assert_eq!(
            database.tour("acme/api#2", "h1").unwrap().unwrap().title,
            "Other"
        );
        // A new commit ends it, for good, even if the old head comes back.
        assert_eq!(database.tour("acme/api#2", "h2").unwrap(), None);
        assert_eq!(database.tour("acme/api#2", "h1").unwrap(), None);
        assert!(
            database.tour_thread(tour_id).unwrap().is_empty(),
            "it went with its tour"
        );
        database.end_tour("acme/api#1").unwrap();
        assert_eq!(database.tour("acme/api#1", "h1").unwrap(), None);
    }

    fn new_note(pull: Option<&str>, ink: Ink, body: &str) -> NewNote {
        NewNote {
            repo: "acme/api".into(),
            pull: pull.map(str::to_string),
            head: "h1".into(),
            path: "src/pool.rs".into(),
            lines: Some(Lines {
                side: Side::New,
                start: 3,
                end: 4,
            }),
            code: "pub struct Pool {".into(),
            ink,
            body: body.into(),
            by: "you".into(),
            reply_to: None,
            suggestion: None,
            answers: None,
        }
    }

    #[test]
    fn an_agents_note_can_be_reworded_keeping_its_writer_and_moving_between_the_pull_request_and_the_house()
     {
        let database = Database::in_memory().unwrap();
        let mut agents = new_note(Some("one"), Ink::Note, "This might leak.");
        agents.by = "Claude Code".into();
        agents.suggestion = Some("let lease = pool.lease()?;".into());
        let id = database.add_note(&agents).unwrap();
        let before = database.notes_changed().unwrap();

        database
            .edit_note(
                id,
                "This leaks a lease on every early return.",
                Ink::Wrong,
                "one",
            )
            .unwrap();
        let edited = database.note(id).unwrap().unwrap();
        assert_eq!(edited.body, "This leaks a lease on every early return.");
        assert_eq!(edited.ink, Ink::Wrong);
        assert_eq!(edited.by, "Claude Code");
        assert!(edited.edited);
        assert_eq!(
            edited.suggestion.as_deref(),
            Some("let lease = pool.lease()?;")
        );
        let once = database.notes_changed().unwrap();
        assert_ne!(once, before);

        // Same words again still counts, so another window reads it again.
        database
            .edit_note(
                id,
                "This leaks a lease on every early return.",
                Ink::Wrong,
                "one",
            )
            .unwrap();
        assert_ne!(database.notes_changed().unwrap(), once);

        // In House ink it belongs to the repository's code, and shows on every pull request there; back out, only on its own.
        database
            .edit_note(id, "Leases go back on drop.", Ink::House, "one")
            .unwrap();
        assert_eq!(database.notes("two", "acme/api").unwrap().len(), 1);
        database
            .edit_note(id, "Leases go back on drop.", Ink::Consider, "one")
            .unwrap();
        assert!(database.notes("two", "acme/api").unwrap().is_empty());
        assert_eq!(database.notes("one", "acme/api").unwrap().len(), 1);
    }

    #[test]
    fn notes_are_kept_with_their_replies_counted_promoted_and_posted_and_house_notes_show_everywhere()
     {
        let database = Database::in_memory().unwrap();
        let before = database.notes_changed().unwrap();
        let finding = database
            .add_note(&new_note(Some("one"), Ink::Wrong, "This leaks a lease."))
            .unwrap();
        let mut reply = new_note(None, Ink::Note, "Fixed in the next commit.");
        reply.path = "elsewhere.rs".into();
        reply.reply_to = Some(finding);
        reply.by = "Claude Code".into();
        database.add_note(&reply).unwrap();
        database
            .add_note(&new_note(
                None,
                Ink::House,
                "Every lease goes through here.",
            ))
            .unwrap();
        database
            .add_note(&new_note(Some("two"), Ink::Consider, "Not this one's."))
            .unwrap();
        assert_ne!(database.notes_changed().unwrap(), before);

        let notes = database.notes("one", "ACME/api").unwrap();
        let said: Vec<(&str, Ink, Option<&str>)> = notes
            .iter()
            .map(|note| (note.body.as_str(), note.ink, note.pull.as_deref()))
            .collect();
        assert_eq!(
            said,
            [
                ("This leaks a lease.", Ink::Wrong, Some("one")),
                ("Fixed in the next commit.", Ink::Note, Some("one")),
                ("Every lease goes through here.", Ink::House, None),
            ]
        );
        assert_eq!(
            notes[1].path, "src/pool.rs",
            "a reply is on its note's lines"
        );
        assert_eq!(notes[1].reply_to, Some(finding));

        // Findings still open, by pull request: replies and House notes aren't Findings.
        assert_eq!(
            database.open_findings().unwrap(),
            std::collections::HashMap::from([("one".to_string(), 1), ("two".to_string(), 1)])
        );
        database.promote_note(finding, true).unwrap();
        assert!(database.note(finding).unwrap().unwrap().promoted);
        database
            .posted_notes(&[finding], "https://example.com/r/1")
            .unwrap();
        let posted = database.note(finding).unwrap().unwrap();
        assert_eq!(posted.posted.as_deref(), Some("https://example.com/r/1"));
        assert!(!posted.promoted, "a posted note isn't waiting any more");

        let changed = database.notes_changed().unwrap();
        database.resolve_note(finding, true).unwrap();
        assert!(database.note(finding).unwrap().unwrap().resolved.is_some());
        assert_ne!(database.notes_changed().unwrap(), changed);
        assert_eq!(database.open_findings().unwrap().get("one"), None);
        database.delete_note(finding).unwrap();
        assert_eq!(
            database.notes("one", "acme/api").unwrap().len(),
            1,
            "its reply goes with it"
        );
    }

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
    fn an_account_keeps_the_pull_requests_picked_through_it_until_they_are_put_back() {
        let database = Database::in_memory().unwrap();
        let id = database
            .add_account(Forge::GitHub, "github.com", "sam", TokenSource::Gh)
            .unwrap();
        database.pick(id, "phin-tech/redpen", 12).unwrap();
        database.pick(id, "phin-tech/redpen", 12).unwrap();
        database.pick(id, "phin-tech/typecase", 3).unwrap();
        database.unpick(id, "phin-tech/typecase", 3).unwrap();
        assert_eq!(
            database.accounts().unwrap()[0].picks,
            [("phin-tech/redpen".to_string(), 12)]
        );
        database.remove_account(id).unwrap();
        let left: i64 = database
            .connection
            .query_row("SELECT count(*) FROM picked", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0, "gone with its Account");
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
    fn a_round_is_handed_over_once_oldest_first_and_only_on_its_own_changes() {
        let database = Database::in_memory().unwrap();
        let here = "local:/src/pool#lease";
        assert_eq!(database.take_round(here).unwrap(), None);
        let first = database
            .send_round(here, crate::Verdict::ChangesRequested, "Fix the lease.")
            .unwrap();
        database
            .send_round("local:/src/pool#main", crate::Verdict::Approved, "Fine.")
            .unwrap();
        let second = database
            .send_round(here, crate::Verdict::Approved, "Looks good.")
            .unwrap();
        let taken = database.take_round(here).unwrap().unwrap();
        assert_eq!(
            (taken.id, taken.verdict, taken.text.as_str()),
            (first, crate::Verdict::ChangesRequested, "Fix the lease.")
        );
        assert!(taken.taken.is_some());
        assert_eq!(database.take_round(here).unwrap().unwrap().id, second);
        assert_eq!(database.take_round(here).unwrap(), None);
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
