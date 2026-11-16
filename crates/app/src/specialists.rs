//! Review It with Specialists (`ask.specialists`): `redpen review --specialists all` run from the app, on a thread of
//! its own, about the selected pull request. Several agents each look for one kind of problem in a copy of the data,
//! a collector checks what they found and posts the notes, which the open changes read as they arrive, and what they
//! came to is kept in the pull request's conversation. One runs at a time, since each is several agents.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use gpui_kit::App;
use redpen_core::Item;
use redpen_core::database::Database;
use rust_i18n::t;

use crate::{agent, settings};

/// A review by specialists, running.
pub struct Running {
    /// The pull request, as `owner/repo#12`.
    pub topic: String,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<(String, i32), String>>,
}

impl Running {
    /// Starts the specialists on `item`, or says why they can't be.
    pub fn start(item: &Item, cx: &App) -> Result<Self, String> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| t!("There's no home folder for the agents to work in.").into_owned())?;
        let data = settings::file("data.sqlite")
            .ok_or_else(|| t!("There's no data for the specialists to read.").into_owned())?;
        let binary = std::env::current_exe().map_err(|error| error.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let reviewer = redpen_mcp::Reviewer {
            settings: settings::current(cx),
            binary,
            folder: agent::folder(&home),
            conversations: settings::file("conversations"),
            stop: stop.clone(),
        };
        let topic = format!("{}#{}", item.pull.repo, item.pull.number);
        let words = ["review", topic.as_str(), "--specialists", "all"].map(str::to_string);
        let (send, done) = mpsc::channel();
        std::thread::Builder::new()
            .name("specialists".into())
            .spawn(move || {
                // Its own connection, since the app's isn't shared between threads.
                let answer = Database::open(&data)
                    .map_err(|error| error.to_string())
                    .and_then(|database| {
                        redpen_mcp::review_command(&database, &reviewer, &words, |doing| {
                            tracing::info!("specialists: {doing}");
                        })
                    });
                let _ = send.send(answer);
            })
            .map_err(|error| error.to_string())?;
        Ok(Self { topic, stop, done })
    }

    /// Stops each agent running, and starts no more. What it found so far isn't posted.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// What to say once the review is over, or none while it's still running.
    pub fn finished(&self) -> Option<String> {
        let answer = match self.done.try_recv() {
            Ok(answer) => answer,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(t!("it stopped unexpectedly").into_owned())
            }
        };
        let pull = &self.topic;
        Some(match answer {
            _ if self.stopping() => t!("The specialists' review of %{pull} was stopped.", pull = pull).into_owned(),
            Ok((_, 0)) => t!(
                "The specialists have reviewed %{pull}: their notes are on the diff, and what they said is kept in \
                 its conversation.",
                pull = pull
            )
            .into_owned(),
            Ok((said, _)) => t!(
                "The specialists couldn't review %{pull}: %{why}",
                pull = pull,
                why = why(&said)
            )
            .into_owned(),
            Err(said) => t!(
                "The specialists couldn't review %{pull}: %{why}",
                pull = pull,
                why = why(&said)
            )
            .into_owned(),
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The first line saying why a review failed, from what `redpen review` said, for the footer; the rest is in the
/// conversation.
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

#[cfg(test)]
mod tests {
    use super::why;

    #[test]
    fn a_failed_review_is_told_by_its_first_line_of_why() {
        let said = "## acme/api#1: Pools\n\nIt couldn't be reviewed: No specialist could answer.\n\n### tests\n\n…";
        assert_eq!(why(said), "No specialist could answer.");
        assert_eq!(
            why("Red Pen isn't tracking acme/api#1."),
            "Red Pen isn't tracking acme/api#1."
        );
    }
}
