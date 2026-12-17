//! Made-up pull requests to try Red Pen on, kept in a database of their own in memory, so nothing done to them is
//! kept: Welcome's tour and Help › How To run over them. Ported from the GPUI app's `queue::sample` (its `queue.rs`,
//! private to that crate) and its `sample.diff`.
//!
//! Their Account is on a host that doesn't exist (`examples.invalid`) with no token, and every call that would ask
//! a Forge answers from here or refuses first ([`Core::refuse_made_up`]), so nothing reaches a Forge.

use std::path::PathBuf;
use std::sync::Arc;

use jiff::{Timestamp, ToSpan as _};
use redpen_core::database::Database;
use redpen_core::notes::{Ink, Lines, NewNote, Side, code_at, lines_of};
use redpen_core::tours::{Diagram, DiagramEdge, DiagramNode, NewTour, NodeKind, Stop};
use redpen_core::{
    Checks, Comment, CommentKind, Forge, Label, Merge, Pull, Review, Reviewer, TokenSource, Verdict,
};

use crate::conversation::{Said, said};
use crate::{CheckRow, CheckState, Core, FfiError};

/// The made-up Account's host, which no one can reach.
pub(crate) const HOST: &str = "examples.invalid";

#[uniffi::export]
impl Core {
    /// Made-up pull requests in a database in memory, with their notes, tours and conversations, over `folder` for
    /// the settings file and conversations with the agent, which should be a scratch folder of its own.
    #[uniffi::constructor]
    pub fn examples(folder: String) -> Result<Arc<Self>, FfiError> {
        let database = Database::in_memory()?;
        let account = database.add_account(Forge::GitHub, HOST, "me", TokenSource::Keychain)?;
        let pulls: Vec<Pull> = pulls()
            .into_iter()
            .map(|pull| Pull { account, ..pull })
            .collect();
        // As you last looked at some of them, so what's happened since shows as new.
        for earlier in as_you_saw_them(&pulls) {
            database.look(&earlier)?;
        }
        database.cache_pulls(account, &pulls)?;
        database.note_unseen(&pulls[1..2], false)?;
        database.note_unseen(&pulls, true)?;
        let mut housed = std::collections::HashSet::new();
        for pull in &pulls {
            let diff = diff(pull);
            // A House note is the repository's, so it's kept once for each.
            let first = housed.insert(pull.repo.clone());
            for note in notes(pull, &diff) {
                if note.ink != Ink::House || first {
                    database.add_note(&note)?;
                }
            }
            let id = database.set_tour(&pull.key(), &tour(&diff, &pull.head))?;
            database.add_tour_said(id, 0, "you", "Does dropping the pool wait for its tasks?")?;
            database.add_tour_said(id, 0, "Claude Code", ANSWER)?;
            database.cache_conversation(&pull.key(), pull.activity, &conversation(pull))?;
        }
        if let Some(waiting) = pulls.iter().find(|pull| pull.number == 4790) {
            database.mark(&waiting.key(), "waiting-for-author")?;
        }
        let mut core = Self::over(database, PathBuf::from(folder));
        core.made_up = true;
        Ok(Arc::new(core))
    }

    /// Whether these are the made-up pull requests.
    pub fn is_made_up(&self) -> bool {
        self.made_up
    }
}

impl Core {
    /// Refuses a call that would reach a Forge, for the made-up pull requests, before anything is asked.
    pub(crate) fn refuse_made_up(&self) -> Result<(), FfiError> {
        if self.made_up {
            return Err(FfiError::Other(
                "These pull requests are made up, so there's no Forge to ask: nothing here is sent or kept.".into(),
            ));
        }
        Ok(())
    }

    /// The made-up pull request `key` names, for the calls that answer from here.
    pub(crate) fn made_up_pull(&self, key: &str) -> Option<Pull> {
        if !self.made_up {
            return None;
        }
        self.database()
            .cached_pulls()
            .ok()?
            .into_iter()
            .find(|pull| pull.key() == key)
    }

    /// A made-up pull request's changes, conversation and checks, in place of its Forge's.
    pub(crate) fn made_up_diff(&self, key: &str) -> Option<String> {
        self.made_up_pull(key).map(|pull| diff(&pull))
    }

    pub(crate) fn made_up_conversation(&self, key: &str) -> Option<Vec<Said>> {
        self.made_up_pull(key).map(|pull| said(conversation(&pull)))
    }

