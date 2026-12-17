//! Triggers: rules in `triggers.toml` beside the settings that watch for new (or updated) pull requests matching a
//! Red Pen search query (`Narrow`) and run an action — an agent review with a prompt and profile, a specialists
//! review, or a shell script — with an optional notification when finished.
//!
//! Like hooks, triggers stay off during scripted drives unless explicitly enabled, so drives never fire real reviews
//! or user scripts on a copy of the data.

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use redpen_core::database::Database;
use redpen_core::pull::Pull;
use redpen_core::{Lists, Narrow, Settings};
use serde::{Deserialize, Serialize};

use crate::logs::{LogLevel, log};
use crate::settings::AgentChoice;
use crate::{Core, FfiError};

/// How long a trigger script may run before it's stopped.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(60);

/// What a trigger does when a pull request matches.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TriggerAction {
    /// Ask the agent to review the pull request using a prompt and optional profile or agent/model/effort override.
    Review {
        /// Prompt command (`ask.review`, `ask.own-1`) or custom prompt text.
        prompt: String,
        /// Optional `NativeState.AgentProfile.id`.
        profile_id: Option<String>,
        agent: Option<AgentChoice>,
        model: Option<String>,
        effort: Option<String>,
    },
    /// Run `redpen review --specialists all` on the pull request.
    Specialists,
    /// Run a shell command with `REDPEN_*` environment variables and the pull request as JSON on stdin.
    Script { command: String },
    /// Flag the pull request in the main window by adding a mark chip (e.g. `review`, `ready`).
    Flag { mark: String },
}

/// One trigger rule stored in `triggers.toml`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TriggerRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Red Pen search query (`repo:acme/api author:alice -is:draft`), evaluated with `Narrow`.
    pub query: String,
    /// When true, also fires when a matching pull request gets new commits or leaves draft.
    pub on_new_commits: bool,
    pub action: TriggerAction,
    /// Whether to post a macOS notification when the action finishes.
    pub notify: bool,
}

/// A pull request that matched a trigger during a refresh, queued for Swift to execute.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TriggerMatch {
    pub trigger_id: String,
    pub trigger_name: String,
    pub pull_key: String,
    pub pull_topic: String,
    pub pull_title: String,
    pub pull_url: String,
    pub head_sha: String,
    /// `"new"`, `"new commits"`, or `"ready for review"`.
    pub reason: String,
    pub action: TriggerAction,
    pub notify: bool,
}

/// What the engine keeps for triggers between calls.
#[derive(Default)]
pub(crate) struct Triggers {
    pending: Mutex<Vec<TriggerMatch>>,
    on: AtomicBool,
}

// --- TOML persistence ---

