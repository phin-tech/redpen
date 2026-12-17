//! Hooks: programs of your own run when something happens on a pull request, listed in `hooks.toml` beside the
//! settings (`docs/hooks.md` in Red Pen). As the GPUI app does: what a refresh brings is compared with what was noted
//! before (`redpen_core::Watch`), a Snooze or Dismiss is news at once, and each hook runs by your login shell on a
//! thread of its own, one at a time, given the pull request as JSON and in `REDPEN_*` variables. How each went is said
//! in the app's log.
//!
//! The app turns them on as it starts; until then, and in a scripted run, none runs, since the data is a copy and
//! the hooks are yours.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use redpen_core::database::Database;
use redpen_core::hooks::{environment, payload};
use redpen_core::{Event, Hook, Pull, Settings, Watch};

use crate::logs::{LogLevel, log};
use crate::{Core, FfiError};

/// How long a hook may run before it's stopped, so one that hangs doesn't keep the rest from running.
const TIMEOUT: Duration = Duration::from_secs(30);

/// What the engine keeps for hooks between calls.
#[derive(Default)]
pub(crate) struct Hooks {
    /// What's been noted of every pull request, started at the first refresh from what was cached before it.
    watch: Mutex<Option<Watch>>,
    on: AtomicBool,
}

/// One hook to run, with what it's given.
struct Run {
    hook: Hook,
    input: String,
    environment: Vec<(String, String)>,
}

/// The hooks in `file` that run on `event`, each with what it's given. A hook on an event Red Pen doesn't have is
/// said in the log and never runs.
fn due(file: &Path, event: &Event, pull: &Pull, marks: &[String], at: Timestamp) -> Vec<Run> {
    // Read each time, so a hook added while the app runs works without a restart.
    let hooks = match Hook::load(file) {
        Ok(hooks) => hooks,
        Err(error) => {
            log(
                LogLevel::Warning,
                format!("no hooks run: {:#}", anyhow::Error::from(error)),
            );
            return vec![];
        }
    };
    let input = payload(event, pull, marks, at).to_string();
    hooks
        .into_iter()
        .filter(|hook| {
            if !hook.knows_its_event() {
                log(
                    LogLevel::Warning,
                    format!(
                        "a hook in {} is on \"{}\", which isn't an event: it never runs",
                        file.display(),
                        hook.on
                    ),
                );
            }
            hook.on == event.name()
        })
        .map(|hook| Run {
            hook,
            input: input.clone(),
            environment: environment(event, pull, marks),
        })
        .collect()
}

impl Core {
    fn hooks_file(&self) -> PathBuf {
        self.folder.join("hooks.toml")
    }

    /// Starts watching from what was cached before a refresh keeps what it fetched, once, so what happened since the
    /// last fetch, even with the app closed, is news at the first refresh.
    /// What goes wrong is logged: Hooks never stop a refresh keeping what it fetched.
    pub(crate) fn watch_from_cache(&self, database: &Database) {
        if let Err(error) = self.try_watch_from_cache(database) {
            log(LogLevel::Warning, format!("hooks aren't watching: {error}"));
        }
    }

    fn try_watch_from_cache(&self, database: &Database) -> Result<(), FfiError> {
        let mut watch = self
            .hooks
            .watch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if watch.is_some() {
            return Ok(());
        }
        let mut started = Watch::default();
        if let Some(fetched) = database.fetched()? {
            let accounts: Vec<i64> = database
                .accounts()?
                .iter()
                .map(|account| account.id)
                .collect();
            started.start(&accounts, &database.cached_pulls()?, fetched);
        }
        *watch = Some(started);
        Ok(())
    }

    /// Runs the hooks for what's new in `pulls`, the latest from `account`, before they're kept. A repository the
    /// settings leave out has news that's none of yours for now.
    pub(crate) fn hooks_for_refresh(&self, database: &Database, account: i64, pulls: &[Pull]) {
        if let Err(error) = self.try_hooks_for_refresh(database, account, pulls) {
            log(LogLevel::Warning, format!("no hooks run: {error}"));
        }
    }

