//! Triggers: rules in `triggers.toml` beside the settings that watch for new (or updated) pull requests matching a
//! Red Pen search query (`Narrow`) and run an action — an agent review with a prompt and profile, a specialists
//! review, or a shell script — with an optional notification when finished.
//!
//! What each rule made of each pull request is kept in `triggers-state.json`, with the runs not finished yet: a rule
//! runs when a pull request starts to match it, and a run a quit cut short is taken up at the next launch.
//!
//! Like hooks, triggers stay off during scripted drives unless explicitly enabled, so drives never fire real reviews
//! or user scripts on a copy of the data.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use redpen_core::database::Database;
use redpen_core::pull::{Place, Pull};
use redpen_core::{Item, Lists, Narrow, Settings, mark_word, write_atomically};
use serde::{Deserialize, Serialize};

use crate::logs::{LogLevel, log};
use crate::settings::AgentChoice;
use crate::{Core, FfiError};

/// How long a trigger script may run before it's stopped.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(60);

/// How long to wait for the rest of a script's output once it's ended. Something it left running in the background
/// can hold its output open for good.
const OUTPUT_GRACE: Duration = Duration::from_millis(500);

/// How much of a script's output is kept; the rest is read and let go, so the script never stalls on a full pipe.
const OUTPUT_KEPT: usize = 64 * 1024;

/// How far behind a Forge's search may be: a followed repository's pull request opened this long before the last
/// refresh is still new.
const SEARCH_LAG: jiff::SignedDuration = jiff::SignedDuration::from_mins(15);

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
    /// When true, also fires when a matching pull request gets new commits or leaves draft. Otherwise it fires once
    /// for each pull request.
    pub on_new_commits: bool,
    pub action: TriggerAction,
    /// Whether to post a macOS notification when the action finishes.
    pub notify: bool,
}

/// A pull request that matched a trigger during a refresh, queued for Swift to execute.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TriggerMatch {
    /// Names this run, for `trigger_done`.
    pub id: String,
    pub trigger_id: String,
    pub trigger_name: String,
    pub pull_key: String,
    pub pull_topic: String,
    pub pull_title: String,
    pub pull_url: String,
    pub head_sha: String,
    /// `"new"`, `"now matches"`, `"new commits"`, or `"ready for review"`.
    pub reason: String,
    pub action: TriggerAction,
    pub notify: bool,
}

/// What the engine keeps for triggers between calls.
#[derive(Default)]
pub(crate) struct Triggers {
    /// The runs handed to the app since it opened, by id. Locked whenever the state file is read and written back.
    handed: Mutex<HashSet<String>>,
    on: AtomicBool,
}

impl Triggers {
    fn handed(&self) -> MutexGuard<'_, HashSet<String>> {
        self.handed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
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
                // As marks are kept, since the file may have been written by hand.
                StoredAction::Flag { mark } => TriggerAction::Flag {
                    mark: mark_word(&mark).unwrap_or(mark),
                },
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
    let file = TriggersFile {
        triggers: rules.iter().map(StoredTrigger::from).collect(),
    };
    let text = toml::to_string_pretty(&file)
        .map_err(|error| FfiError::Other(format!("couldn't write triggers: {error}")))?;
    write_atomically(path, text.as_bytes())
        .map_err(|error| FfiError::Other(format!("{}: {error}", path.display())))
}

// --- What each rule has made of each pull request (`triggers-state.json`) ---

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    /// When each Account's pull requests were last looked at. One that isn't here yet only has its pull requests
    /// noted: what's new can't be told until it's known what was there.
    #[serde(default)]
    accounts: BTreeMap<i64, Timestamp>,
    /// Each enabled rule, by id.
    #[serde(default)]
    rules: BTreeMap<String, Watched>,
    /// The runs not finished yet, oldest first.
    #[serde(default)]
    queue: Vec<Queued>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Watched {
    /// The search these were noted by. A rule whose search is changed starts again.
    query: String,
    /// The Accounts whose pull requests have been noted.
    accounts: BTreeSet<i64>,
    /// By `Pull::key`. One that leaves an Account's answer is remembered, since a search can miss one for a refresh.
    pulls: BTreeMap<String, Noted>,
}

/// A pull request as a rule last saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Noted {
    matches: bool,
    head: String,
    draft: bool,
    /// What it was like when the rule last ran on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fired: Option<Fired>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Fired {
    head: String,
    draft: bool,
}

