//! Every Account's pull requests, fetched now and then off the main thread, and the lists made from them. One
//! [`Queue`] serves every window and the menu bar's count.

use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use gpui_kit::*;
use jiff::Timestamp;
use redpen_core::database::{Database, DatabaseError};
use redpen_core::{
    Account, Comment, Event, Excluded, Forge, Hold, Item, Lists, Pull, TokenSource, Watch,
};
use redpen_forges::{Search, Step};
use rust_i18n::t;

use crate::{database, hooks, menu_bar, settings};

pub struct Queue {
    /// The latest from every Account; an Account that couldn't be reached keeps what it had.
    pulls: Vec<Pull>,
    pub lists: Lists,
    pub accounts: Vec<Account>,
    /// What went wrong on the last refresh, an Account at a time.
    pub errors: Vec<String>,
    pub refreshed: Option<Timestamp>,
    pub refreshing: bool,
    /// What the refresh under way has done so far, said plainly, latest last, so there's more to see than a spinner
    /// while it waits: signing in, each search and how many it's found, a Forge being slow.
    pub steps: Vec<String>,
    /// What Undo takes back, latest last.
    undo: Vec<Undo>,
    /// How many pull requests the lists leave out for being in an excluded repository.
    pub excluded: usize,
    /// The examples' excluded repositories, kept here rather than in your Settings.
    examples_excluded: Vec<Excluded>,
    /// What's been said on each pull request previewed, by `Pull::key`, as of its `activity` then.
    conversations: HashMap<String, (Timestamp, Talk)>,
    /// What's been noted of each pull request, to tell at a refresh what's new for the hooks.
    watch: Watch,
    /// For the examples: made-up pull requests, with a database of their own in memory for what's done to them, so
    /// trying things out never touches yours, asks a Forge, runs a hook or changes the menu bar's count.
    examples: Option<Database>,
}

/// Something Undo can take back.
enum Undo {
    /// A Snooze or a Dismiss, on the pull request this `Pull::key` names.
    Hold(String),
    /// A repository excluded, and how it was excluded before, if it was.
    Exclude(String, Option<Excluded>),
}

/// A pull request's conversation, as far as it's been fetched.
#[derive(Clone)]
pub enum Talk {
    Loading,
    Loaded(Vec<Comment>),
    Failed(String),
}

struct Shared(Entity<Queue>);

impl Global for Shared {}

pub fn init(cx: &mut App) {
    let queue = cx.new(|cx| Queue {
        // What was fetched last time, shown at once while it's asked for again.
        pulls: if showing_sample() {
            vec![]
        } else {
            database::cached_pulls(cx)
        },
        lists: Lists::default(),
        accounts: database::accounts(cx),
        errors: vec![],
        // How old the cache is, so the footer says when it was really fetched and a launch knows whether to ask.
        refreshed: if showing_sample() {
            None
        } else {
            database::fetched(cx)
        },
        refreshing: false,
        steps: vec![],
        undo: vec![],
        excluded: 0,
        examples_excluded: vec![],
        conversations: HashMap::new(),
        watch: Watch::default(),
        examples: None,
    });
    cx.set_global(Shared(queue.clone()));
    // The lists from what was cached, so a launch shows them at once rather than nothing until the forges answer.
    queue.update(cx, |queue, cx| {
        // What's happened since the cache was fetched, even with Red Pen closed, is news at the first refresh.
        if let Some(fetched) = queue.refreshed {
            let accounts: Vec<i64> = queue.accounts.iter().map(|account| account.id).collect();
            queue.watch.start(&accounts, &queue.pulls, fetched);
        }
        queue.rebuild(cx);
    });
    // Captures show made-up pull requests, and tests what they're given: never anyone's own.
    if showing_sample() {
        queue.update(cx, |queue, cx| queue.show_sample(cx));
        return;
    }
    if cfg!(test) {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            let wait = cx.update(|cx| until_due(queue.read(cx).refreshed, cx));
            if wait.is_zero() {
                queue.update(cx, |queue, cx| queue.refresh(cx));
                // Time for the refresh to finish and say when it did, before looking again.
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
            } else {
                // Woken then to look again, rather than to refresh: ⌘R may have refreshed meanwhile.
                cx.background_executor().timer(wait).await;
            }
        }
    })
    .detach();
}

