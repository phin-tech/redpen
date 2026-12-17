//! Validate the Comment: a second agent, chosen with its model and effort, checks what a note or a review comment on a
//! pull request's diff says against the code (`redpen_mcp::validate`, in a copy of the data), and its verdict is kept
//! as a note under the comment, which stays in Red Pen unless you promote it. What it said is added to the pull
//! request's conversation too.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use redpen_core::database::Database;
use redpen_core::notes::{self, Ink, Lines, NewNote, Side};
use redpen_core::validate::{self, Claim};
use redpen_core::{Item, Lists, Settings};
use typecase_agent::Chosen;

use crate::agent_settings::{ChosenModel, agent_folder};
use crate::settings::{AgentChoice, kind};
use crate::{Core, FfiError};

/// Set as the app quits, so no validator still running writes a note after.
static STOPPING: AtomicBool = AtomicBool::new(false);

/// One thing said in a review comment's thread on the Forge.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CommentSaid {
    pub by: String,
    pub body: String,
}

/// What's being validated: a note of Red Pen's and its replies, or the Forge's review comments on a line.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ValidateWhat {
    Note {
        id: i64,
    },
    Comment {
        path: String,
        line: u32,
        old_side: bool,
        said: Vec<CommentSaid>,
    },
}

/// How a validation came out, for the app to say.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Validated {
    /// Confirmed, Doubtful or Wrong; none if the answer didn't start with one.
    pub verdict: Option<String>,
    /// Who validated: `claude · opus · high`.
    pub by: String,
    /// Where the comment is: `src/pool.rs:11-14`.
    pub at: String,
}

fn at(path: &str, lines: Option<Lines>) -> String {
    match lines {
        Some(lines) if lines.start == lines.end => format!("{path}:{}", lines.start),
        Some(lines) => format!("{path}:{}-{}", lines.start, lines.end),
        None => path.to_string(),
    }
}

impl Core {
    /// The pull request `key` names, as the lists have it.
    pub(crate) fn item(&self, key: &str) -> Result<Item, FfiError> {
        let database = self.database();
        let lists = Lists::make_seen(
            database.cached_pulls()?,
            &database.holds()?,
            &database.seen()?,
            &database.marks()?,
            jiff::Timestamp::now(),
        );
        lists
            .rows()
            .find(|item| item.pull.key() == key)
            .cloned()
            .ok_or_else(|| FfiError::Other(format!("Red Pen isn't tracking {key}.")))
    }

    /// What the validator is given, and the note its verdict is kept as, with no words yet: a reply to a note, or a
    /// note of yours on a review comment's lines.
    fn claim(
        &self,
        item: &Item,
        patch: &str,
        what: &ValidateWhat,
    ) -> Result<(Claim, NewNote), FfiError> {
        let pull = &item.pull;
        let mut verdict = NewNote {
            repo: pull.repo.clone(),
            pull: Some(pull.key()),
            head: pull.head.clone(),
            path: String::new(),
            lines: None,
            code: String::new(),
            ink: Ink::Note,
            body: String::new(),
            by: String::new(),
            reply_to: None,
            suggestion: None,
            answers: None,
        };
        match what {
            ValidateWhat::Note { id } => {
                let database = self.database();
                let root = database
                    .note(*id)?
                    .ok_or_else(|| FfiError::Other("That note is gone.".into()))?;
                // A reply is validated as the whole thread it's in.
                let root = match root.reply_to {
                    Some(parent) => database.note(parent)?.unwrap_or(root),
                    None => root,
                };
                let said = database
                    .notes(&pull.key(), &pull.repo)?
                    .into_iter()
                    .filter(|note| note.id == root.id || note.reply_to == Some(root.id))
                    .map(|note| (note.by, note.body))
                    .collect();
                verdict.reply_to = Some(root.id);
                Ok((
                    Claim {
                        at: at(&root.path, root.lines),
                        code: root.code.clone(),
                        said,
                    },
                    verdict,
                ))
            }
            ValidateWhat::Comment {
                path,
                line,
                old_side,
                said,
            } => {
                let side = if *old_side { Side::Old } else { Side::New };
                let lines = Lines {
                    side,
                    start: *line,
                    end: *line,
                };
                let code = notes::code_at(&notes::lines_of(patch, path, side), *line, *line);
                verdict.path = path.clone();
                verdict.lines = Some(lines);
                verdict.code = code.clone();
                Ok((
                    Claim {
                        at: at(path, Some(lines)),
                        code,
                        said: said
                            .iter()
                            .map(|one| (one.by.clone(), one.body.clone()))
                            .collect(),
                    },
                    verdict,
                ))
            }
        }
    }