/// A run waiting or under way. What to do is read from the rule when it's taken, so an edit made since counts.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Queued {
    id: String,
    trigger_id: String,
    pull_key: String,
    pull_topic: String,
    pull_title: String,
    pull_url: String,
    head_sha: String,
    reason: String,
}

/// The state kept, or an empty one if it can't be read, from which every Account starts by being noted.
fn load_state(path: &Path) -> State {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_state(path: &Path, state: &State) -> Result<(), FfiError> {
    let text = serde_json::to_string_pretty(state)
        .map_err(|error| FfiError::Other(format!("couldn't write what triggers saw: {error}")))?;
    write_atomically(path, text.as_bytes())
        .map_err(|error| FfiError::Other(format!("{}: {error}", path.display())))
}

/// Why a rule should run on `pull`, which matches it now and was as `before` when it last looked; none if it
/// shouldn't.
fn reason(before: Option<&Noted>, pull: &Pull, on_new_commits: bool) -> Option<&'static str> {
    let Some(before) = before else {
        return Some("new");
    };
    if let Some(fired) = &before.fired {
        let readied = fired.draft && !pull.draft;
        if !on_new_commits || (fired.head == pull.head && !readied) {
            return None;
        }
    }
    let readied = before.draft && !pull.draft;
    if !before.matches {
        Some(if readied {
            "ready for review"
        } else {
            "now matches"
        })
    } else if !on_new_commits {
        None
    } else if before.head != pull.head {
        Some("new commits")
    } else if readied {
        Some("ready for review")
    } else {
        None
    }
}

fn by_key(lists: &Lists) -> HashMap<String, &Item> {
    lists.rows().map(|item| (item.pull.key(), item)).collect()
}

impl Core {
    fn triggers_file(&self) -> PathBuf {
        self.folder.join("triggers.toml")
    }

    fn triggers_state_file(&self) -> PathBuf {
        self.folder.join("triggers-state.json")
    }

    /// Runs the triggers over `pulls`, just kept as all of `account`'s, queueing what matches. `previous` is every
    /// pull request as it was kept before, and `fresh` whether nothing had ever been fetched. What goes wrong is
    /// logged: triggers never stop a refresh keeping what it fetched.
    pub(crate) fn evaluate_triggers_for_refresh(
        &self,
        database: &Database,
        account: i64,
        previous: Vec<Pull>,
        pulls: &[Pull],
        fresh: bool,
    ) {
        if !self.triggers.on.load(Ordering::Relaxed) {
            return;
        }
        if let Err(error) = self.try_evaluate_triggers(database, account, previous, pulls, fresh) {
            log(LogLevel::Warning, format!("triggers couldn't run: {error}"));
        }
    }