/// How long until the lists, last fetched `refreshed`, are due to be fetched again, as often as Settings says: none
/// if they've never been, so a launch with a fresh cache asks the forges nothing.
fn until_due(refreshed: Option<Timestamp>, cx: &App) -> Duration {
    let every = Duration::from_secs(u64::from(settings::current(cx).refresh_minutes.max(1)) * 60);
    let Some(refreshed) = refreshed else {
        return Duration::ZERO;
    };
    let since = Timestamp::now()
        .duration_since(refreshed)
        .try_into()
        .unwrap_or(Duration::ZERO);
    every.saturating_sub(since)
}

pub fn get(cx: &App) -> Option<Entity<Queue>> {
    cx.try_global::<Shared>().map(|shared| shared.0.clone())
}

/// A queue of made-up pull requests to try things on, kept apart from yours: see [`Queue::examples`].
pub fn examples(cx: &mut App) -> Option<Entity<Queue>> {
    let database = Database::in_memory()
        .inspect_err(|error| tracing::error!("no database for the examples: {error}"))
        .ok()?;
    let queue = cx.new(|_| Queue {
        pulls: vec![],
        lists: Lists::default(),
        accounts: vec![],
        errors: vec![],
        refreshed: None,
        refreshing: false,
        steps: vec![],
        undo: vec![],
        excluded: 0,
        examples_excluded: vec![],
        conversations: HashMap::new(),
        watch: Watch::default(),
        examples: Some(database),
    });
    queue.update(cx, |queue, cx| queue.show_sample(cx));
    Some(queue)
}

/// A step a fetch from `host` has taken, as the window says it.
fn step_said(host: &str, step: Step) -> String {
    let what = |search: Search| match search {
        Search::AskedOfYou => t!("pull requests asked of you"),
        Search::Reviewed => t!("pull requests you've reviewed"),
        Search::Yours => t!("your own pull requests"),
        Search::Followed => t!("pull requests in repositories you follow"),
    };
    match step {
        Step::Searching { search, found: 0 } => {
            t!(
                "Asking %{host} for %{what}…",
                host = host,
                what = what(search)
            )
        }
        Step::Searching { search, found } => t!(
            "Asking %{host} for %{what}: %{found} so far…",
            host = host,
            what = what(search),
            found = found
        ),
        Step::Fewer(count) => t!(
            "%{host} is slow to answer, so asking for %{count} at a time…",
            host = host,
            count = count
        ),
        Step::Checking { done, of } => t!(
            "Looking at each pull request on %{host}: %{done} of %{of}…",
            host = host,
            done = done + 1,
            of = of
        ),
        Step::Stacks => t!("Asking %{host} which are in stacks…", host = host),
    }
    .into_owned()
}

/// What a refresh found.
enum Found {
    /// There were no Accounts, and `gh` is signed in to GitHub as this user.
    Gh(String),
    Pulls(Vec<(Account, anyhow::Result<Vec<Pull>>)>),
}

/// Asks every Account again now, as after Settings changes them.
pub fn refresh(cx: &mut App) {
    if let Some(queue) = get(cx) {
        queue.update(cx, |queue, cx| {
            queue.accounts = database::accounts(cx);
            // Pull requests of Accounts that are gone go with them.
            let ids: Vec<i64> = queue.accounts.iter().map(|account| account.id).collect();
            queue.pulls.retain(|pull| ids.contains(&pull.account));
            queue.rebuild(cx);
            queue.refresh(cx);
        });
    }
}

impl Queue {
    /// Whether these are the examples, not your pull requests.
    pub fn is_examples(&self) -> bool {
        self.examples.is_some()
    }

    /// Whether the pull requests are made up, as the examples' and the captures' are.
    fn made_up(&self) -> bool {
        self.is_examples() || showing_sample()
    }