    fn try_hooks_for_refresh(
        &self,
        database: &Database,
        account: i64,
        pulls: &[Pull],
    ) -> Result<(), FfiError> {
        let now = Timestamp::now();
        let news = {
            let mut watch = self
                .hooks
                .watch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            watch
                .get_or_insert_with(Watch::default)
                .news(account, pulls, now)
        };
        if news.is_empty() || !self.hooks.on.load(Ordering::Relaxed) {
            return Ok(());
        }
        let settings = Settings::load(&self.settings_file());
        let marks = database.marks()?;
        for (event, pull) in news {
            if settings.leaves_out(&pull.repo, pull.picked || pull.followed, now) {
                continue;
            }
            let on = marks.get(&pull.key()).map(Vec::as_slice).unwrap_or(&[]);
            self.start(due(&self.hooks_file(), &event, &pull, on, now));
        }
        Ok(())
    }

    /// Runs the hooks for `event` on the pull request `key` names, which you've just held. What goes wrong is logged,
    /// since the hold itself was made.
    pub(crate) fn hooks_for(&self, event: &Event, key: &str) {
        if let Err(error) = self.try_hooks_for(event, key) {
            log(LogLevel::Warning, format!("no hooks run: {error}"));
        }
    }

    fn try_hooks_for(&self, event: &Event, key: &str) -> Result<(), FfiError> {
        if !self.hooks.on.load(Ordering::Relaxed) {
            return Ok(());
        }
        let database = self.database();
        let Some(pull) = database
            .cached_pulls()?
            .into_iter()
            .find(|pull| pull.key() == key)
        else {
            return Ok(());
        };
        let marks = database.marks()?.remove(key).unwrap_or_default();
        drop(database);
        self.start(due(
            &self.hooks_file(),
            event,
            &pull,
            &marks,
            Timestamp::now(),
        ));
        Ok(())
    }

    fn start(&self, runs: Vec<Run>) {
        for run in runs {
            if worker().send(run).is_err() {
                log(LogLevel::Warning, "the hooks' thread has stopped");
            }
        }
    }
}

#[uniffi::export]
impl Core {
    /// Lets hooks run from now on, or stops them. They're off until the app turns them on.
    pub fn set_hooks_on(&self, on: bool) {
        self.hooks.on.store(on, Ordering::Relaxed);
    }

    /// Where the hooks are listed, for Settings to show.
    pub fn hooks_path(&self) -> String {
        self.hooks_file().display().to_string()
    }

    /// How many hooks are listed, and what's wrong with the file if it can't be read.
    pub fn hooks_listed(&self) -> Result<u32, FfiError> {
        Hook::load(&self.hooks_file())
            .map(|hooks| u32::try_from(hooks.len()).unwrap_or(u32::MAX))
            .map_err(|error| FfiError::Other(format!("{:#}", anyhow::Error::from(error))))
    }
}

/// The thread hooks run on, started the first time one runs, so two appending to one file never interleave.
fn worker() -> &'static Sender<Run> {
    static WORKER: OnceLock<Sender<Run>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (sender, receiver) = channel::<Run>();
        std::thread::Builder::new()
            .name("hooks".to_string())
            .spawn(move || {
                for run in receiver {
                    let started = Instant::now();
                    match run_one(&run, &login_shell()) {
                        Ok(output) => log(
                            LogLevel::Info,
                            format!(
                                "hook `{}` ran on {} in {:.1?}{output}",
                                run.hook.run,
                                run.hook.on,
                                started.elapsed()
                            ),
                        ),
                        Err(error) => log(
                            LogLevel::Warning,
                            format!("hook `{}`: {error:#}", run.hook.run),
                        ),
                    }
                }
            })
            .expect("a thread for hooks");
        sender
    })
}

/// Your shell, run as a login shell, so a hook finds what it would in a terminal: an app opened from the Finder gets
/// a bare PATH otherwise.
fn login_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string())
}