    /// Keeps `answer` as the verdict note under what was validated, by `by`, and says how it came out.
    fn keep(
        &self,
        verdict: &mut NewNote,
        claim: &Claim,
        answer: &str,
        by: &str,
    ) -> Result<Validated, FfiError> {
        verdict.body = validate::reply(answer);
        verdict.by = by.to_string();
        self.database().add_note(verdict)?;
        Ok(Validated {
            verdict: validate::verdict(answer).map(|verdict| verdict.word().to_string()),
            by: by.to_string(),
            at: claim.at.clone(),
        })
    }
}

#[uniffi::export]
impl Core {
    /// Where the comment `what` on the pull request `key` is, as the dialog names it: `src/pool.rs:11-14`.
    pub fn validation_place(
        &self,
        key: String,
        patch: String,
        what: ValidateWhat,
    ) -> Result<String, FfiError> {
        let item = self.item(&key)?;
        Ok(self.claim(&item, &patch, &what)?.0.at)
    }

    /// Who'd validate with `agent` and `chosen`, as the verdict note says it.
    pub fn validator_name(&self, agent: AgentChoice, chosen: ChosenModel) -> String {
        validate::by(kind(agent), &Chosen::new(chosen.model, chosen.effort))
    }

    /// Asks `agent` whether the comment `what` on the pull request `key` is right, in a copy of the data, and keeps
    /// its verdict as a note under it. It runs a real agent, and reads the pull request's Repository Copy, fetching it
    /// if it must, so it takes minutes; the app calls it off the main thread. `binary` is Red Pen's, which serves the
    /// agent its tools.
    pub fn validate_comment(
        &self,
        key: String,
        patch: String,
        what: ValidateWhat,
        agent: AgentChoice,
        chosen: ChosenModel,
        binary: String,
    ) -> Result<Validated, FfiError> {
        let item = self.item(&key)?;
        let (claim, mut verdict) = self.claim(&item, &patch, &what)?;
        let agent = kind(agent);
        let chosen = Chosen::new(chosen.model, chosen.effort);
        let by = validate::by(agent, &chosen);
        let reviewer = redpen_mcp::Reviewer {
            settings: Settings::load(&self.settings_file()),
            binary: binary.into(),
            folder: agent_folder()?,
            conversations: Some(self.folder.join("conversations")),
            stop: Arc::new(AtomicBool::new(STOPPING.load(Ordering::Relaxed))),
        };
        // Its own connection, so the app's isn't held for the minutes this takes.
        let database = Database::open(&self.folder.join("data.sqlite"))?;
        let answer = redpen_mcp::validate(&database, &reviewer, &item, &claim, (agent, chosen))
            .map_err(FfiError::Other)?;
        if STOPPING.load(Ordering::Relaxed) {
            return Err(FfiError::Other("Red Pen is quitting.".into()));
        }
        self.keep(&mut verdict, &claim, &answer, &by)
    }

    /// Keeps `answer`, as a validator by `by` gave it, as the verdict note under the comment `what`. The driver's
    /// stand-in validator answers through this, as a real one's answer is kept.
    pub fn keep_validation(
        &self,
        key: String,
        patch: String,
        what: ValidateWhat,
        answer: String,
        by: String,
    ) -> Result<Validated, FfiError> {
        let item = self.item(&key)?;
        let (claim, mut verdict) = self.claim(&item, &patch, &what)?;
        self.keep(&mut verdict, &claim, &answer, &by)
    }
}

/// Stops every validator from keeping a note, as the app quits.
#[uniffi::export]
pub fn stop_validators() {
    STOPPING.store(true, Ordering::Relaxed);
}

#[cfg(test)]
pub(crate) mod tests {
    use jiff::Timestamp;
    use redpen_core::pull::{Forge, TokenSource};
    use redpen_core::{Checks, Pull, Reviewer};

    use super::*;

