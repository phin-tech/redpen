//! Every Account's pull requests, fetched now and then off the main thread, and the lists made from them. One
//! [`Queue`] serves every window and the menu bar's count.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use gpui_kit::*;
use jiff::Timestamp;
use redpen_core::database::{Database, DatabaseError};
use redpen_core::house::HouseNote;
use redpen_core::notes::{Ink, NewNote, Note, Review};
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
    /// How many more they leave out for being outside the repositories they're limited to.
    pub limited: usize,
    /// The examples' excluded repositories, kept here rather than in your Settings.
    examples_excluded: Vec<Excluded>,
    /// What's been said on each pull request previewed, by `Pull::key`, as of its `activity` then.
    conversations: HashMap<String, (Timestamp, Talk)>,
    /// What each pull request changes, by `Pull::key`, as of its head commit then.
    patches: HashMap<String, (String, Patch)>,
    /// Each pull request's checks, by `Pull::key`.
    checks: HashMap<String, CheckList>,
    /// The House note files in each pull request's repository, by `Pull::key`, as of its head commit then; none while
    /// they're asked for.
    house: HashMap<String, (String, Option<Vec<HouseNote>>)>,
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
    /// A picked pull request put back, by its Account, `owner/name` and number.
    Unpick(i64, String, u64),
}

/// What a pull request changes, as a unified diff, as far as it's been fetched.
#[derive(Clone)]
pub enum Patch {
    Loading,
    Loaded(Arc<str>),
    Failed(String),
}