#[derive(Debug, Default, Serialize, Deserialize)]
struct TriggersFile {
    #[serde(default)]
    triggers: Vec<StoredTrigger>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredTrigger {
    id: String,
    name: String,
    #[serde(default = "yes")]
    enabled: bool,
    query: String,
    #[serde(default)]
    on_new_commits: bool,
    #[serde(default = "yes")]
    notify: bool,
    action: StoredAction,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StoredAction {
    Review {
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
    },
    Specialists,
    Script {
        command: String,
    },
    Flag {
        mark: String,
    },
}

fn agent_to_str(choice: AgentChoice) -> String {
    match choice {
        AgentChoice::Claude => "claude",
        AgentChoice::Pi => "pi",
        AgentChoice::Omp => "omp",
        AgentChoice::Pig => "pig",
        AgentChoice::Acp => "acp",
    }
    .to_string()
}

fn str_to_agent(name: &str) -> Option<AgentChoice> {
    match name {
        "claude" => Some(AgentChoice::Claude),
        "pi" => Some(AgentChoice::Pi),
        "omp" => Some(AgentChoice::Omp),
        "pig" => Some(AgentChoice::Pig),
        "acp" => Some(AgentChoice::Acp),
        _ => None,
    }
}

impl From<&TriggerRule> for StoredTrigger {
    fn from(rule: &TriggerRule) -> Self {
        Self {
            id: rule.id.clone(),
            name: rule.name.clone(),
            enabled: rule.enabled,
            query: rule.query.clone(),
            on_new_commits: rule.on_new_commits,
            notify: rule.notify,
            action: match &rule.action {
                TriggerAction::Review {
                    prompt,
                    profile_id,
                    agent,
                    model,
                    effort,
                } => StoredAction::Review {
                    prompt: prompt.clone(),
                    profile_id: profile_id.clone(),
                    agent: agent.map(agent_to_str),
                    model: model.clone(),
                    effort: effort.clone(),
                },
                TriggerAction::Specialists => StoredAction::Specialists,
                TriggerAction::Script { command } => StoredAction::Script {
                    command: command.clone(),
                },
                TriggerAction::Flag { mark } => StoredAction::Flag { mark: mark.clone() },
            },
        }
    }
}

impl From<StoredTrigger> for TriggerRule {
    fn from(stored: StoredTrigger) -> Self {
        Self {
            id: stored.id,
            name: stored.name,
            enabled: stored.enabled,
            query: stored.query,
            on_new_commits: stored.on_new_commits,
            notify: stored.notify,
            action: match stored.action {
                StoredAction::Review {
                    prompt,
                    profile_id,
                    agent,
                    model,
                    effort,
                } => TriggerAction::Review {
                    prompt,
                    profile_id,
                    agent: agent.as_deref().and_then(str_to_agent),
                    model,
                    effort,
                },
                StoredAction::Specialists => TriggerAction::Specialists,
                StoredAction::Script { command } => TriggerAction::Script { command },
                StoredAction::Flag { mark } => TriggerAction::Flag { mark },
            },
        }
    }
}

fn load_rules(path: &Path) -> Result<Vec<TriggerRule>, FfiError> {
    if !path.exists() {
        return Ok(vec![]);
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| FfiError::Other(format!("{}: {error}", path.display())))?;
    let file: TriggersFile = toml::from_str(&text)
        .map_err(|error| FfiError::Other(format!("{}: {error}", path.display())))?;
    Ok(file.triggers.into_iter().map(TriggerRule::from).collect())
}

fn save_rules(path: &Path, rules: &[TriggerRule]) -> Result<(), FfiError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| FfiError::Other(format!("{}: {error}", parent.display())))?;
    }
    let file = TriggersFile {
        triggers: rules.iter().map(StoredTrigger::from).collect(),
    };
    let text = toml::to_string_pretty(&file)
        .map_err(|error| FfiError::Other(format!("couldn't write triggers: {error}")))?;
    std::fs::write(path, text)
        .map_err(|error| FfiError::Other(format!("{}: {error}", path.display())))
}

// --- Deduplication state (`triggers-state.json`) ---