    /// Uses the database this queue keeps what's done to its pull requests in: the examples' own, or the app's.
    fn data<T: Default>(
        &self,
        cx: &App,
        what: &str,
        use_it: impl FnOnce(&Database) -> Result<T, DatabaseError>,
    ) -> T {
        database::with_in(self.examples.as_ref(), cx, what, use_it)
    }

    fn marks(&self, cx: &App) -> HashMap<String, Vec<String>> {
        self.data(cx, "no marks", Database::marks)
    }

    /// Shows the made-up pull requests, as if you'd looked at some before, some had changed since, and one were new.
    fn show_sample(&mut self, cx: &mut Context<Self>) {
        let pulls = sample::pulls();
        self.data(cx, "made-up history not kept", |database| {
            for earlier in sample::as_you_saw_them() {
                database.look(&earlier)?;
            }
            database.note_unseen(&pulls[1..2], false)?;
            database.note_unseen(&pulls, true)?;
            if let Some(waiting) = pulls.iter().find(|pull| pull.number == 4790) {
                database.mark(&waiting.key(), "waiting-for-author")?;
            }
            Ok(())
        });
        self.show(pulls, cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // Tests are given their pull requests, and never ask a Forge, whatever Accounts they add.
        if self.refreshing || self.made_up() || cfg!(test) {
            return;
        }
        self.refreshing = true;
        self.steps.clear();
        cx.notify();
        let accounts = database::accounts(cx);
        let known = self.pulls.clone();
        let (said, mut hear) = unbounded::<String>();
        let task = cx.background_spawn(async move {
            let say = |line: String| {
                tracing::info!("{line}");
                let _ = said.unbounded_send(line);
            };
            if accounts.is_empty() {
                say(t!("Looking for a GitHub sign-in in gh…").into_owned());
                let login = redpen_forges::token::gh("github.com")
                    .and_then(|token| redpen_forges::github_viewer("github.com", &token));
                return match login {
                    Ok(login) => {
                        say(t!(
                            "Signed in to GitHub as %{login}, through gh.",
                            login = login
                        )
                        .into_owned());
                        Found::Gh(login)
                    }
                    Err(error) => {
                        say(t!("gh isn't signed in to GitHub.").into_owned());
                        Found::Pulls(vec![]).with_error(error)
                    }
                };
            }
            Found::Pulls(
                accounts
                    .into_iter()
                    .map(|account| {
                        let host = account.host.clone();
                        let pulls = redpen_forges::fetch(&account, &known, &|step| {
                            say(step_said(&host, step))
                        });
                        say(match &pulls {
                            Ok(pulls) => t!(
                                "%{host}: %{count} pull requests.",
                                host = host,
                                count = pulls.len()
                            )
                            .into_owned(),
                            Err(error) => format!("{host}: {error:#}"),
                        });
                        (account, pulls)
                    })
                    .collect(),
            )
        });
        cx.spawn(async move |this, cx| {
            while let Some(line) = hear.next().await {
                let heard = this.update(cx, |queue, cx| {
                    queue.steps.push(line);
                    cx.notify();
                });
                if heard.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |queue, cx| {
                queue.refreshing = false;
                match found {
                    Found::Gh(login) => {
                        tracing::info!("signed in to GitHub as {login}, through gh");
                        database::add_account(
                            Forge::GitHub,
                            "github.com",
                            &login,
                            TokenSource::Gh,
                            cx,
                        );
                        // Signing in comes before the fetch it leads to, in what's said.
                        let signing_in = std::mem::take(&mut queue.steps);
                        queue.refresh(cx);
                        queue.steps.splice(0..0, signing_in);
                    }
                    Found::Pulls(results) => queue.take(results, cx),
                }
            });
        })
        .detach();
    }

    fn take(&mut self, results: Vec<(Account, anyhow::Result<Vec<Pull>>)>, cx: &mut Context<Self>) {
        self.accounts = database::accounts(cx);
        self.errors.clear();
        // The first time, everything's as you'd expect it; after that, a pull request Red Pen hasn't met is new.
        let first = database::seen(cx).is_empty();
        let marks = database::marks(cx);
        for (account, result) in results {
            match result {
                Ok(pulls) => {
                    let excluded = self.excluded_repos(cx);
                    for (event, pull) in self.watch.news(account.id, &pulls, Timestamp::now()) {
                        // An excluded repository's news is none of yours for now, hooks included.
                        if redpen_core::excludes(&excluded, &pull.repo, Timestamp::now()) {
                            continue;
                        }
                        let on = marks.get(&pull.key()).map(Vec::as_slice).unwrap_or(&[]);
                        hooks::fire(&event, &pull, on);
                    }
                    self.pulls.retain(|pull| pull.account != account.id);
                    database::cache_pulls(account.id, &pulls, cx);
                    database::note_unseen(&pulls, first, cx);
                    self.pulls.extend(pulls);
                }
                Err(error) => {
                    tracing::warn!("{}@{}: {error:#}", account.login, account.host);
                    self.errors
                        .push(format!("{}@{}: {error:#}", account.login, account.host));
                }
            }
        }
        // Nothing's forgotten while an Account can't be reached, since its pull requests may still be open.
        if self.errors.is_empty() {
            let open: Vec<String> = self.pulls.iter().map(Pull::key).collect();
            database::forget_holds_except(&open, cx);
        }
        self.refreshed = Some(Timestamp::now());
        self.rebuild(cx);
    }

    /// Shows `pulls` as though an Account had just given them, for tests and captures.
    pub fn show(&mut self, pulls: Vec<Pull>, cx: &mut Context<Self>) {
        self.pulls = pulls;
        self.refreshed = Some(Timestamp::now());
        self.rebuild(cx);
    }

    /// Makes the lists again from what's been fetched and what's held.
    pub fn rebuild(&mut self, cx: &mut Context<Self>) {
        let now = Timestamp::now();
        let excluded = self.excluded_repos(cx);
        let (pulls, left): (Vec<Pull>, Vec<Pull>) = self
            .pulls
            .iter()
            .cloned()
            .partition(|pull| !redpen_core::excludes(&excluded, &pull.repo, now));
        self.excluded = left.len();
        self.lists = Lists::make_seen(
            pulls,
            &self.data(cx, "no holds", Database::holds),
            &self.data(cx, "nothing seen", Database::seen),
            &self.marks(cx),
            Timestamp::now(),
        );
        if !self.is_examples() {
            menu_bar::set_count(self.lists.waiting_on_you(), cx);
        }
        cx.notify();
    }

    /// Notes that you've looked at the pull request `key` names, as it is now, so what's changed on it is no longer news.
    pub fn look(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(pull) = self.pulls.iter().find(|pull| pull.key() == key) else {
            return;
        };
        let news = self
            .lists
            .rows()
            .any(|item| item.pull.key() == key && !item.changes.is_empty());
        if news {
            self.data(cx, "not noted as seen", |database| database.look(pull));
            self.rebuild(cx);
        }
    }

    /// Puts `mark` on the pull request `key` names, or takes it off if it's on already.
    pub fn toggle_mark(&mut self, key: &str, mark: &str, cx: &mut Context<Self>) {
        let on = self.marks(cx).remove(key).unwrap_or_default();
        let event = if on.iter().any(|kept| kept == mark) {
            self.data(cx, "not unmarked", |database| {
                database.unmark(key, Some(mark))
            });
            Event::Unmarked(mark.to_string())
        } else {
            self.data(cx, "not marked", |database| database.mark(key, mark));
            Event::Marked(mark.to_string())
        };
        self.fire(&event, key, cx);
        self.rebuild(cx);
    }

    /// Takes every mark off the pull request `key` names.
    pub fn unmark_all(&mut self, key: &str, cx: &mut Context<Self>) {
        let on = self.marks(cx).remove(key).unwrap_or_default();
        self.data(cx, "not unmarked", |database| database.unmark(key, None));
        for mark in on {
            self.fire(&Event::Unmarked(mark), key, cx);
        }
        self.rebuild(cx);
    }

    /// Runs the hooks for `event` on the pull request `key` names, with its marks as they are now.
    fn fire(&self, event: &Event, key: &str, cx: &App) {
        if self.made_up() {
            return;
        }
        if let Some(pull) = self.pulls.iter().find(|pull| pull.key() == key) {
            let marks = self.marks(cx).remove(key).unwrap_or_default();
            hooks::fire(event, pull, &marks);
        }
    }

    /// Snoozes `item` until `until`, or with none, Dismisses it.
    pub fn hold(&mut self, item: &Item, until: Option<Timestamp>, cx: &mut Context<Self>) {
        let key = item.pull.key();
        let hold = Hold {
            until,
            since: Timestamp::now().max(item.pull.activity),
            place: item.place.key().to_string(),
        };
        self.data(cx, "not held", |database| database.hold(&key, &hold));
        let event = match until {
            Some(until) => Event::Snoozed(until),
            None => Event::Dismissed,
        };
        self.fire(&event, &key, cx);
        self.undo.push(Undo::Hold(key));
        self.rebuild(cx);
    }

    /// What's been said on `pull`, if it's been asked for since anything new happened on it.
    pub fn talk(&self, pull: &Pull) -> Option<&Talk> {
        self.conversations
            .get(&pull.key())
            .filter(|(activity, _)| *activity == pull.activity)
            .map(|(_, talk)| talk)
    }

    /// Asks for what's been said on `pull`, unless it's been asked for already.
    pub fn want_talk(&mut self, pull: &Pull, cx: &mut Context<Self>) {
        if self.talk(pull).is_some() {
            return;
        }
        let key = pull.key();
        let activity = pull.activity;
        if self.made_up() {
            self.conversations
                .insert(key, (activity, Talk::Loaded(sample::conversation(pull))));
            cx.notify();
            return;
        }
        if let Some(comments) = database::conversation(&key, activity, cx) {
            self.conversations
                .insert(key, (activity, Talk::Loaded(comments)));
            cx.notify();
            return;
        }
        let Some(account) = self
            .accounts
            .iter()
            .find(|account| account.id == pull.account)
            .cloned()
        else {
            return;
        };
        self.conversations
            .insert(key.clone(), (activity, Talk::Loading));
        cx.notify();
        let pull = pull.clone();
        let task = cx.background_spawn(async move { redpen_forges::conversation(&account, &pull) });
        cx.spawn(async move |this, cx| {
            let talk = match task.await {
                Ok(comments) => {
                    cx.update(|cx| database::cache_conversation(&key, activity, &comments, cx));
                    Talk::Loaded(comments)
                }
                Err(error) => Talk::Failed(format!("{error:#}")),
            };
            let _ = this.update(cx, |queue, cx| {
                queue.conversations.insert(key, (activity, talk));
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes back the latest Snooze, Dismiss or repository excluded. False if there's none to take back.
    pub fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        match self.undo.pop() {
            None => return false,
            Some(Undo::Hold(key)) => {
                self.data(cx, "not released", |database| database.release(&key));
            }
            Some(Undo::Exclude(repo, before)) => {
                self.change_excluded(cx, |excluded| {
                    excluded.retain(|kept| !kept.repo.eq_ignore_ascii_case(&repo));
                    excluded.extend(before);
                });
            }
        }
        self.rebuild(cx);
        true
    }

    /// The repositories excluded: the examples' own, or yours from Settings.
    pub fn excluded_repos(&self, cx: &App) -> Vec<Excluded> {
        if self.is_examples() {
            self.examples_excluded.clone()
        } else {
            settings::current(cx).excluded
        }
    }

    /// Changes the repositories excluded, the examples' or yours.
    fn change_excluded(&mut self, cx: &mut App, edit: impl FnOnce(&mut Vec<Excluded>)) {
        if self.is_examples() {
            edit(&mut self.examples_excluded);
        } else {
            settings::change_excluded(cx, edit);
        }
    }

    /// Excludes `repo` until `until` (none for good), for Undo to take back.
    pub fn exclude(&mut self, repo: &str, until: Option<Timestamp>, cx: &mut Context<Self>) {
        let before = self
            .excluded_repos(cx)
            .into_iter()
            .find(|kept| kept.repo.eq_ignore_ascii_case(repo));
        self.change_excluded(cx, |excluded| {
            redpen_core::exclude(excluded, repo, until, Timestamp::now());
        });
        self.undo.push(Undo::Exclude(repo.to_string(), before));
        self.rebuild(cx);
    }
}

impl Found {
    fn with_error(self, error: anyhow::Error) -> Found {
        tracing::info!("no accounts, and gh can't help: {error:#}");
        self
    }
}

/// Made-up pull requests, one or two in each list, for captures.
/// Whether the app shows made-up pull requests instead of anyone's own: in captures, and with `REDPEN_SAMPLE` set
/// (`just sample`), for working on how it looks.
pub fn showing_sample() -> bool {
    cfg!(feature = "screenshot") || std::env::var_os("REDPEN_SAMPLE").is_some()
}

mod sample {
    use jiff::{Timestamp, ToSpan as _};
    use redpen_core::{Checks, Comment, CommentKind, Label, Pull, Review, Reviewer, Verdict};

    /// Some of [`pulls`] as you last looked at them, before what's happened since.
    pub fn as_you_saw_them() -> Vec<Pull> {
        let now = pulls();
        let mut retry = now[0].clone();
        retry.comments -= 2;
        retry.checks = Checks::Pending;
        let mut rate = now
            .iter()
            .find(|pull| pull.number == 381)
            .cloned()
            .expect("381");
        rate.checks = Checks::Passing;
        rate.head = "a".to_string();
        vec![retry, rate]
    }

    /// A made-up conversation: a bot's summary, a review, a comment on a line, and a reply.
    pub fn conversation(pull: &Pull) -> Vec<Comment> {
        let ago = |hours: i64| Timestamp::now() - hours.hours();
        let other = if pull.author == "ana" { "bo" } else { "ana" };
        vec![
            Comment {
                author: "review-bot".to_string(),
                at: ago(7),
                body: "<h3>Summary</h3> This PR changes 4 files. Confidence: 4/5.".to_string(),
                kind: CommentKind::Reply,
                bot: true,
            },
            Comment {
                author: other.to_string(),
                at: ago(6),
                body: "Mostly good. One thing about the retry ceiling.".to_string(),
                kind: CommentKind::Review(Verdict::ChangesRequested),
                bot: false,
            },
            Comment {
                author: other.to_string(),
                at: ago(6),
                body: "Should this cap at `max_backoff`? Otherwise a long outage waits **hours**."
                    .to_string(),
                kind: CommentKind::Inline {
                    path: "src/lease.rs".to_string(),
                    line: Some(88),
                },
                bot: false,
            },
            Comment {
                author: pull.author.clone(),
                at: ago(2),
                body: "Good catch, capped it at five minutes.".to_string(),
                kind: CommentKind::Reply,
                bot: false,
            },
        ]
    }

    fn pull(number: u64, repo: &str, title: &str, author: &str, hours_ago: i64) -> Pull {
        let at = Timestamp::now() - hours_ago.hours();
        Pull {
            account: 1,
            viewer: "me".to_string(),
            repo: repo.to_string(),
            number,
            title: title.to_string(),
            body: format!(
                "## Why\n\n{title}, because the old way kept paging someone at 3am.\n\n## What\n\n- The change itself\n- A test that \
                 fails without it\n- `docs/` updated\n\n```rust\nlet lease = queue.lease(Duration::from_secs(30))?;\n```\n\n\
                 - [x] Ran it against staging\n- [ ] Load test"
            ),
            branch: title.to_lowercase().replace([' ', ',', ':', '\''], "-"),
            base: "main".to_string(),
            url: format!("https://github.com/{repo}/pull/{number}"),
            author: author.to_string(),
            draft: false,
            opened: at,
            activity: at,
            head: "b".to_string(),
            last_commit_at: Some(at),
            last_reply: None,
            requested: vec![],
            reviews: vec![],
            checks: Checks::Passing,
            conflicts: false,
            followed: false,
            labels: vec![],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
        }
    }

    fn review(author: &str, verdict: Verdict, commit: &str) -> Review {
        Review {
            author: author.to_string(),
            verdict,
            at: Timestamp::now() - 30.hours(),
            commit: Some(commit.to_string()),
        }
    }

    pub fn pulls() -> Vec<Pull> {
        let me = || vec![Reviewer::User("me".to_string())];
        vec![
            Pull {
                requested: me(),
                labels: vec![Label::new("bug", "d73a4a"), Label::new("p1", "fbca04")],
                comments: 4,
                topics: vec!["workflows".to_string()],
                ..pull(
                    4812,
                    "acme/scheduler",
                    "Retry flaky leases with backoff",
                    "ana",
                    26,
                )
            },
            Pull {
                requested: me(),
                checks: Checks::Pending,
                ..pull(377, "acme/api", "Paginate the audit log endpoint", "bo", 5)
            },
            Pull {
                reviews: vec![review("me", Verdict::ChangesRequested, "a")],
                ..pull(
                    4790,
                    "acme/scheduler",
                    "Move the worker pool onto tokio",
                    "cy",
                    50,
                )
            },
            Pull {
                requested: vec![Reviewer::Team("acme/platform".to_string())],
                labels: vec![Label::new("dependencies", "0366d6")],
                ..pull(
                    90,
                    "acme/infra",
                    "Bump the Postgres operator to 1.14",
                    "dee",
                    3,
                )
            },
            Pull {
                checks: Checks::Failing,
                labels: vec![Label::new("security", "5319e7")],
                ..pull(381, "acme/api", "Rate limit by API key, not by IP", "me", 2)
            },
            Pull {
                reviews: vec![review("ana", Verdict::Approved, "b")],
                ..pull(
                    4815,
                    "acme/scheduler",
                    "Explain lease expiry in the docs",
                    "me",
                    8,
                )
            },
            Pull {
                requested: vec![Reviewer::User("bo".to_string())],
                ..pull(
                    95,
                    "acme/infra",
                    "Split the staging cluster's node pools",
                    "me",
                    20,
                )
            },
            Pull {
                conflicts: true,
                reviews: vec![review("bo", Verdict::ChangesRequested, "b")],
                ..pull(
                    402,
                    "acme/api",
                    "Drop the legacy webhook endpoint",
                    "me",
                    30,
                )
            },
            Pull {
                followed: true,
                labels: vec![Label::new("design", "c5def5")],
                ..pull(
                    1203,
                    "acme/web",
                    "Switch the date picker to the platform one",
                    "fen",
                    4,
                )
            },
            Pull {
                followed: true,
                bot: true,
                labels: vec![Label::new("dependencies", "0366d6")],
                ..pull(
                    1207,
                    "acme/web",
                    "Update rust crate tokio to 1.48",
                    "renovate[bot]",
                    1,
                )
            },
            Pull {
                draft: true,
                // Stacked on 4815.
                base: "explain-lease-expiry-in-the-docs".to_string(),
                ..pull(
                    4820,
                    "acme/scheduler",
                    "Sketch: priorities for queued runs",
                    "me",
                    70,
                )
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::step_said;
    use redpen_forges::{Search, Step};

    #[test]
    fn a_refresh_says_what_it_is_doing_as_it_goes() {
        let said: Vec<String> = [
            Step::Searching {
                search: Search::AskedOfYou,
                found: 0,
            },
            Step::Searching {
                search: Search::Yours,
                found: 20,
            },
            Step::Fewer(8),
            Step::Checking { done: 0, of: 12 },
            Step::Stacks,
        ]
        .into_iter()
        .map(|step| step_said("github.com", step))
        .collect();
        insta::assert_snapshot!(said.join("\n"), @r"
        Asking github.com for pull requests asked of you…
        Asking github.com for your own pull requests: 20 so far…
        github.com is slow to answer, so asking for 8 at a time…
        Looking at each pull request on github.com: 1 of 12…
        Asking github.com which are in stacks…
        ");
    }
}