    pub(crate) const PATCH: &str = "diff --git a/src/pool.rs b/src/pool.rs\n--- a/src/pool.rs\n+++ b/src/pool.rs\n\
                         @@ -1,2 +1,3 @@\n fn a() {}\n+let busy = true;\n fn b() {}\n";

    /// A Core tracking one pull request, `acme/api#7`, at head `abc`, and its key.
    pub(crate) fn tracking() -> (Core, String) {
        // A folder of its own, since a test may write its settings file while others run.
        static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let folder = std::env::temp_dir().join(format!(
            "redpen-ffi-tracking-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let core = Core::over(Database::in_memory().unwrap(), folder);
        let at: Timestamp = "2026-11-04T09:00:00Z".parse().unwrap();
        let pull = Pull {
            account: 1,
            viewer: "me".into(),
            repo: "acme/api".into(),
            number: 7,
            title: "Pools".into(),
            body: String::new(),
            branch: "pools".into(),
            base: "main".into(),
            url: "https://github.com/acme/api/pull/7".into(),
            author: "ana".into(),
            draft: false,
            opened: at,
            activity: at,
            head: "abc".into(),
            last_commit_at: Some(at),
            last_reply: None,
            requested: vec![Reviewer::User("me".into())],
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
        };
        let key = pull.key();
        {
            let database = core.database();
            database
                .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
                .unwrap();
            database.cache_pulls(1, &[pull]).unwrap();
        }
        (core, key)
    }

    #[test]
    fn a_verdict_on_a_note_is_kept_as_a_reply_on_its_lines() {
        let (core, key) = tracking();
        let id = core
            .add_note(
                key.clone(),
                "acme/api".into(),
                "abc".into(),
                "src/pool.rs".into(),
                2,
                false,
                "let busy = true;".into(),
                "This should be an enum.".into(),
            )
            .unwrap();
        let what = ValidateWhat::Note { id };
        assert_eq!(
            core.validation_place(key.clone(), PATCH.into(), what.clone())
                .unwrap(),
            "src/pool.rs:2"
        );
        let validated = core
            .keep_validation(
                key.clone(),
                PATCH.into(),
                what,
                "Confirmed. It's read as a flag in two places.".into(),
                "claude · opus".into(),
            )
            .unwrap();
        assert_eq!(validated.verdict.as_deref(), Some("Confirmed"));
        assert_eq!(validated.at, "src/pool.rs:2");
        let notes = core
            .load_notes(key, "acme/api".into(), PATCH.into())
            .unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[1].line, 2);
        assert_eq!(notes[1].by, "claude · opus");
        assert!(
            notes[1].body.starts_with("**Confirmed**"),
            "{}",
            notes[1].body
        );
    }

    #[test]
    fn a_verdict_on_a_review_comment_is_a_note_on_its_line() {
        let (core, key) = tracking();
        let what = ValidateWhat::Comment {
            path: "src/pool.rs".into(),
            line: 2,
            old_side: false,
            said: vec![CommentSaid {
                by: "ana".into(),
                body: "Racy.".into(),
            }],
        };
        let validated = core
            .keep_validation(
                key.clone(),
                PATCH.into(),
                what,
                "I can't tell.".into(),
                "pi".into(),
            )
            .unwrap();
        assert_eq!(validated.verdict, None);
        let notes = core
            .load_notes(key, "acme/api".into(), PATCH.into())
            .unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].line, 2);
        assert!(notes[0].body.contains("I can't tell."));
    }

    #[test]
    fn a_pull_request_red_pen_isnt_tracking_cant_be_validated() {
        let core = Core::in_memory();
        let what = ValidateWhat::Note { id: 1 };
        assert!(
            core.validation_place("acme/api#9".into(), String::new(), what)
                .is_err()
        );
    }

    #[test]
    fn the_validator_is_named_by_its_agent_model_and_effort() {
        let core = Core::in_memory();
        let chosen = ChosenModel {
            model: Some("opus".into()),
            effort: Some("high".into()),
        };
        assert_eq!(
            core.validator_name(AgentChoice::Claude, chosen),
            "claude · opus · high"
        );
        assert_eq!(
            core.validator_name(AgentChoice::Pi, ChosenModel::default()),
            "pi"
        );
    }
}