fn load_state(path: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_state(path: &Path, state: &HashMap<String, String>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(state) {
        let _ = std::fs::write(path, text);
    }
}

fn dedup_key(trigger_id: &str, pull_key: &str) -> String {
    format!("{trigger_id}|{pull_key}")
}

impl Core {
    fn triggers_file(&self) -> PathBuf {
        self.folder.join("triggers.toml")
    }

    fn triggers_state_file(&self) -> PathBuf {
        self.folder.join("triggers-state.json")
    }

    /// Snapshots cached pull requests for `account` before a refresh replaces them: `key -> (head, draft)`.
    pub(crate) fn trigger_snapshot(
        &self,
        database: &Database,
        account: i64,
    ) -> HashMap<String, (String, bool)> {
        database
            .cached_pulls()
            .unwrap_or_default()
            .into_iter()
            .filter(|pull| pull.account == account)
            .map(|pull| (pull.key(), (pull.head.clone(), pull.draft)))
            .collect()
    }

    /// Evaluates enabled triggers against `pulls` just cached for an account, queueing any matches in `self.triggers.pending`.
    pub(crate) fn evaluate_triggers_for_refresh(
        &self,
        database: &Database,
        previous: &HashMap<String, (String, bool)>,
        pulls: &[Pull],
        first: bool,
    ) {
        if first || !self.triggers.on.load(Ordering::Relaxed) {
            return;
        }
        if let Err(error) = self.try_evaluate_triggers(database, previous, pulls) {
            log(LogLevel::Warning, format!("triggers couldn't run: {error}"));
        }
    }

    fn try_evaluate_triggers(
        &self,
        database: &Database,
        previous: &HashMap<String, (String, bool)>,
        pulls: &[Pull],
    ) -> Result<(), FfiError> {
        let rules: Vec<TriggerRule> = load_rules(&self.triggers_file())?
            .into_iter()
            .filter(|rule| rule.enabled)
            .collect();
        if rules.is_empty() || pulls.is_empty() {
            return Ok(());
        }

        let settings = Settings::load(&self.settings_file());
        let now = Timestamp::now();
        let all_pulls = database.cached_pulls()?;
        let lists = Lists::make_seen(
            all_pulls,
            &database.holds()?,
            &database.seen()?,
            &database.marks()?,
            now,
        );

        let mut state = load_state(&self.triggers_state_file());
        let mut state_changed = false;
        let mut matched = Vec::new();

        for rule in &rules {
            let narrow = Narrow::parse(&rule.query);
            for pull in pulls {
                if settings.leaves_out(&pull.repo, pull.picked || pull.followed, now) {
                    continue;
                }
                let key = pull.key();
                let reason = match previous.get(&key) {
                    None => "new",
                    Some((prev_sha, prev_draft)) if rule.on_new_commits => {
                        if prev_sha != &pull.head {
                            "new commits"
                        } else if *prev_draft && !pull.draft {
                            "ready for review"
                        } else {
                            continue;
                        }
                    }
                    Some(_) => continue,
                };

                // Match against the built list item so `is:`, `mark:`, `repo:`, `author:`, `label:`, etc. all work.
                let Some(item) = lists.rows().find(|item| item.pull.key() == key) else {
                    continue;
                };
                if !narrow.keeps(item) {
                    continue;
                }

                let dkey = dedup_key(&rule.id, &key);
                if state.get(&dkey).is_some_and(|sha| sha == &pull.head) {
                    continue;
                }
                state.insert(dkey, pull.head.clone());
                state_changed = true;

                matched.push(TriggerMatch {
                    trigger_id: rule.id.clone(),
                    trigger_name: rule.name.clone(),
                    pull_key: key,
                    pull_topic: format!("{}#{}", pull.repo, pull.number),
                    pull_title: pull.title.clone(),
                    pull_url: pull.url.clone(),
                    head_sha: pull.head.clone(),
                    reason: reason.to_string(),
                    action: rule.action.clone(),
                    notify: rule.notify,
                });
            }
        }

        if state_changed {
            save_state(&self.triggers_state_file(), &state);
        }
        if !matched.is_empty() {
            let mut pending = self
                .triggers
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pending.extend(matched);
        }
        Ok(())
    }
}

#[uniffi::export]
impl Core {
    /// Turns trigger evaluation on (called at app launch; stays off in drives unless enabled).
    pub fn enable_triggers(&self) {
        self.triggers.on.store(true, Ordering::Relaxed);
    }

    /// Path to `triggers.toml`.
    pub fn triggers_path(&self) -> String {
        self.triggers_file().display().to_string()
    }

    /// All configured triggers in `triggers.toml`.
    pub fn triggers(&self) -> Result<Vec<TriggerRule>, FfiError> {
        load_rules(&self.triggers_file())
    }

    /// Adds or updates a trigger rule by `id`, returning the updated list.
    pub fn save_trigger(&self, rule: TriggerRule) -> Result<Vec<TriggerRule>, FfiError> {
        if rule.name.trim().is_empty() {
            return Err(FfiError::Other("A trigger needs a name.".into()));
        }
        if rule.query.trim().is_empty() {
            return Err(FfiError::Other(
                "A trigger needs a search condition.".into(),
            ));
        }
        if let TriggerAction::Script { ref command } = rule.action
            && command.trim().is_empty()
        {
            return Err(FfiError::Other(
                "A script trigger needs a command to run.".into(),
            ));
        }
        if let TriggerAction::Flag { ref mark } = rule.action
            && mark.trim().is_empty()
        {
            return Err(FfiError::Other(
                "A flag trigger needs a mark name (for example, review).".into(),
            ));
        }
        let mut rules = load_rules(&self.triggers_file())?;
        if let Some(existing) = rules.iter_mut().find(|r| r.id == rule.id) {
            *existing = rule;
        } else {
            rules.push(rule);
        }
        save_rules(&self.triggers_file(), &rules)?;
        Ok(rules)
    }

    /// Deletes a trigger rule by `id`, returning the updated list.
    pub fn delete_trigger(&self, id: String) -> Result<Vec<TriggerRule>, FfiError> {
        let mut rules = load_rules(&self.triggers_file())?;
        rules.retain(|r| r.id != id);
        save_rules(&self.triggers_file(), &rules)?;
        Ok(rules)
    }

    /// How many pull requests currently in the lists match `query`.
    pub fn preview_trigger(&self, query: String) -> Result<u32, FfiError> {
        let settings = Settings::load(&self.settings_file());
        let now = Timestamp::now();
        let database = self.database();
        let accounts: Vec<i64> = database
            .accounts()?
            .iter()
            .map(|account| account.id)
            .collect();
        let mut pulls = database.cached_pulls()?;
        pulls.retain(|pull| {
            accounts.contains(&pull.account)
                && !settings.leaves_out(&pull.repo, pull.picked || pull.followed, now)
        });
        let lists = Lists::make_seen(
            pulls,
            &database.holds()?,
            &database.seen()?,
            &database.marks()?,
            now,
        );
        let narrow = Narrow::parse(&query);
        let count = lists.rows().filter(|item| narrow.keeps(item)).count();
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Takes all pending trigger matches queued by recent refreshes.
    pub fn take_pending_triggers(&self) -> Vec<TriggerMatch> {
        let mut pending = self
            .triggers
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *pending)
    }

    /// Runs a trigger's shell script for `pull_key`, passing `REDPEN_*` env vars and JSON on stdin.
    pub fn run_trigger_script(
        &self,
        trigger_name: String,
        command: String,
        pull_key: String,
    ) -> Result<String, FfiError> {
        let database = self.database();
        let pull = database
            .cached_pulls()?
            .into_iter()
            .find(|p| p.key() == pull_key)
            .ok_or_else(|| FfiError::Other(format!("{pull_key} isn't in the lists any more.")))?;
        let marks = database.marks()?.remove(&pull_key).unwrap_or_default();
        drop(database);

        let payload = serde_json::json!({
            "trigger": trigger_name,
            "key": pull.key(),
            "repo": pull.repo,
            "number": pull.number,
            "title": pull.title,
            "author": pull.author,
            "url": pull.url,
            "head_sha": pull.head,
            "draft": pull.draft,
            "labels": pull.labels,
            "marks": marks,
        })
        .to_string();

        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
        let mut child = Command::new(&shell)
            .args(["-l", "-c", &command])
            .env("REDPEN_TRIGGER_NAME", &trigger_name)
            .env("REDPEN_PULL_KEY", pull.key())
            .env("REDPEN_REPO", &pull.repo)
            .env("REDPEN_NUMBER", pull.number.to_string())
            .env("REDPEN_TITLE", &pull.title)
            .env("REDPEN_AUTHOR", &pull.author)
            .env("REDPEN_URL", &pull.url)
            .env("REDPEN_HEAD_SHA", &pull.head)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| FfiError::Other(format!("couldn't start script: {error}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload.as_bytes());
        }

        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if start.elapsed() >= SCRIPT_TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(FfiError::Other(format!(
                        "Script timed out after {} seconds.",
                        SCRIPT_TIMEOUT.as_secs()
                    )));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(error) => {
                    return Err(FfiError::Other(format!("couldn't wait on script: {error}")));
                }
            }
        };

        let mut stdout = String::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = out.read_to_string(&mut stdout);
        }
        let mut stderr = String::new();
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_string(&mut stderr);
        }

        if status.success() {
            let trimmed = stdout.trim();
            if trimmed.is_empty() {
                Ok("Script finished.".into())
            } else {
                Ok(trimmed.lines().next().unwrap_or("Script finished.").into())
            }
        } else {
            let detail = stderr.trim();
            if detail.is_empty() {
                Err(FfiError::Other(format!(
                    "Script exited with status {}.",
                    status.code().unwrap_or(-1)
                )))
            } else {
                Err(FfiError::Other(format!(
                    "Script failed ({}): {}",
                    status.code().unwrap_or(-1),
                    detail.lines().next().unwrap_or(detail)
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use redpen_core::pull::{Forge, Pull, TokenSource};

    fn temp_folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("redpen-ffi-triggers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn sample_pull(account: i64, number: u64, head: &str, draft: bool) -> Pull {
        let at: Timestamp = "2026-11-04T09:00:00Z".parse().unwrap();
        Pull {
            account,
            viewer: "sam".into(),
            repo: "acme/api".into(),
            number,
            title: format!("Change #{number}"),
            body: String::new(),
            branch: format!("feat-{number}"),
            base: "main".into(),
            url: format!("https://github.com/acme/api/pull/{number}"),
            author: "alice".into(),
            draft,
            opened: at,
            activity: at,
            head: head.into(),
            last_commit_at: Some(at),
            last_reply: None,
            requested: vec![],
            reviews: vec![],
            checks: redpen_core::Checks::Passing,
            conflicts: false,
            followed: true,
            picked: false,
            labels: vec![],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
            merge: redpen_core::Merge::Unknown,
        }
    }

    #[test]
    fn triggers_round_trip_through_toml_and_delete() {
        let folder = temp_folder("roundtrip");
        let core = Core::over(Database::in_memory().unwrap(), folder.clone());
        let rule = TriggerRule {
            id: "t1".into(),
            name: "Review API PRs".into(),
            enabled: true,
            query: "repo:acme/api -is:draft".into(),
            on_new_commits: true,
            action: TriggerAction::Review {
                prompt: "ask.review".into(),
                profile_id: Some("prof-1".into()),
                agent: Some(AgentChoice::Claude),
                model: Some("sonnet".into()),
                effort: Some("high".into()),
            },
            notify: true,
        };
        let saved = core.save_trigger(rule.clone()).unwrap();
        assert_eq!(saved, vec![rule.clone()]);
        assert_eq!(core.triggers().unwrap(), vec![rule]);

        let after_delete = core.delete_trigger("t1".into()).unwrap();
        assert!(after_delete.is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn trigger_fires_for_new_pr_and_deduplicates_by_head_sha() {
        let folder = temp_folder("eval");
        let db = Database::in_memory().unwrap();
        let account_id = db
            .add_account(Forge::GitHub, "github.com", "sam", TokenSource::Gh)
            .unwrap();
        let core = Core::over(db, folder.clone());
        core.enable_triggers();
        core.save_trigger(TriggerRule {
            id: "t-api".into(),
            name: "API PRs".into(),
            enabled: true,
            query: "repo:acme/api".into(),
            on_new_commits: true,
            action: TriggerAction::Specialists,
            notify: true,
        })
        .unwrap();

        let p1 = sample_pull(account_id, 1, "sha1", false);
        {
            let db = core.database();
            let prev = core.trigger_snapshot(&db, account_id);
            db.cache_pulls(account_id, std::slice::from_ref(&p1))
                .unwrap();
            // Not first fetch: should fire for new PR #1.
            core.evaluate_triggers_for_refresh(&db, &prev, std::slice::from_ref(&p1), false);
        }
        let matches = core.take_pending_triggers();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].pull_topic, "acme/api#1");
        assert_eq!(matches[0].reason, "new");

        // Same head SHA again: should not fire.
        {
            let db = core.database();
            let prev = core.trigger_snapshot(&db, account_id);
            db.cache_pulls(account_id, std::slice::from_ref(&p1))
                .unwrap();
            core.evaluate_triggers_for_refresh(&db, &prev, &[p1], false);
        }
        assert!(core.take_pending_triggers().is_empty());

        // New commit SHA: should fire because on_new_commits is true.
        let p1_v2 = sample_pull(account_id, 1, "sha2", false);
        {
            let db = core.database();
            let prev = core.trigger_snapshot(&db, account_id);
            db.cache_pulls(account_id, std::slice::from_ref(&p1_v2))
                .unwrap();
            core.evaluate_triggers_for_refresh(&db, &prev, &[p1_v2], false);
        }
        let matches = core.take_pending_triggers();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].reason, "new commits");

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn trigger_script_receives_env_vars_and_json_stdin() {
        let folder = temp_folder("script");
        let db = Database::in_memory().unwrap();
        let account_id = db
            .add_account(Forge::GitHub, "github.com", "sam", TokenSource::Gh)
            .unwrap();
        let p1 = sample_pull(account_id, 7, "abc123", false);
        db.cache_pulls(account_id, std::slice::from_ref(&p1))
            .unwrap();
        let core = Core::over(db, folder.clone());

        let out = core
            .run_trigger_script(
                "My Trigger".into(),
                "echo \"$REDPEN_REPO#$REDPEN_NUMBER:$REDPEN_TRIGGER_NAME\"".into(),
                p1.key(),
            )
            .unwrap();
        assert_eq!(out, "acme/api#7:My Trigger");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