/// Runs one hook with `shell` to the end, or until [`TIMEOUT`], and says what it printed.
fn run_one(run: &Run, shell: &str) -> anyhow::Result<String> {
    use anyhow::Context as _;
    let mut child = Command::new(shell)
        .arg("-l")
        .arg("-c")
        .arg(&run.hook.run)
        .envs(run.environment.iter().cloned())
        .current_dir(std::env::var_os("HOME").unwrap_or_else(|| "/".into()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("couldn't start it with {shell}"))?;
    // A hook that doesn't read its input closes the pipe early, which is fine.
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(run.input.as_bytes());
    }
    // Read as it goes, so a hook that prints a lot doesn't stall on a full pipe.
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut text);
            }
            text
        })
    };
    let stdout = drain(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let stderr = drain(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().context("couldn't wait for it")? {
            break Some(status);
        }
        if started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let printed = |handle: std::thread::JoinHandle<String>| {
        let text = handle.join().unwrap_or_default();
        let text = text.trim();
        if text.is_empty() {
            String::new()
        } else {
            format!(": {text}")
        }
    };
    let (stdout, stderr) = (printed(stdout), printed(stderr));
    match status {
        None => anyhow::bail!("stopped after {} seconds{stderr}", TIMEOUT.as_secs()),
        Some(status) if !status.success() => anyhow::bail!("failed ({status}){stderr}"),
        Some(_) => Ok(format!("{stdout}{stderr}")),
    }
}

/// A Core over an empty database in a folder of its own with `settings` as its settings file, for tests that read or
/// write files beside the database.
#[cfg(test)]
pub(crate) fn scratch_core(name: &str, settings: &str) -> Core {
    let folder = std::env::temp_dir().join(format!("redpen-ffi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("settings.toml"), settings).unwrap();
    Core::over(Database::in_memory().unwrap(), folder)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use redpen_core::pull::{Forge, Review, TokenSource, Verdict};

    fn run(command: &str) -> anyhow::Result<String> {
        run_one(
            &Run {
                hook: Hook {
                    on: "reviewed".to_string(),
                    run: command.to_string(),
                },
                input: r#"{"event":"reviewed"}"#.to_string(),
                environment: vec![("REDPEN_NUMBER".to_string(), "12".to_string())],
            },
            "/bin/sh",
        )
    }

    #[test]
    fn a_hook_reads_the_event_and_sees_the_variables() {
        let printed = run(r#"read line; echo "$line #$REDPEN_NUMBER""#).unwrap();
        assert_eq!(printed, r#": {"event":"reviewed"} #12"#);
    }

    #[test]
    fn a_hook_that_fails_says_why() {
        let error = run("echo nope >&2; exit 3").unwrap_err();
        assert_eq!(format!("{error:#}"), "failed (exit status: 3): nope");
    }

    pub(crate) fn pull(account: i64, number: u64) -> Pull {
        let at: Timestamp = "2026-11-04T09:00:00Z".parse().unwrap();
        Pull {
            account,
            viewer: "me".into(),
            repo: "acme/api".into(),
            number,
            title: "Paginate".into(),
            body: String::new(),
            branch: "paginate".into(),
            base: "main".into(),
            url: format!("https://github.com/acme/api/pull/{number}"),
            author: "bo".into(),
            draft: false,
            opened: at,
            activity: at,
            head: "abc123".into(),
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
        }
    }

    pub(crate) fn account(core: &Core) -> i64 {
        core.database()
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
            .unwrap()
    }

    #[test]
    fn only_the_hooks_on_the_event_are_due_each_given_the_pull_request() {
        let core = scratch_core("hooks-due", "");
        std::fs::write(
            core.hooks_file(),
            "[[hook]]\non = \"dismissed\"\nrun = \"one\"\n\n[[hook]]\non = \"snoozed\"\nrun = \"two\"\n\n\
             [[hook]]\non = \"nonsense\"\nrun = \"never\"\n",
        )
        .unwrap();
        let runs = due(
            &core.hooks_file(),
            &Event::Dismissed,
            &pull(1, 7),
            &["x".into()],
            Timestamp::now(),
        );
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].hook.run, "one");
        assert!(runs[0].input.contains(r#""number":7"#), "{}", runs[0].input);
        assert!(
            runs[0]
                .environment
                .contains(&("REDPEN_MARKS".to_string(), "x".to_string()))
        );
    }

    #[test]
    fn a_refresh_is_news_only_for_what_changed_since_the_cache_and_only_once_hooks_are_on() {
        let core = scratch_core("hooks-news", "");
        let id = account(&core);
        let before = pull(id, 1);
        {
            let database = core.database();
            database
                .cache_pulls(id, std::slice::from_ref(&before))
                .unwrap();
            core.watch_from_cache(&database);
        }
        assert_eq!(core.hooks_listed().unwrap(), 0);
        let marker = core.folder.join("ran");
        std::fs::write(
            core.hooks_file(),
            format!(
                "[[hook]]\non = \"reviewed\"\nrun = \"echo $REDPEN_NUMBER >> '{}'\"\n",
                marker.display()
            ),
        )
        .unwrap();
        assert_eq!(core.hooks_listed().unwrap(), 1);
        let mut reviewed = before.clone();
        reviewed.reviews = vec![Review {
            author: "me".into(),
            verdict: Verdict::Approved,
            at: Timestamp::now(),
            commit: None,
        }];
        // Off: noted, but nothing runs.
        core.hooks_for_refresh(&core.database(), id, std::slice::from_ref(&reviewed));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!marker.exists());
        // On, and reviewed again: news, and the hook runs.
        core.set_hooks_on(true);
        reviewed.reviews[0].at = Timestamp::now() + jiff::SignedDuration::from_secs(5);
        core.hooks_for_refresh(&core.database(), id, std::slice::from_ref(&reviewed));
        for _ in 0..100 {
            if marker.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "1");
    }

    #[test]
    fn hooks_are_off_until_turned_on_and_say_where_they_are_listed() {
        let core = scratch_core("hooks-off", "");
        assert!(core.hooks_path().ends_with("hooks.toml"));
        std::fs::write(core.hooks_file(), "not toml [").unwrap();
        assert!(core.hooks_listed().is_err());
        core.hooks_for(&Event::Dismissed, "1:acme/api#1");
    }

    #[test]
    fn snoozing_and_dismissing_run_their_hooks_at_once() {
        let core = scratch_core("hooks-hold", "");
        let id = account(&core);
        let held = pull(id, 3);
        core.database()
            .cache_pulls(id, std::slice::from_ref(&held))
            .unwrap();
        let marker = core.folder.join("held");
        std::fs::write(
            core.hooks_file(),
            format!(
                "[[hook]]\non = \"snoozed\"\nrun = \"echo $REDPEN_EVENT $REDPEN_NUMBER >> '{0}'\"\n\n\
                 [[hook]]\non = \"dismissed\"\nrun = \"echo $REDPEN_EVENT >> '{0}'\"\n",
                marker.display()
            ),
        )
        .unwrap();
        core.set_hooks_on(true);
        core.hold_pull(held.key(), "review".into(), Some(crate::Snooze::Later))
            .unwrap();
        core.hold_pull(held.key(), "review".into(), None).unwrap();
        for _ in 0..100 {
            if std::fs::read_to_string(&marker).is_ok_and(|text| text.lines().count() == 2) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            "snoozed 3\ndismissed\n"
        );
    }

    #[test]
    fn marking_and_unmarking_run_their_hooks_once_for_each_mark() {
        let core = scratch_core("hooks-marks", "");
        let id = account(&core);
        let marked = pull(id, 4);
        core.database()
            .cache_pulls(id, std::slice::from_ref(&marked))
            .unwrap();
        let marker = core.folder.join("marked");
        std::fs::write(
            core.hooks_file(),
            format!(
                "[[hook]]\non = \"marked\"\nrun = \"echo $REDPEN_EVENT $REDPEN_MARK of $REDPEN_MARKS >> '{0}'\"\n\n\
                 [[hook]]\non = \"unmarked\"\nrun = \"echo $REDPEN_EVENT $REDPEN_MARK >> '{0}'\"\n",
                marker.display()
            ),
        )
        .unwrap();
        core.set_hooks_on(true);
        core.toggle_mark(marked.key(), "blocked".into()).unwrap();
        core.toggle_mark(marked.key(), "ask ana".into()).unwrap();
        core.toggle_mark(marked.key(), "blocked".into()).unwrap();
        let had = core.unmark_all(marked.key()).unwrap();
        core.put_marks(marked.key(), had).unwrap();
        for _ in 0..100 {
            if std::fs::read_to_string(&marker).is_ok_and(|text| text.lines().count() == 5) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            "marked blocked of blocked\nmarked ask-ana of blocked ask-ana\nunmarked blocked\n\
             unmarked ask-ana\nmarked ask-ana of ask-ana\n"
        );
    }
}