    fn try_evaluate_triggers(
        &self,
        database: &Database,
        account: i64,
        previous: Vec<Pull>,
        pulls: &[Pull],
        fresh: bool,
    ) -> Result<(), FfiError> {
        let mut rules = load_rules(&self.triggers_file())?;
        rules.retain(|rule| rule.enabled);

        let settings = Settings::load(&self.settings_file());
        let now = Timestamp::now();
        let (seen, marks) = (database.seen()?, database.marks()?);
        let lists = Lists::make_seen(
            database.cached_pulls()?,
            &database.holds()?,
            &seen,
            &marks,
            now,
        );
        let items = by_key(&lists);
        // Snoozed ones too, which a rule made while they're away should know were there.
        let before = Lists::make_seen(previous, &HashMap::new(), &seen, &marks, now);
        let items_before = by_key(&before);

        let handed = self.triggers.handed();
        let mut state = load_state(&self.triggers_state_file());
        let last = state.accounts.get(&account).copied().filter(|_| !fresh);
        state.accounts.insert(account, now);
        // A rule turned off forgets what it saw, so turning it on again doesn't run it on all that came meanwhile.
        state
            .rules
            .retain(|id, _| rules.iter().any(|rule| &rule.id == id));

        for rule in &rules {
            let narrow = Narrow::parse(&rule.query);
            let watched = state.rules.entry(rule.id.clone()).or_default();
            if watched.query != rule.query {
                *watched = Watched {
                    query: rule.query.clone(),
                    ..Watched::default()
                };
            }
            if watched.accounts.insert(account) && last.is_some() {
                // A new rule goes on from what was there, so only what's changed since is news to it.
                for (key, item) in &items_before {
                    if item.pull.account == account {
                        watched.pulls.insert(
                            key.clone(),
                            Noted {
                                matches: narrow.keeps(item),
                                head: item.pull.head.clone(),
                                draft: item.pull.draft,
                                fired: None,
                            },
                        );
                    }
                }
            }
            for pull in pulls {
                let key = pull.key();
                let item = items.get(&key);
                if item.is_none() && pull.place().is_some() {
                    // Snoozed or dismissed: looked at again when it's back.
                    continue;
                }
                let matches = item.is_some_and(|item| narrow.keeps(item));
                let noted = watched.pulls.get(&key);
                // Following a repository brings all it has open, which isn't new.
                let brought_by_following = noted.is_none()
                    && item.is_some_and(|item| item.place == Place::Following)
                    && last.is_some_and(|last| pull.opened < last - SEARCH_LAG);
                let quiet = last.is_none()
                    || brought_by_following
                    || settings.leaves_out(&pull.repo, pull.picked || pull.followed, now);
                let why = if matches && !quiet {
                    reason(noted, pull, rule.on_new_commits)
                } else {
                    None
                };
                let fired = if why.is_some() {
                    Some(Fired {
                        head: pull.head.clone(),
                        draft: pull.draft,
                    })
                } else {
                    noted.and_then(|noted| noted.fired.clone())
                };
                watched.pulls.insert(
                    key.clone(),
                    Noted {
                        matches,
                        head: pull.head.clone(),
                        draft: pull.draft,
                        fired,
                    },
                );
                let Some(why) = why else { continue };
                // One still waiting for its turn would only do the same to the same pull request.
                state.queue.retain(|waiting| {
                    waiting.trigger_id != rule.id
                        || waiting.pull_key != key
                        || handed.contains(&waiting.id)
                });
                state.queue.push(Queued {
                    id: format!("{}|{key}|{}", rule.id, now.as_nanosecond()),
                    trigger_id: rule.id.clone(),
                    pull_key: key,
                    pull_topic: format!("{}#{}", pull.repo, pull.number),
                    pull_title: pull.title.clone(),
                    pull_url: pull.url.clone(),
                    head_sha: pull.head.clone(),
                    reason: why.to_string(),
                });
            }
        }
        save_state(&self.triggers_state_file(), &state)
    }

    /// Forgets what triggers saw of a removed Account, whose id the next one added may be given.
    pub(crate) fn forget_triggers_account(&self, account: i64) {
        let file = self.triggers_state_file();
        let _handed = self.triggers.handed();
        if !file.exists() {
            return;
        }
        let mut state = load_state(&file);
        let prefix = format!("{account}:");
        state.accounts.remove(&account);
        for watched in state.rules.values_mut() {
            watched.accounts.remove(&account);
            watched.pulls.retain(|key, _| !key.starts_with(&prefix));
        }
        state
            .queue
            .retain(|waiting| !waiting.pull_key.starts_with(&prefix));
        if let Err(error) = save_state(&file, &state) {
            log(LogLevel::Warning, format!("triggers: {error}"));
        }
    }

    fn try_take_pending_triggers(&self) -> Result<Vec<TriggerMatch>, FfiError> {
        let rules = load_rules(&self.triggers_file())?;
        let open: HashSet<String> = self
            .database()
            .cached_pulls()?
            .iter()
            .map(Pull::key)
            .collect();
        let mut handed = self.triggers.handed();
        let mut state = load_state(&self.triggers_state_file());
        let before = state.queue.len();
        let mut taken = vec![];
        state.queue.retain(|waiting| {
            if handed.contains(&waiting.id) {
                return true;
            }
            // The rule may have been turned off or deleted since, or the pull request closed.
            let rule = rules
                .iter()
                .find(|rule| rule.enabled && rule.id == waiting.trigger_id);
            let Some(rule) = rule.filter(|_| open.contains(&waiting.pull_key)) else {
                return false;
            };
            taken.push(TriggerMatch {
                id: waiting.id.clone(),
                trigger_id: rule.id.clone(),
                trigger_name: rule.name.clone(),
                pull_key: waiting.pull_key.clone(),
                pull_topic: waiting.pull_topic.clone(),
                pull_title: waiting.pull_title.clone(),
                pull_url: waiting.pull_url.clone(),
                head_sha: waiting.head_sha.clone(),
                reason: waiting.reason.clone(),
                action: rule.action.clone(),
                notify: rule.notify,
            });
            true
        });
        if state.queue.len() != before {
            save_state(&self.triggers_state_file(), &state)?;
        }
        handed.extend(taken.iter().map(|each| each.id.clone()));
        Ok(taken)
    }
}