    pub(crate) fn made_up_checks(&self, key: &str) -> Option<Vec<CheckRow>> {
        self.made_up_pull(key).map(|pull| checks(&pull))
    }
}

/// Some of the pull requests as you last looked at them, before what's happened since.
fn as_you_saw_them(now: &[Pull]) -> Vec<Pull> {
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

/// Made-up checks that come to what the row says: a build, its tests and a lint.
fn checks(pull: &Pull) -> Vec<CheckRow> {
    let check = |name: &str, state: CheckState, said: &str, output: &str| CheckRow {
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
            CheckState::Failing,
            "failure",
            "2 tests failed: pool::tests::drops_wait_for_tasks, pool::tests::retries_stop",
        ),
        Checks::Pending => check("test", CheckState::Pending, "in_progress", ""),
        Checks::Passing => check("test", CheckState::Passing, "success", "212 passed"),
    };
    vec![
        tests,
        check("build", CheckState::Passing, "success", ""),
        check("clippy", CheckState::Passing, "success", "No warnings"),
    ]
}

/// A made-up diff: some Rust, its manifest, and a page of documentation naming the pull request.
fn diff(pull: &Pull) -> String {
    include_str!("../fixtures/examples.diff").replace("TITLE", &pull.title)
}

/// Made-up notes on [`diff`]: a Finding of each kind, one with a suggested change, and a House note.
fn notes(pull: &Pull, diff: &str) -> Vec<NewNote> {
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
    suggesting.suggestion =
        Some("        let (sender, receiver) = mpsc::channel(size.saturating_mul(4));".to_string());
    vec![
        suggesting,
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

/// A made-up tour of [`diff`]: where to start, how behaviour changes, and what to look out for.
fn tour(diff: &str, head: &str) -> NewTour {
    let stop =
        |chapter: &str, path: &str, code: &str, title: &str, body: &str, watch: Option<&str>| {
            let shown = lines_of(diff, path, Side::New);
            Stop {
                chapter: Some(chapter.to_string()),
                path: path.to_string(),
                lines: redpen_core::notes::find(code, None, Side::New, &shown)
                    .filter(|_| !code.is_empty()),
                code: code.to_string(),
                title: title.to_string(),
                body: body.to_string(),
                watch_out: watch.map(str::to_string),
            }
        };
    let node =
        |id: &str, label: &str, detail: &str, kind: NodeKind, stop: Option<usize>| DiagramNode {
            id: id.to_string(),
            label: label.to_string(),
            detail: Some(detail.to_string()),
            kind,
            stop,
        };
    let edge = |from: &str, to: &str, label: Option<&str>, dashed: bool| DiagramEdge {
        from: from.to_string(),
        to: to.to_string(),
        label: label.map(str::to_string),
        dashed,
    };
    NewTour {
        title: "Moving the pool onto tokio".to_string(),
        summary: "Replaces the fixed OS-thread worker pool with tokio tasks managed by a `JoinSet` so idle or slow \
                  jobs stop pinning dedicated threads, and switches job dispatch to a bounded async channel."
            .to_string(),
        changes: vec![
            "Workers run as tokio tasks inside a `JoinSet` instead of `std::thread::JoinHandle`s.".to_string(),
            "Job dispatch moves from an unbounded `std::sync::mpsc` channel to a bounded `tokio::sync::mpsc` \
             channel (4x worker count)."
                .to_string(),
            "Leases now document a 30-second expiry instead of living until process exit.".to_string(),
        ],
        watch_out: vec![
            "No unit tests were updated for bounded backpressure or task cancellation on shutdown.".to_string(),
        ],
        skipped: None,
        diagram: Some(Diagram {
            caption: Some("Worker pool flow".to_string()),
            nodes: vec![
                node("callers", "Pool::submit", "existing callers", NodeKind::Context, None),
                node("channel", "Bounded mpsc", "4x workers", NodeKind::Added, Some(2)),
                node("old", "OS thread pool", "Vec<JoinHandle>", NodeKind::Removed, Some(1)),
                node("pool", "JoinSet workers", "tokio tasks", NodeKind::Changed, Some(1)),
                node("lease", "Lease expiry", "30s timeout", NodeKind::Changed, Some(4)),
            ],
            edges: vec![
                edge("callers", "channel", Some("awaits if full"), false),
                edge("channel", "pool", Some("dispatch"), false),
                edge("old", "pool", Some("replaced by"), true),
                edge("pool", "lease", None, false),
            ],
        }),
        by: "Claude Code".to_string(),
        head: head.to_string(),
        stops: vec![
            stop(
                "Core runtime switch",
                "src/pool.rs",
                "workers: JoinSet<()>,",
                "Workers move from OS threads to a JoinSet",
                "A `JoinSet<()>` takes the place of `Vec<thread::JoinHandle<()>>`. Instead of tracking and joining \
                 threads manually on shutdown, the pool hands worker lifetimes to the tokio runtime.",
                Some(
                    "Dropping a `JoinSet` aborts all running tasks immediately rather than draining in-flight \
                     jobs. Verify whether callers calling drop on `Pool` expect active jobs to finish cleanly.",
                ),
            ),
            stop(
                "Core runtime switch",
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
                "Dependencies & docs",
                "Cargo.toml",
                "tokio = { version = \"1\", features = [\"rt-multi-thread\", \"sync\", \"time\"] }",
                "Tokio runtime features",
                "Brings in only the multi-thread runtime, sync channels, and time features needed for worker tasks \
                 and lease expiry.",
                None,
            ),
            stop(
                "Dependencies & docs",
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
fn conversation(pull: &Pull) -> Vec<Comment> {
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
            body: "Why `size * 4`? A burst bigger than that blocks whoever's sending. Could it come from the \
                   settings?"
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
            "## Why\n\n{title}, because the old way kept paging someone at 3am.\n\n## What\n\n- The change itself\n- \
             A test that fails without it\n- `docs/` updated\n\n```rust\nlet lease = \
             queue.lease(Duration::from_secs(30))?;\n```\n\n- [x] Ran it against staging\n- [ ] Load test"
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
        merge: Merge::Unknown,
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

fn pulls() -> Vec<Pull> {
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

/// The agent's answer at the made-up tour's first stop: as long as a real one often is, so its thread scrolls.
const ANSWER: &str = "**No.** Dropping a `JoinSet` aborts its tasks without waiting for them, so a job that's half \
done when the pool goes away is cut off where it is.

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
    use super::*;
    use crate::{ForgeAction, Progress};

    fn examples() -> Arc<Core> {
        Core::examples(
            std::env::temp_dir()
                .join("redpen-ffi-examples")
                .display()
                .to_string(),
        )
        .unwrap()
    }

    #[test]
    fn the_examples_list_made_up_pull_requests_under_an_account_no_one_can_reach() {
        let core = examples();
        assert!(core.is_made_up());
        let rows: usize = core
            .load_queue()
            .unwrap()
            .iter()
            .map(|section| section.pulls.len())
            .sum();
        assert_eq!(rows, 11);
        let accounts = core.database().accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].host, HOST);
    }

    #[test]
    fn a_made_up_pull_request_has_its_changes_notes_tour_conversation_and_checks_from_here() {
        let core = examples();
        let key = core.database().cached_pulls().unwrap()[2].key();
        let patch = core.pull_diff(key.clone()).unwrap();
        assert!(patch.contains("JoinSet"));
        let repo = core.made_up_pull(&key).unwrap().repo;
        assert_eq!(
            core.load_notes(key.clone(), repo, patch.clone())
                .unwrap()
                .len(),
            4
        );
        assert!(
            core.load_tour(key.clone(), "b".into(), patch)
                .unwrap()
                .is_some()
        );
        assert_eq!(core.fetch_conversation(key.clone()).unwrap().len(), 4);
        assert_eq!(core.fetch_checks(key).unwrap().len(), 3);
    }

    #[test]
    fn nothing_made_up_reaches_a_forge() {
        struct Deaf;
        impl Progress for Deaf {
            fn said(&self, _: String) {}
        }
        let core = examples();
        let key = core.database().cached_pulls().unwrap()[0].key();
        assert!(core.refresh(Arc::new(Deaf)).is_err());
        assert!(core.act(key.clone(), ForgeAction::Reopen).is_err());
        assert!(core.refresh_pull(key).is_err());
    }

    #[test]
    fn the_real_data_answers_nothing_from_the_examples() {
        let core = Core::in_memory();
        assert!(!core.is_made_up());
        assert!(core.made_up_diff("1:acme/api#377").is_none());
        assert!(core.refuse_made_up().is_ok());
    }
}