/// Each check on a pull request's head commit, as last asked. Asked again whenever they're shown, since a check
/// finishes without a new commit; what was had stays on screen meanwhile.
#[derive(Clone, Default)]
pub struct CheckList {
    pub head: String,
    pub got: Option<Result<Vec<redpen_forges::Check>, String>>,
    pub asking: bool,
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
        limited: 0,
        examples_excluded: vec![],
        conversations: HashMap::new(),
        patches: HashMap::new(),
        checks: HashMap::new(),
        house: HashMap::new(),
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
        limited: 0,
        examples_excluded: vec![],
        conversations: HashMap::new(),
        patches: HashMap::new(),
        checks: HashMap::new(),
        house: HashMap::new(),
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
    pub fn made_up(&self) -> bool {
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

    /// The notes on `pull`'s changes, and its repository's House notes, from this queue's database.
    pub fn notes(&self, pull: &Pull, cx: &App) -> Vec<Note> {
        self.notes_on(&pull.key(), &pull.repo, cx)
    }

    /// The notes kept under `key`, a pull request's or Local Changes', and `repo`'s House notes.
    pub fn notes_on(&self, key: &str, repo: &str, cx: &App) -> Vec<Note> {
        self.data(cx, "no notes", |database| database.notes(key, repo))
    }

    /// The files of the changes `key` names marked Viewed, by path, with the fingerprint of their changes then.
    pub fn viewed(&self, key: &str, cx: &App) -> HashMap<String, String> {
        self.data(cx, "no files viewed", |database| database.viewed(key))
    }

    /// Marks `path` in the changes `key` names Viewed with its changes as `fingerprint` says, or, with None, not.
    pub fn set_viewed(&self, key: &str, path: &str, fingerprint: Option<&str>, cx: &App) {
        self.data(cx, "file not marked viewed", |database| {
            database.set_viewed(key, path, fingerprint)
        })
    }

    /// The tour an agent made of the changes `key` names, a pull request's or Local Changes', if there is one made on
    /// `head`, their head commit now.
    pub fn tour_on(&self, key: &str, head: &str, cx: &App) -> Option<redpen_core::tours::Tour> {
        self.data(cx, "no tour", |database| database.tour(key, head))
    }

    /// What's been said at the stops of the tour with id `tour`, by you and the agent.
    pub fn tour_thread(&self, tour: i64, cx: &App) -> Vec<redpen_core::tours::Said> {
        self.data(cx, "no tour thread", |database| database.tour_thread(tour))
    }

    /// Says `body` at stop `stop` (from zero) of the tour with id `tour`, as `by`.
    pub fn add_tour_said(&self, tour: i64, stop: usize, by: &str, body: &str, cx: &App) {
        self.data(cx, "not said", |database| {
            database.add_tour_said(tour, stop, by, body).map(|_| ())
        });
    }

    /// Notes that you've been shown the tour of the changes `key` names.
    pub fn see_tour(&self, key: &str, cx: &App) {
        self.data(cx, "tour not marked seen", |database| {
            database.see_tour(key)
        });
    }

    /// The note with `id`, if it's still kept.
    pub fn note(&self, id: i64, cx: &App) -> Option<Note> {
        self.data(cx, "no note", |database| database.note(id))
    }

    /// Keeps `note`, and says its id.
    pub fn add_note(&self, note: &NewNote, cx: &App) -> Option<i64> {
        self.data(cx, "note not kept", |database| {
            database.add_note(note).map(Some)
        })
    }

    pub fn resolve_note(&self, id: i64, resolved: bool, cx: &App) {
        self.data(cx, "note not resolved", |database| {
            database.resolve_note(id, resolved)
        });
    }

    /// Active Agent-proposed conflict resolutions for `subject`.
    pub fn conflict_proposals(
        &self,
        subject: &str,
        cx: &App,
    ) -> Vec<redpen_core::conflicts::ConflictProposal> {
        self.data(cx, "no conflict proposals", |database| {
            database.conflict_proposals(subject)
        })
    }

    /// Dismisses a conflict resolution proposal by id.
    pub fn dismiss_conflict_proposal(&self, id: i64, cx: &App) {
        self.data(cx, "conflict proposal not dismissed", |database| {
            database.dismiss_conflict_proposal(id)
        });
    }

    /// Clears all conflict resolution proposals for `subject`.
    pub fn clear_conflict_proposals(&self, subject: &str, cx: &App) {
        self.data(cx, "conflict proposals not cleared", |database| {
            database.clear_conflict_proposals(subject)
        });
    }

    /// Rewords the note with `id`, in `ink`, on the changes `pull` names, keeping who wrote it.
    pub fn edit_note(&self, id: i64, body: &str, ink: Ink, pull: &str, cx: &App) {
        self.data(cx, "note not edited", |database| {
            database.edit_note(id, body, ink, pull)
        });
    }

    /// The head commit `pull`'s changes were last looked at, and notes that they're being looked at now.
    pub fn see_changes(&self, pull: &Pull, cx: &App) -> Option<String> {
        let key = pull.key();
        let seen = self.data(cx, "changes not seen", |database| {
            database.changes_seen(&key)
        });
        self.data(cx, "changes not noted as seen", |database| {
            database.see_changes(&key, &pull.head)
        });
        seen
    }

    /// What's changed in `pull` since `base`, off the main thread. The examples have no Forge, so theirs is everything.
    pub fn compare(&self, pull: &Pull, base: &str, cx: &App) -> Task<anyhow::Result<String>> {
        if self.made_up() {
            return Task::ready(Ok(sample::diff(pull)));
        }
        let Some(account) = self
            .accounts
            .iter()
            .find(|account| account.id == pull.account)
            .cloned()
        else {
            return Task::ready(Err(anyhow::anyhow!("its Account has been removed")));
        };
        let (pull, base) = (pull.clone(), base.to_string());
        cx.background_spawn(
            async move { redpen_forges::compare(&account, &pull, &base, &pull.head) },
        )
    }

    /// How many open Findings each pull request has, by `Pull::key`.
    pub fn open_findings(&self, cx: &App) -> HashMap<String, usize> {
        self.data(cx, "no findings", Database::open_findings)
    }

    pub fn promote_note(&self, id: i64, promoted: bool, cx: &App) {
        self.data(cx, "note not promoted", |database| {
            database.promote_note(id, promoted)
        });
    }

    /// Keeps a round of feedback on the Local Changes `key` names, and says its id.
    pub fn send_round(
        &self,
        key: &str,
        verdict: redpen_core::Verdict,
        text: &str,
        cx: &App,
    ) -> Option<i64> {
        self.data(cx, "round not kept", |database| {
            database.send_round(key, verdict, text).map(Some)
        })
    }

    pub fn posted_notes(&self, ids: &[i64], url: &str, cx: &App) {
        self.data(cx, "notes not marked posted", |database| {
            database.posted_notes(ids, url)
        });
    }

    /// Posts `review` on `pull` from its Account, off the main thread, and says where it went. The examples' made-up
    /// pull requests have no Forge, so theirs goes nowhere.
    pub fn post_review(
        &self,
        pull: &Pull,
        review: Review,
        cx: &App,
    ) -> Task<anyhow::Result<String>> {
        if self.made_up() {
            return Task::ready(Ok(pull.url.clone()));
        }
        let Some(account) = self
            .accounts
            .iter()
            .find(|account| account.id == pull.account)
            .cloned()
        else {
            return Task::ready(Err(anyhow::anyhow!("its Account has been removed")));
        };
        let pull = pull.clone();
        cx.background_spawn(async move { redpen_forges::post_review(&account, &pull, &review) })
    }

    /// Posts `answer` to a review comment on `pull`'s Forge as you, and says where it is.
    pub fn post_answer(
        &self,
        pull: &Pull,
        answer: redpen_core::notes::Answer,
        cx: &App,
    ) -> Task<anyhow::Result<String>> {
        if self.made_up() {
            return Task::ready(Ok(pull.url.clone()));
        }
        let Some(account) = self
            .accounts
            .iter()
            .find(|account| account.id == pull.account)
            .cloned()
        else {
            return Task::ready(Err(anyhow::anyhow!("its Account has been removed")));
        };
        let pull = pull.clone();
        cx.background_spawn(async move { redpen_forges::post_answer(&account, &pull, &answer) })
    }

    pub fn delete_note(&self, id: i64, cx: &App) {
        self.data(cx, "note not deleted", |database| database.delete_note(id));
    }

    /// Changes whenever any note does, here or from an agent, so the diff can tell when to read them again.
    pub fn notes_changed(&self, cx: &App) -> i64 {
        self.data(cx, "notes not read", Database::notes_changed)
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
                let diff = sample::diff(waiting);
                let tour = sample::tour(&diff, &waiting.head);
                let id = database.set_tour(&waiting.key(), &tour)?;
                database.add_tour_said(
                    id,
                    0,
                    "you",
                    "Does dropping the pool wait for its tasks?",
                )?;
                database.add_tour_said(id, 0, "Claude Code", SAMPLE_ANSWER)?;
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
                    // A picked pull request that didn't come back is merged, closed or gone, so it's put back.
                    for (repo, number) in &account.picks {
                        let open = pulls.iter().any(|pull| {
                            pull.repo.eq_ignore_ascii_case(repo) && pull.number == *number
                        });
                        if !open {
                            self.data(cx, "not put back", |database| {
                                database.unpick(account.id, repo, *number)
                            });
                        }
                    }
                    let excluded = self.excluded_repos(cx);
                    let limited_to = self.limited_to(cx);
                    for (event, pull) in self.watch.news(account.id, &pulls, Timestamp::now()) {
                        // A repository left out of the lists has news that's none of yours for now, hooks included.
                        if left_out(&excluded, &limited_to, &pull, Timestamp::now()) {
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

    /// Picks the pull request `text` names (`owner/name#12`, or its address) to review, though it asks nothing of you,
    /// through the Account on its host: it's fetched to see it's there and open, then kept, and listed under Picked.
    /// Says its `Pull::key`, to show it, or why it couldn't be picked.
    pub fn pick(&mut self, text: &str, cx: &mut Context<Self>) -> Task<anyhow::Result<String>> {
        let Some((host, repo, number)) = redpen_core::pull_to_pick(text) else {
            return Task::ready(Err(anyhow::anyhow!(
                t!("That isn't a pull request. Write owner/name#12, or paste its address.")
                    .into_owned()
            )));
        };
        let accounts = database::accounts(cx);
        // Without a host it's on GitHub, unless there's only one Account to look through.
        let account = match &host {
            Some(host) => accounts
                .iter()
                .find(|account| account.host.eq_ignore_ascii_case(host)),
            None if accounts.len() == 1 => accounts.first(),
            None => accounts.iter().find(|account| account.host == "github.com"),
        };
        let Some(account) = account.cloned() else {
            let host = host.unwrap_or_else(|| "github.com".to_string());
            return Task::ready(Err(anyhow::anyhow!(
                t!(
                    "There's no Account on %{host}. Add one in Settings › Accounts.",
                    host = host
                )
                .into_owned()
            )));
        };
        let name = format!("{repo}#{number}");
        let fetch = cx.background_spawn({
            let (account, repo) = (account.clone(), repo.clone());
            async move { redpen_forges::fetch_pick(&account, &repo, number) }
        });
        cx.spawn(async move |this, cx| {
            let pull = match fetch.await {
                Ok(Some(pull)) => pull,
                Ok(None) => {
                    anyhow::bail!(t!("%{pull} is merged or closed.", pull = name).into_owned())
                }
                Err(error) => return Err(error),
            };
            let key = pull.key();
            this.update(cx, |queue, cx| {
                queue.data(cx, "not picked", |database| {
                    database.pick(account.id, &pull.repo, pull.number)
                });
                // Kept at once, not at the next refresh, so the agent's tools know it as soon as it's listed.
                queue.data(cx, "not kept", |database| database.cache_pull(&pull));
                queue.pulls.retain(|had| {
                    !(had.account == pull.account
                        && had.repo == pull.repo
                        && had.number == pull.number)
                });
                queue.pulls.push(pull);
                queue.accounts = database::accounts(cx);
                queue.rebuild(cx);
            })?;
            Ok(key)
        })
    }

    /// Fetches `pull` again, alone, and puts what the Forge says now in its place, or, once it's merged or closed,
    /// leaves it out of the lists as a full refresh would. Whether it's picked or in a repository you follow comes
    /// from the lists it was found in, so it's kept as it was. Says how it went.
    pub fn refresh_one(
        &mut self,
        pull: &Pull,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<String>> {
        let Some(account) = database::accounts(cx)
            .into_iter()
            .find(|account| account.id == pull.account)
        else {
            return Task::ready(Err(anyhow::anyhow!(
                t!("The Account this pull request came from is gone.").into_owned()
            )));
        };
        let (repo, number, picked, followed) =
            (pull.repo.clone(), pull.number, pull.picked, pull.followed);
        let name = format!("{repo}#{number}");
        let fetch =
            cx.background_spawn(async move { redpen_forges::fetch_pick(&account, &repo, number) });
        let account = pull.account;
        let repo = pull.repo.clone();
        cx.spawn(async move |this, cx| {
            let fetched = fetch.await?;
            this.update(cx, |queue, cx| {
                let at = queue.pulls.iter().position(|had| {
                    had.account == account && had.repo == repo && had.number == number
                });
                let said = match fetched {
                    Some(mut fresh) => {
                        fresh.picked = picked;
                        fresh.followed = followed;
                        queue.data(cx, "not kept", |database| database.cache_pull(&fresh));
                        match at {
                            Some(at) => queue.pulls[at] = fresh,
                            None => queue.pulls.push(fresh),
                        }
                        t!("Refreshed %{pull}.", pull = name)
                    }
                    None => {
                        if let Some(at) = at {
                            queue.pulls.remove(at);
                        }
                        t!("%{pull} is merged or closed.", pull = name)
                    }
                };
                queue.rebuild(cx);
                said.into_owned()
            })
        })
    }

    /// Puts back pull request `number` of `repo`, picked through `account`, so it's listed only if it concerns you.
    fn unpick(&mut self, account: i64, repo: &str, number: u64, cx: &mut Context<Self>) {
        self.data(cx, "not put back", |database| {
            database.unpick(account, repo, number)
        });
        self.set_picked(account, repo, number, false, cx);
    }

    /// Notes whether pull request `number` of `repo` is picked, here and where the agent's tools read it.
    fn set_picked(&mut self, account: i64, repo: &str, number: u64, picked: bool, cx: &App) {
        for pull in &mut self.pulls {
            if pull.account == account && pull.repo == repo && pull.number == number {
                pull.picked = picked;
                let pull = pull.clone();
                database::with_in(self.examples.as_ref(), cx, "not kept", |database| {
                    database.cache_pull(&pull)
                });
            }
        }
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
        let limited_to = self.limited_to(cx);
        let (pulls, left): (Vec<Pull>, Vec<Pull>) = self
            .pulls
            .iter()
            .cloned()
            .partition(|pull| !left_out(&excluded, &limited_to, pull, now));
        self.excluded = left
            .iter()
            .filter(|pull| redpen_core::excludes(&excluded, &pull.repo, now))
            .count();
        self.limited = left.len() - self.excluded;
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
        // Dismissing a picked pull request is being done with it: it's put back, not held.
        if item.place == redpen_core::pull::Place::Picked && until.is_none() {
            let pull = &item.pull;
            self.unpick(pull.account, &pull.repo, pull.number, cx);
            self.undo
                .push(Undo::Unpick(pull.account, pull.repo.clone(), pull.number));
            return self.rebuild(cx);
        }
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

    /// What `pull` changes, if it's been asked for since its last commit.
    /// The House note files `pull`'s repository has at its head commit, once they've come.
    pub fn house(&self, pull: &Pull) -> &[HouseNote] {
        self.house
            .get(&pull.key())
            .filter(|(head, _)| *head == pull.head)
            .and_then(|(_, notes)| notes.as_deref())
            .unwrap_or_default()
    }

    /// Asks for `pull`'s repository's House note files, unless they've been asked for at its head commit already. One
    /// that can't be read is logged, and shows none.
    pub fn want_house(&mut self, pull: &Pull, cx: &mut Context<Self>) {
        let key = pull.key();
        if self
            .house
            .get(&key)
            .is_some_and(|(head, _)| *head == pull.head)
        {
            return;
        }
        let head = pull.head.clone();
        if self.made_up() {
            self.house
                .insert(key, (head, Some(vec![sample::house(pull)])));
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
        self.house.insert(key.clone(), (head.clone(), None));
        let pull = pull.clone();
        let task = cx.background_spawn(async move { redpen_forges::house_notes(&account, &pull) });
        cx.spawn(async move |this, cx| {
            let notes = task.await.unwrap_or_else(|error| {
                tracing::warn!("House notes not read: {error:#}");
                vec![]
            });
            let _ = this.update(cx, |queue, cx| {
                queue.house.insert(key, (head, Some(notes)));
                cx.notify();
            });
        })
        .detach();
    }

    /// Proposes `note` as a file in `pull`'s repository, off the main thread, and says the pull request it opened.
    pub fn propose_house(
        &self,
        pull: &Pull,
        note: HouseNote,
        cx: &App,
    ) -> Task<anyhow::Result<String>> {
        if self.made_up() {
            return Task::ready(Ok(pull.url.clone()));
        }
        let Some(account) = self
            .accounts
            .iter()
            .find(|account| account.id == pull.account)
            .cloned()
        else {
            return Task::ready(Err(anyhow::anyhow!("its Account has been removed")));
        };
        let pull = pull.clone();
        cx.background_spawn(
            async move { redpen_forges::propose_house_note(&account, &pull, &note) },
        )
    }

    pub fn patch(&self, pull: &Pull) -> Option<&Patch> {
        self.patches
            .get(&pull.key())
            .filter(|(head, _)| *head == pull.head)
            .map(|(_, patch)| patch)
    }

    /// Asks the Forge what `pull` changes, unless it's been asked since its last commit. Not kept in the database:
    /// a diff can be large, and it's asked for only when it's looked at.
    pub fn want_patch(&mut self, pull: &Pull, cx: &mut Context<Self>) {
        if self.patch(pull).is_some() {
            return;
        }
        let key = pull.key();
        let head = pull.head.clone();
        if self.made_up() {
            let diff = sample::diff(pull);
            if self.notes(pull, cx).is_empty() {
                for note in sample::notes(pull, &diff) {
                    self.add_note(&note, cx);
                }
                let tour = sample::tour(&diff, &pull.head);
                self.data(cx, "tour not kept", |database| {
                    if database.tour(&pull.key(), &pull.head)?.is_none() {
                        let id = database.set_tour(&pull.key(), &tour)?;
                        // A question asked at the first stop, and its answer, as they'd be kept.
                        database.add_tour_said(
                            id,
                            0,
                            "you",
                            "Does dropping the pool wait for its tasks?",
                        )?;
                        // Long enough to run past a floating card's thread, which then scrolls.
                        database.add_tour_said(id, 0, "Claude Code", SAMPLE_ANSWER)?;
                    }
                    Ok(())
                });
            }
            let patch = Patch::Loaded(diff.into());
            self.patches.insert(key, (head, patch));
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
        self.patches
            .insert(key.clone(), (head.clone(), Patch::Loading));
        cx.notify();
        let pull = pull.clone();
        let task = cx.background_spawn(async move { redpen_forges::diff(&account, &pull) });
        cx.spawn(async move |this, cx| {
            let patch = match task.await {
                Ok(diff) => Patch::Loaded(diff.into()),
                Err(error) => Patch::Failed(format!("{error:#}")),
            };
            let _ = this.update(cx, |queue, cx| {
                queue.patches.insert(key, (head, patch));
                cx.notify();
            });
        })
        .detach();
    }

    /// `pull`'s checks as last asked at its head commit, if they have been.
    pub fn checks(&self, pull: &Pull) -> Option<&CheckList> {
        self.checks
            .get(&pull.key())
            .filter(|list| list.head == pull.head)
    }

    /// Asks the Forge for each check on `pull`'s head commit, unless it's being asked already. The made-up pull
    /// requests have made-up checks, matching what their rows say.
    pub fn want_checks(&mut self, pull: &Pull, cx: &mut Context<Self>) {
        let key = pull.key();
        if self.checks(pull).is_some_and(|list| list.asking) {
            return;
        }
        if self.made_up() {
            let list = CheckList {
                head: pull.head.clone(),
                got: Some(Ok(sample::checks(pull))),
                asking: false,
            };
            self.checks.insert(key, list);
            cx.notify();
            return;
        }
        let account = self
            .accounts
            .iter()
            .find(|account| account.id == pull.account)
            .cloned();
        let had = self.checks(pull).and_then(|list| list.got.clone());
        let Some(account) = account else {
            let list = CheckList {
                head: pull.head.clone(),
                got: Some(Err(t!("Its account isn't set up in Red Pen.").into_owned())),
                asking: false,
            };
            self.checks.insert(key, list);
            cx.notify();
            return;
        };
        let head = pull.head.clone();
        self.checks.insert(
            key.clone(),
            CheckList {
                head: head.clone(),
                got: had,
                asking: true,
            },
        );
        cx.notify();
        let pull = pull.clone();
        let task = cx.background_spawn(async move { redpen_forges::checks(&account, &pull) });
        cx.spawn(async move |this, cx| {
            let got = task.await.map_err(|error| format!("{error:#}"));
            let _ = this.update(cx, |queue, cx| {
                let list = CheckList {
                    head,
                    got: Some(got),
                    asking: false,
                };
                queue.checks.insert(key, list);
                cx.notify();
            });
        })
        .detach();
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
            Some(Undo::Unpick(account, repo, number)) => {
                self.data(cx, "not picked", |database| {
                    database.pick(account, &repo, number)
                });
                self.set_picked(account, &repo, number, true, cx);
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

    /// The repositories the lists are limited to: none for the examples, which are made up, or yours from Settings.
    fn limited_to(&self, cx: &App) -> Vec<String> {
        if self.is_examples() {
            vec![]
        } else {
            settings::current(cx).limited_to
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

/// Whether `pull` is kept out of the lists by `excluded` or `limited_to` at `now`. One you picked or follow is
/// yours to see, so a limit lets it through.
fn left_out(excluded: &[Excluded], limited_to: &[String], pull: &Pull, now: Timestamp) -> bool {
    redpen_core::leaves_out(
        excluded,
        limited_to,
        &pull.repo,
        pull.picked || pull.followed,
        now,
    )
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
    use redpen_core::house::HouseNote;
    use redpen_core::notes::{Ink, Lines, NewNote, Side, code_at, lines_of};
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

    /// Made-up checks that come to what `pull`'s row says: a build, its tests and a lint, the tests failing or
    /// still running when the row says so.
    pub fn checks(pull: &Pull) -> Vec<redpen_forges::Check> {
        let check = |name: &str, state: Checks, said: &str, output: &str| redpen_forges::Check {
            name: name.to_string(),
            state,
            said: said.to_string(),
            url: Some(format!("https://github.com/{}/actions", pull.repo)),
            output: output.to_string(),
            job: None,
        };
        let tests = match pull.checks {
            Checks::None => return vec![],
            Checks::Failing => check(
                "test",
                Checks::Failing,
                "failure",
                "2 tests failed: pool::tests::drops_wait_for_tasks, pool::tests::retries_stop",
            ),
            Checks::Pending => check("test", Checks::Pending, "in_progress", ""),
            Checks::Passing => check("test", Checks::Passing, "success", "212 passed"),
        };
        vec![
            tests,
            check("build", Checks::Passing, "success", ""),
            check("clippy", Checks::Passing, "success", "No warnings"),
        ]
    }

    /// A made-up diff: a change to some Rust, its manifest, and a new page of documentation that names the pull
    /// request. Made with `git diff`, so its counts are right, which the diff view holds a patch to.
    pub fn diff(pull: &Pull) -> String {
        include_str!("sample.diff").replace("TITLE", &pull.title)
    }

    /// A made-up House note file, on the workers [`diff`] makes.
    pub fn house(_pull: &Pull) -> HouseNote {
        HouseNote {
            file: "docs/house-notes/workers-run-on-the-tokio-runtime.md".to_string(),
            path: "src/pool.rs".to_string(),
            code: "let mut workers = JoinSet::new();".to_string(),
            by: "dee".to_string(),
            body: "Workers run on the tokio runtime, so a job must never block one. Anything that waits on a disk or \
                   a lock goes through `spawn_blocking`."
                .to_string(),
        }
    }

    /// Made-up notes on [`diff`]: a Finding of each kind, one with a suggested change, and a House note.
    pub fn notes(pull: &Pull, diff: &str) -> Vec<NewNote> {
        let lines = lines_of(diff, "src/pool.rs", Side::New);
        let note = |start: u32, ink: Ink, by: &str, body: &str| NewNote {
            repo: pull.repo.clone(),
            pull: (ink != Ink::House).then(|| pull.key()),
            head: pull.head.clone(),
            path: "src/pool.rs".to_string(),
            lines: Some(Lines {
                side: Side::New,
                start,
                end: start,
            }),
            code: code_at(&lines, start, start),
            ink,
            body: body.to_string(),
            by: by.to_string(),
            reply_to: None,
            suggestion: None,
            answers: None,
        };
        let mut suggesting = note(
            17,
            Ink::Consider,
            "Claude Code",
            "`size * 4` overflows for a huge pool; saturate it.",
        );
        suggesting.suggestion = Some(
            "        let (sender, receiver) = mpsc::channel(size.saturating_mul(4));".to_string(),
        );
        // A draft answer to ana's comment on line 17 (`conversation`'s), for you to post.
        let mut answering = note(
            17,
            Ink::Note,
            "Claude Code",
            "Four per worker was a guess from the benchmarks; it can come from the settings.",
        );
        answering.answers = Some(9001);
        vec![
            suggesting,
            answering,
            note(
                7,
                Ink::House,
                "Sam",
                "Every job takes a lease before it runs, so a crashed worker's jobs come back after 30 seconds. \
                 Don't run one without it.",
            ),
            note(
                20,
                Ink::Wrong,
                "Claude Code",
                "tokio's `mpsc::Receiver` can't be cloned, so this won't build. Share one receiver \
                 (`Arc<Mutex<Receiver>>`) or use `async_channel`.",
            ),
            note(
                28,
                Ink::Consider,
                "ana",
                "A lease that can't be had ends the worker here. Log it and take the next job instead?",
            ),
        ]
    }

    /// A made-up tour of [`diff`]: where to start, how behavior changes, and what to look out for.
    pub fn tour(diff: &str, head: &str) -> redpen_core::tours::NewTour {
        use redpen_core::tours::Stop;
        let stop = |chapter: Option<&str>,
                    path: &str,
                    code: &str,
                    title: &str,
                    body: &str,
                    watch_out: Option<&str>| {
            let shown = lines_of(diff, path, Side::New);
            Stop {
                chapter: chapter.map(str::to_string),
                path: path.to_string(),
                lines: redpen_core::notes::find(code, None, Side::New, &shown)
                    .filter(|_| !code.is_empty()),
                code: code.to_string(),
                title: title.to_string(),
                body: body.to_string(),
                watch_out: watch_out.map(str::to_string),
            }
        };
        redpen_core::tours::NewTour {
            title: "Moving the pool onto tokio".to_string(),
            summary: "Replaces the fixed OS-thread worker pool with tokio tasks managed by a `JoinSet` so idle or \
                      slow jobs stop pinning dedicated threads, and switches job dispatch to a bounded async channel."
                .to_string(),
            changes: vec![
                "Workers run as tokio tasks inside a `JoinSet` instead of `std::thread::JoinHandle`s.".to_string(),
                "Job dispatch moves from an unbounded `std::sync::mpsc` channel to a bounded `tokio::sync::mpsc` channel (4x worker count).".to_string(),
                "Leases now document a 30-second expiry instead of living until process exit.".to_string(),
            ],
            watch_out: vec![
                "No unit tests were updated for bounded backpressure or task cancellation on shutdown.".to_string(),
            ],
            skipped: None,
            diagram: Some(redpen_core::tours::Diagram {
                caption: Some("Worker pool flow".to_string()),
                nodes: vec![
                    redpen_core::tours::DiagramNode {
                        id: "callers".to_string(),
                        label: "Pool::submit".to_string(),
                        detail: Some("existing callers".to_string()),
                        kind: redpen_core::tours::NodeKind::Context,
                        stop: None,
                    },
                    redpen_core::tours::DiagramNode {
                        id: "channel".to_string(),
                        label: "Bounded mpsc".to_string(),
                        detail: Some("4x workers".to_string()),
                        kind: redpen_core::tours::NodeKind::Added,
                        stop: Some(2),
                    },
                    redpen_core::tours::DiagramNode {
                        id: "old".to_string(),
                        label: "OS thread pool".to_string(),
                        detail: Some("Vec<JoinHandle>".to_string()),
                        kind: redpen_core::tours::NodeKind::Removed,
                        stop: Some(1),
                    },
                    redpen_core::tours::DiagramNode {
                        id: "pool".to_string(),
                        label: "JoinSet workers".to_string(),
                        detail: Some("tokio tasks".to_string()),
                        kind: redpen_core::tours::NodeKind::Changed,
                        stop: Some(1),
                    },
                    redpen_core::tours::DiagramNode {
                        id: "lease".to_string(),
                        label: "Lease expiry".to_string(),
                        detail: Some("30s timeout".to_string()),
                        kind: redpen_core::tours::NodeKind::Changed,
                        stop: Some(4),
                    },
                ],
                edges: vec![
                    redpen_core::tours::DiagramEdge {
                        from: "callers".to_string(),
                        to: "channel".to_string(),
                        label: Some("awaits if full".to_string()),
                        dashed: false,
                    },
                    redpen_core::tours::DiagramEdge {
                        from: "channel".to_string(),
                        to: "pool".to_string(),
                        label: Some("dispatch".to_string()),
                        dashed: false,
                    },
                    redpen_core::tours::DiagramEdge {
                        from: "old".to_string(),
                        to: "pool".to_string(),
                        label: Some("replaced by".to_string()),
                        dashed: true,
                    },
                    redpen_core::tours::DiagramEdge {
                        from: "pool".to_string(),
                        to: "lease".to_string(),
                        label: None,
                        dashed: false,
                    },
                ],
            }),
            by: "Claude Code".to_string(),
            head: head.to_string(),
            stops: vec![
                stop(
                    Some("Core runtime switch"),
                    "src/pool.rs",
                    "workers: JoinSet<()>,",
                    "Workers move from OS threads to a JoinSet",
                    "A `JoinSet<()>` takes the place of `Vec<thread::JoinHandle<()>>`. Instead of tracking and joining \
                     threads manually on shutdown, the pool hands worker lifetimes to the tokio runtime.",
                    Some(
                        "Dropping a `JoinSet` aborts all running tasks immediately rather than draining in-flight jobs. \
                         Verify whether callers calling drop on `Pool` expect active jobs to finish cleanly.",
                    ),
                ),
                stop(
                    Some("Core runtime switch"),
                    "src/pool.rs",
                    "let (sender, receiver) = mpsc::channel(size * 4);",
                    "Bounded queue introduces backpressure",
                    "Previously `std::sync::mpsc::channel()` was unbounded. Switching to `size * 4` puts a cap on \
                     queued work and makes producers await when the pool is saturated.",
                    Some(
                        "Check callers of `Pool::submit`: if any hold a lock or run on a latency-sensitive path, \
                         waiting on a full channel (4 jobs per worker) could stall them.",
                    ),
                ),
                stop(
                    Some("Dependencies & docs"),
                    "Cargo.toml",
                    "tokio = { version = \"1\", features = [\"rt-multi-thread\", \"sync\", \"time\"] }",
                    "Tokio runtime features",
                    "Brings in only the multi-thread runtime, sync channels, and time features needed for worker tasks \
                     and lease expiry.",
                    None,
                ),
                stop(
                    Some("Dependencies & docs"),
                    "docs/pool.md",
                    "",
                    "Documented lease expiry",
                    "Adds a short overview explaining the tokio worker model and states that an expired lease is \
                     returned after 30 seconds.",
                    None,
                ),
            ],
        }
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
                body: "Why `size * 4`? A burst bigger than that blocks whoever's sending. Could it come from \
                       the settings?"
                    .to_string(),
                kind: CommentKind::Inline {
                    path: "src/pool.rs".to_string(),
                    line: Some(17),
                    code: "+        let (sender, receiver) = mpsc::channel(size * 4);".to_string(),
                    id: Some(9001),
                    reply_to: None,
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
            picked: false,
            labels: vec![],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
            merge: redpen_core::Merge::Unknown,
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
                picked: false,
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
                picked: false,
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

/// The agent's answer at the made-up tour's second stop: as long as a real one often is, so its thread has to scroll.
const SAMPLE_ANSWER: &str = "**No.** Dropping a `JoinSet` aborts its tasks without waiting for them, so a job \
that's half done when the pool goes away is cut off where it is.

If the pool should finish what it started, give it a `shutdown` that waits:

```rust
pub async fn shutdown(mut self) {
    drop(self.sender);
    while self.workers.join_next().await.is_some() {}
}
```

Dropping the sender first matters: each worker's `recv` then returns `None` once the queue is empty, so the loop \
ends instead of waiting for jobs that will never come.

Two things to check before relying on it:

- A job that blocks the thread, rather than awaiting, holds a worker until it returns, so `shutdown` waits on it.
- The leases taken by jobs that were aborted aren't given back until they run out, 30 seconds later.";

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