/// What a script came to: no status if it was stopped for taking too long.
struct Ran {
    status: Option<ExitStatus>,
    stdout: String,
    stderr: String,
}

/// What's been read of a pipe so far, and word of its end.
type Drained = (Arc<Mutex<Vec<u8>>>, Receiver<()>);

/// Reads `pipe` to its end on a thread, keeping the first of it.
fn drain(mut pipe: impl Read + Send + 'static) -> Drained {
    let kept = Arc::new(Mutex::new(vec![]));
    let (done, ended) = channel();
    let into = kept.clone();
    std::thread::spawn(move || {
        let mut chunk = [0; 8192];
        while let Ok(read @ 1..) = pipe.read(&mut chunk) {
            let mut kept = into
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let room = OUTPUT_KEPT.saturating_sub(kept.len());
            kept.extend_from_slice(&chunk[..read.min(room)]);
        }
        let _ = done.send(());
    });
    (kept, ended)
}

/// Runs `command`, whose streams are its own, giving it `input`, to its end or until `timeout`.
fn run_script(command: &mut Command, input: String, timeout: Duration) -> std::io::Result<Ran> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A group of its own, so stopping it stops what it started too.
        .process_group(0)
        .spawn()?;
    // On a thread, as a script that never reads its input would hold this up. One that closes it early is fine.
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    }
    let stdout = child.stdout.take().map(drain);
    let stderr = child.stderr.take().map(drain);
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if start.elapsed() >= timeout {
            let _ = Command::new("/bin/kill")
                .args(["-KILL", &format!("-{}", child.id())])
                .stderr(Stdio::null())
                .status();
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let until = Instant::now() + OUTPUT_GRACE;
    let said = |drained: Option<Drained>| {
        let Some((kept, ended)) = drained else {
            return String::new();
        };
        let _ = ended.recv_timeout(until.saturating_duration_since(Instant::now()));
        let kept = kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        String::from_utf8_lossy(&kept).trim().to_string()
    };
    Ok(Ran {
        status,
        stdout: said(stdout),
        stderr: said(stderr),
    })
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
    pub fn save_trigger(&self, mut rule: TriggerRule) -> Result<Vec<TriggerRule>, FfiError> {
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
        if let TriggerAction::Flag { mark } = &mut rule.action {
            *mark = mark_word(mark).ok_or_else(|| {
                FfiError::Other("A flag trigger needs a mark name (for example, review).".into())
            })?;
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

    /// Takes the runs queued by refreshes that haven't been taken since the app opened, those a quit left behind
    /// among them. Each stays queued until `trigger_done` says it's over.
    pub fn take_pending_triggers(&self) -> Vec<TriggerMatch> {
        if !self.triggers.on.load(Ordering::Relaxed) {
            return vec![];
        }
        self.try_take_pending_triggers().unwrap_or_else(|error| {
            log(LogLevel::Warning, format!("triggers couldn't run: {error}"));
            vec![]
        })
    }

    /// Takes the run `id` names off the queue, so it isn't taken up again at the next launch.
    pub fn trigger_done(&self, id: String) -> Result<(), FfiError> {
        let file = self.triggers_state_file();
        let _handed = self.triggers.handed();
        let mut state = load_state(&file);
        let before = state.queue.len();
        state.queue.retain(|waiting| waiting.id != id);
        if state.queue.len() == before {
            return Ok(());
        }
        save_state(&file, &state)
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
        let mut script = Command::new(&shell);
        script
            .args(["-l", "-c", &command])
            .env("REDPEN_TRIGGER_NAME", &trigger_name)
            .env("REDPEN_PULL_KEY", pull.key())
            .env("REDPEN_REPO", &pull.repo)
            .env("REDPEN_NUMBER", pull.number.to_string())
            .env("REDPEN_TITLE", &pull.title)
            .env("REDPEN_AUTHOR", &pull.author)
            .env("REDPEN_URL", &pull.url)
            .env("REDPEN_HEAD_SHA", &pull.head);
        let ran = run_script(&mut script, payload, SCRIPT_TIMEOUT)
            .map_err(|error| FfiError::Other(format!("couldn't run script: {error}")))?;
        let Some(status) = ran.status else {
            return Err(FfiError::Other(format!(
                "Script timed out after {} seconds.",
                SCRIPT_TIMEOUT.as_secs()
            )));
        };
        if status.success() {
            Ok(ran
                .stdout
                .lines()
                .next()
                .unwrap_or("Script finished.")
                .into())
        } else {
            let code = status.code().unwrap_or(-1);
            Err(FfiError::Other(match ran.stderr.lines().next() {
                Some(why) => format!("Script failed ({code}): {why}"),
                None => format!("Script exited with status {code}."),
            }))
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

    /// A Core with triggers on and one Account, whose pull requests so far are `pulls`.
    fn watching(name: &str, pulls: &[Pull]) -> (Core, PathBuf) {
        let folder = temp_folder(name);
        let db = Database::in_memory().unwrap();
        let account = db
            .add_account(Forge::GitHub, "github.com", "sam", TokenSource::Gh)
            .unwrap();
        assert_eq!(account, 1);
        let core = Core::over(db, folder.clone());
        core.enable_triggers();
        refresh(&core, 1, pulls);
        assert!(core.take_pending_triggers().is_empty());
        (core, folder)
    }

    /// What a refresh of `account` that brought `pulls` does.
    fn refresh(core: &Core, account: i64, pulls: &[Pull]) {
        let account = core
            .database()
            .accounts()
            .unwrap()
            .into_iter()
            .find(|each| each.id == account)
            .unwrap();
        core.take(vec![(account, Ok(pulls.to_vec()))]).unwrap();
    }

    fn rule(query: &str, on_new_commits: bool, action: TriggerAction) -> TriggerRule {
        TriggerRule {
            id: "t".into(),
            name: "Watch".into(),
            enabled: true,
            query: query.into(),
            on_new_commits,
            action,
            notify: true,
        }
    }

    fn watch(core: &Core, query: &str, on_new_commits: bool) {
        core.save_trigger(rule(query, on_new_commits, TriggerAction::Specialists))
            .unwrap();
    }

    /// The runs queued since last asked, as `#number reason`.
    fn fired(core: &Core) -> Vec<String> {
        core.take_pending_triggers()
            .into_iter()
            .map(|each| {
                let number = each.pull_topic.split_once('#').unwrap().1.to_string();
                format!("#{number} {}", each.reason)
            })
            .collect()
    }

    fn opened_now(number: u64, head: &str, draft: bool) -> Pull {
        Pull {
            opened: Timestamp::now(),
            ..sample_pull(1, number, head, draft)
        }
    }

    fn asked_of_you(number: u64, head: &str) -> Pull {
        Pull {
            followed: false,
            requested: vec![redpen_core::Reviewer::User("sam".into())],
            ..sample_pull(1, number, head, false)
        }
    }

    #[test]
    fn a_trigger_fires_for_a_new_pull_request_once_for_each_commit() {
        let (core, folder) = watching("eval", &[]);
        watch(&core, "repo:acme/api", true);
        refresh(&core, 1, &[opened_now(1, "sha1", false)]);
        assert_eq!(fired(&core), ["#1 new"]);
        refresh(&core, 1, &[opened_now(1, "sha1", false)]);
        assert!(fired(&core).is_empty());
        refresh(&core, 1, &[opened_now(1, "sha2", false)]);
        assert_eq!(fired(&core), ["#1 new commits"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_trigger_without_new_commits_fires_once_for_each_pull_request() {
        let (core, folder) = watching("once", &[]);
        watch(&core, "is:passing", false);
        refresh(&core, 1, &[opened_now(1, "sha1", false)]);
        assert_eq!(fired(&core), ["#1 new"]);
        // A push sets the checks running, and it matches again once they've passed.
        let running = Pull {
            checks: redpen_core::Checks::Pending,
            ..opened_now(1, "sha2", false)
        };
        refresh(&core, 1, &[running]);
        refresh(&core, 1, &[opened_now(1, "sha2", false)]);
        assert!(fired(&core).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_new_trigger_leaves_alone_what_was_already_there() {
        let (core, folder) = watching("already", &[asked_of_you(1, "sha1")]);
        watch(&core, "is:direct", true);
        refresh(
            &core,
            1,
            &[asked_of_you(1, "sha1"), asked_of_you(2, "sha1")],
        );
        assert_eq!(fired(&core), ["#2 new"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_account_added_fires_nothing_for_what_it_already_has_open() {
        let (core, folder) = watching("accounts", &[]);
        watch(&core, "repo:acme/api", true);
        refresh(&core, 1, &[]);
        let second = core
            .database()
            .add_account(Forge::Forgejo, "git.example.com", "sam", TokenSource::Gh)
            .unwrap();
        let of_second = |number| Pull {
            account: second,
            ..opened_now(number, "sha1", false)
        };
        refresh(&core, second, &[of_second(1), of_second(2)]);
        assert!(fired(&core).is_empty());
        refresh(&core, second, &[of_second(1), of_second(2), of_second(3)]);
        assert_eq!(fired(&core), ["#3 new"]);

        // Removed and added again, its id is another Account's to use, and what it has open isn't news.
        core.remove_account(second).unwrap();
        let again = core
            .database()
            .add_account(Forge::Forgejo, "other.example.com", "sam", TokenSource::Gh)
            .unwrap();
        assert_eq!(again, second);
        refresh(&core, again, &[of_second(8), of_second(9)]);
        assert!(fired(&core).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn following_a_repository_fires_nothing_for_what_it_already_has_open() {
        let (core, folder) = watching("following", &[]);
        watch(&core, "repo:acme/api", true);
        // Opened long before the last refresh, so it's only here because the repository was followed since.
        refresh(
            &core,
            1,
            &[sample_pull(1, 1, "sha1", false), opened_now(2, "s", false)],
        );
        assert_eq!(fired(&core), ["#2 new"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_pull_request_that_starts_to_match_fires_whether_or_not_on_new_commits() {
        let draft = opened_now(1, "sha1", true);
        let (core, folder) = watching("later", &[draft, sample_pull(1, 2, "sha1", false)]);
        watch(&core, "-is:draft -is:following", false);
        core.save_trigger(TriggerRule {
            id: "ready".into(),
            ..rule("-is:draft", false, TriggerAction::Specialists)
        })
        .unwrap();
        // One leaves draft, and your review is asked of the other.
        refresh(
            &core,
            1,
            &[opened_now(1, "sha1", false), asked_of_you(2, "sha1")],
        );
        assert_eq!(fired(&core), ["#2 now matches", "#1 ready for review"]);
        refresh(
            &core,
            1,
            &[opened_now(1, "sha1", false), asked_of_you(2, "sha1")],
        );
        assert!(fired(&core).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_draft_already_fired_on_fires_again_once_when_its_ready() {
        let (core, folder) = watching("readied", &[]);
        watch(&core, "repo:acme/api", true);
        refresh(&core, 1, &[opened_now(1, "sha1", true)]);
        assert_eq!(fired(&core), ["#1 new"]);
        refresh(&core, 1, &[opened_now(1, "sha1", false)]);
        assert_eq!(fired(&core), ["#1 ready for review"]);
        refresh(&core, 1, &[opened_now(1, "sha1", true)]);
        refresh(&core, 1, &[opened_now(1, "sha1", false)]);
        assert!(fired(&core).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_snooze_ending_or_a_refresh_missing_one_is_no_news() {
        let one = asked_of_you(1, "sha1");
        let (core, folder) = watching("held", std::slice::from_ref(&one));
        watch(&core, "is:direct", true);
        refresh(&core, 1, std::slice::from_ref(&one));
        refresh(&core, 1, &[]);
        refresh(&core, 1, std::slice::from_ref(&one));
        let later = Some(crate::holds::Snooze::Later);
        core.hold_pull(one.key(), "direct".into(), later).unwrap();
        refresh(&core, 1, std::slice::from_ref(&one));
        core.release_pull(one.key()).unwrap();
        refresh(&core, 1, std::slice::from_ref(&one));
        assert!(fired(&core).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_run_not_finished_is_taken_again_at_the_next_launch_unless_its_trigger_is_off() {
        let (core, folder) = watching("queue", &[]);
        watch(&core, "repo:acme/api", false);
        let pulls = [opened_now(1, "sha1", false), opened_now(2, "sha1", false)];
        refresh(&core, 1, &pulls);
        let taken = core.take_pending_triggers();
        assert_eq!(taken.len(), 2);
        assert!(core.take_pending_triggers().is_empty(), "each taken once");
        core.trigger_done(taken[0].id.clone()).unwrap();

        // The app quits during the second, and opens again on the same folder.
        let launch = || {
            let db = Database::in_memory().unwrap();
            db.add_account(Forge::GitHub, "github.com", "sam", TokenSource::Gh)
                .unwrap();
            db.cache_pulls(1, &pulls).unwrap();
            let core = Core::over(db, folder.clone());
            core.enable_triggers();
            core
        };
        assert_eq!(launch().take_pending_triggers(), taken[1..]);
        core.save_trigger(TriggerRule {
            enabled: false,
            ..rule("repo:acme/api", false, TriggerAction::Specialists)
        })
        .unwrap();
        assert!(launch().take_pending_triggers().is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_state_file_that_cannot_be_read_fires_nothing() {
        let (core, folder) = watching("garbled", &[]);
        watch(&core, "repo:acme/api", true);
        // As the first version wrote it.
        std::fs::write(core.triggers_state_file(), r#"{"t|1:acme/api#1": "sha0"}"#).unwrap();
        refresh(&core, 1, &[opened_now(1, "sha1", false)]);
        assert!(fired(&core).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_flag_is_kept_as_marks_are_however_it_was_written() {
        let (core, folder) = watching("flag", &[]);
        let flag = |mark: &str| {
            rule(
                "is:direct",
                false,
                TriggerAction::Flag { mark: mark.into() },
            )
        };
        let saved = core.save_trigger(flag(" Needs  Review ")).unwrap();
        assert_eq!(saved, [flag("needs-review")]);
        assert!(core.save_trigger(flag(" - ")).is_err());

        let file = core.triggers_file();
        let by_hand = std::fs::read_to_string(&file)
            .unwrap()
            .replace("needs-review", "Needs Review");
        std::fs::write(&file, by_hand).unwrap();
        assert_eq!(core.triggers().unwrap(), [flag("needs-review")]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_preview_counts_the_pull_requests_in_the_lists_that_match() {
        let other = Pull {
            repo: "acme/web".into(),
            ..sample_pull(1, 4, "sha1", false)
        };
        let pulls = [
            asked_of_you(1, "sha1"),
            sample_pull(1, 2, "sha1", false),
            sample_pull(1, 3, "sha1", true),
            other,
        ];
        let (core, folder) = watching("preview", &pulls);
        let count = |query: &str| core.preview_trigger(query.into()).unwrap();
        assert_eq!(count("is:direct is:team -is:draft"), 1);
        assert_eq!(count("repo:acme/api -is:draft"), 2);
        assert_eq!(count("is:nothing-there-is"), 0);
        assert_eq!(count("author:alice"), 4);
        std::fs::write(core.settings_file(), "[[excluded]]\nrepo = \"acme/web\"\n").unwrap();
        assert_eq!(count("author:alice"), 3);
        core.remove_account(1).unwrap();
        assert_eq!(count("author:alice"), 0);
        let _ = std::fs::remove_dir_all(&folder);
    }

    fn sh(command: &str, timeout: Duration) -> Ran {
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", command]);
        run_script(&mut shell, "{}".into(), timeout).unwrap()
    }

    #[test]
    fn a_script_that_prints_a_lot_runs_to_its_end() {
        let ran = sh(
            "echo first; head -c 1000000 /dev/zero | tr '\\0' x; head -c 1000000 /dev/zero >&2",
            Duration::from_secs(20),
        );
        assert!(ran.status.unwrap().success());
        assert_eq!(ran.stdout.lines().next(), Some("first"));
        assert!(ran.stdout.len() <= OUTPUT_KEPT);
    }

    #[test]
    fn a_script_that_leaves_something_running_does_not_hold_up_the_next() {
        let start = Instant::now();
        let ran = sh("sleep 20 & echo started", Duration::from_secs(15));
        assert!(ran.status.unwrap().success());
        assert_eq!(ran.stdout, "started");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_script_stopped_for_taking_too_long_takes_what_it_started_with_it() {
        let folder = temp_folder("stopped");
        let file = folder.join("late");
        let ran = sh(
            &format!("(sleep 2; touch '{}') & wait", file.display()),
            Duration::from_millis(300),
        );
        assert!(ran.status.is_none());
        std::thread::sleep(Duration::from_secs(3));
        assert!(!file.exists());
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
