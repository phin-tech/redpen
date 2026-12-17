//! Review It with Specialists: `redpen review <pull> --specialists all` run from the app, on a thread of its own.
//! Several agents each look for one kind of problem in a copy of the data, a collector checks what they found and
//! keeps the notes, which the open changes read as they arrive, and what they came to is kept in the pull request's
//! conversation. The app runs one at a time; stopping it, or quitting, stops each agent and starts no more.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use redpen_core::Settings;
use redpen_core::database::Database;

use crate::agent_settings::agent_folder;
use crate::{Core, FfiError};

/// Hears how a review by specialists goes, on its thread.
#[uniffi::export(with_foreign)]
pub trait SpecialistsListener: Send + Sync {
    /// What it's doing now: `Asking about acme/api#7: Pools`.
    fn doing(&self, what: String);
    /// It's over: what to say, and whether it worked.
    fn finished(&self, said: String, worked: bool);
}

/// A review by specialists, running. Dropping it stops it.
#[derive(uniffi::Object)]
pub struct SpecialistsRun {
    stop: Arc<AtomicBool>,
}

#[uniffi::export]
impl SpecialistsRun {
    /// Stops each agent running, and starts no more. What they found so far isn't kept.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for SpecialistsRun {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The first line saying why a review failed, from what `redpen review` said; the rest is in the conversation.
fn why(said: &str) -> String {
    let said = said
        .split_once("It couldn't be reviewed: ")
        .map_or(said, |(_, why)| why);
    said.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap_or(said)
        .to_string()
}

/// What to say once a review of `topic` is over, and whether it worked.
fn summary(topic: &str, stopped: bool, answer: Result<(String, i32), String>) -> (String, bool) {
    match answer {
        _ if stopped => (
            format!("The specialists’ review of {topic} was stopped."),
            false,
        ),
        Ok((_, 0)) => (
            format!(
                "The specialists have reviewed {topic}: their notes are on the diff, and what they said is in its \
                 conversation."
            ),
            true,
        ),
        Ok((said, _)) | Err(said) => (
            format!("The specialists couldn’t review {topic}: {}", why(&said)),
            false,
        ),
    }
}

#[uniffi::export]
impl Core {
    /// Starts the specialists on the pull request `key`, telling `listener` how it goes, or says why they can't
    /// start. `binary` is Red Pen's, which serves each agent its tools. It runs real agents.
    pub fn start_specialists(
        &self,
        key: String,
        binary: String,
        listener: Arc<dyn SpecialistsListener>,
    ) -> Result<Arc<SpecialistsRun>, FfiError> {
        let settings = Settings::load(&self.settings_file());
        // Checked here, so a mistake in the settings file is said at once rather than when the thread gives up.
        if let Err(wrong) = redpen_core::specialists::plan(&settings) {
            return Err(FfiError::Other(format!(
                "The specialists in the settings file need fixing: {} Settings › Agent shows everything that’s wrong.",
                wrong.first().cloned().unwrap_or_default()
            )));
        }
        let item = self.item(&key)?;
        let topic = format!("{}#{}", item.pull.repo, item.pull.number);
        let stop = Arc::new(AtomicBool::new(false));
        let reviewer = redpen_mcp::Reviewer {
            settings,
            binary: binary.into(),
            folder: agent_folder()?,
            conversations: Some(self.folder.join("conversations")),
            stop: stop.clone(),
        };
        let data = self.folder.join("data.sqlite");
        let words = ["review", topic.as_str(), "--specialists", "all"].map(str::to_string);
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name("specialists".into())
            .spawn(move || {
                // Its own connection, so the app's isn't held for the minutes this takes.
                let answer = Database::open(&data)
                    .map_err(|error| error.to_string())
                    .and_then(|database| {
                        redpen_mcp::review_command(&database, &reviewer, &words, |doing| {
                            listener.doing(doing.to_string());
                        })
                    });
                let (said, worked) = summary(&topic, stopped.load(Ordering::Relaxed), answer);
                listener.finished(said, worked);
            })
            .map_err(|error| FfiError::Other(error.to_string()))?;
        Ok(Arc::new(SpecialistsRun { stop }))
    }

    /// The pull request `key` as the specialists' review names it: `acme/api#7`.
    pub fn specialists_topic(&self, key: String) -> Result<String, FfiError> {
        let item = self.item(&key)?;
        Ok(format!("{}#{}", item.pull.repo, item.pull.number))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::tests::tracking;

    #[test]
    fn a_review_that_worked_says_where_the_notes_are() {
        let (said, worked) = summary("acme/api#1", false, Ok(("## …".into(), 0)));
        assert!(worked);
        assert!(said.contains("notes are on the diff"), "{said}");
    }

    #[test]
    fn a_failed_review_is_told_by_its_first_line_of_why() {
        let said = "## acme/api#1: Pools\n\nIt couldn't be reviewed: No specialist could answer.\n\n### tests\n\n…";
        assert_eq!(why(said), "No specialist could answer.");
        let (said, worked) = summary("acme/api#1", false, Ok((said.into(), 1)));
        assert!(!worked);
        assert!(said.ends_with("No specialist could answer."), "{said}");
        let (said, _) = summary(
            "acme/api#1",
            false,
            Err("Red Pen isn't tracking acme/api#1.".into()),
        );
        assert!(
            said.ends_with("Red Pen isn't tracking acme/api#1."),
            "{said}"
        );
    }

    #[test]
    fn a_stopped_review_says_it_was_stopped_whatever_it_answered() {
        let (said, worked) = summary("acme/api#1", true, Ok((String::new(), 0)));
        assert!(!worked);
        assert!(said.contains("stopped"));
    }

    #[test]
    fn specialists_name_the_pull_request_as_redpen_review_does_and_refuse_one_not_tracked() {
        let (core, key) = tracking();
        assert_eq!(core.specialists_topic(key).unwrap(), "acme/api#7");
        assert!(core.specialists_topic("acme/api#9".into()).is_err());
    }

    #[test]
    fn specialists_refuse_to_start_while_the_settings_file_has_them_wrong() {
        let (core, key) = tracking();
        std::fs::write(core.settings_file(), "[specialists]\nat_once = 0\n").unwrap();
        struct Deaf;
        impl SpecialistsListener for Deaf {
            fn doing(&self, _: String) {}
            fn finished(&self, _: String, _: bool) {}
        }
        let refused = core.start_specialists(key, "/nonexistent".into(), Arc::new(Deaf));
        let Err(FfiError::Other(why)) = refused else {
            panic!("it started")
        };
        assert!(why.contains("at_once"), "{why}");
    }
}
