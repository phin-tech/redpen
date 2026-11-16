//! Review It with Specialists (`ask.specialists`): `redpen review --specialists all` run from the app, on a thread of
//! its own, about the selected pull request. Several agents each look for one kind of problem in a copy of the data,
//! a collector checks what they found and posts the notes, which the open changes read as they arrive, and what they
//! came to is kept in the pull request's conversation. One runs at a time in the whole app, since each is several
//! agents, and it goes on whichever window is open; quitting stops it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use gpui_kit::{App, Global, Task, WeakEntity};
use redpen_core::Item;
use redpen_core::database::Database;
use rust_i18n::t;

use crate::view::MainView;
use crate::{agent, settings};

/// The Agent panel's `/` commands for a review by specialists: the name typed after the slash, the Command it runs,
/// and what the `/` menu calls it, as the Ask menu does. They aren't prompts, which are a message to one agent, so
/// they're listed beside them rather than among them.
pub const SLASH: [(&str, &str, &str); 2] = [
    (
        "specialists",
        "ask.specialists",
        "Review It with Specialists",
    ),
    (
        "stop-specialists",
        "ask.stop-specialists",
        "Stop the Specialists",
    ),
];

/// The Command `/name` runs, if it's one of [`SLASH`].
pub fn slash_command(name: &str) -> Option<&'static str> {
    SLASH
        .iter()
        .find(|(slash, _, _)| *slash == name)
        .map(|(_, command, _)| *command)
}

/// The review running, if one is, and what watches for it to end.
#[derive(Default)]
struct Review(Option<(Running, Task<()>)>);

impl Global for Review {}

/// Stops a review still running when the app quits, so its agents don't go on writing notes.
pub fn init(cx: &mut App) {
    cx.set_global(Review::default());
    cx.on_app_quit(|cx| {
        let wait = match &cx.global::<Review>().0 {
            Some((running, _)) => {
                running.stop();
                // Each agent is checked for being stopped ten times a second, and ended when it is; GPUI waits only
                // so long for the app to quit.
                Duration::from_millis(150)
            }
            None => Duration::ZERO,
        };
        cx.background_executor().timer(wait)
    })
    .detach();
}

/// The pull request being reviewed, as `owner/repo#12`, and whether it's being stopped.
pub fn running(cx: &App) -> Option<(String, bool)> {
    let (running, _) = cx.try_global::<Review>()?.0.as_ref()?;
    Some((running.topic.clone(), running.stopping()))
}

/// Starts the specialists on `item`, telling `from` how it went when it's over, or says why they can't start.
pub fn start(item: &Item, from: WeakEntity<MainView>, cx: &mut App) -> Result<(), String> {
    if let Some((pull, _)) = running(cx) {
        return Err(t!(
            "Specialists are already reviewing %{pull}. Stop them first.",
            pull = pull
        )
        .into_owned());
    }
    // Checked here, so a mistake in the settings file is said at once rather than when the thread gives up.
    if let Err(wrong) = redpen_core::specialists::plan(&settings::current(cx)) {
        let first = wrong.first().cloned().unwrap_or_default();
        return Err(t!(
            "The specialists in the settings file need fixing: %{first} Settings › Agent shows everything that's wrong.",
            first = first
        )
        .into_owned());
    }
    let running = Running::start(item, cx)?;
    let watching = cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let said = cx.update(|cx| {
                let review = cx.try_global::<Review>()?;
                let said = review.0.as_ref()?.0.finished()?;
                Some(said)
            });
            let Some(said) = said else { continue };
            tracing::info!("specialists: {said}");
            cx.update(|cx| {
                // Taken out and dropped after this returns, since it holds this very task.
                let ended = cx.global_mut::<Review>().0.take();
                if from.update(cx, |view, cx| view.say(said, cx)).is_err() {
                    cx.refresh_windows();
                }
                cx.defer(move |_| drop(ended));
            });
            return;
        }
    });
    cx.global_mut::<Review>().0 = Some((running, watching));
    cx.refresh_windows();
    Ok(())
}

/// Stops the review running, if there is one.
pub fn stop(cx: &mut App) -> bool {
    let Some((running, _)) = cx
        .try_global::<Review>()
        .and_then(|review| review.0.as_ref())
    else {
        return false;
    };
    running.stop();
    cx.refresh_windows();
    true
}

/// A review by specialists, running.
struct Running {
    /// The pull request, as `owner/repo#12`.
    topic: String,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<(String, i32), String>>,
}

impl Running {
    /// Starts the specialists on `item`, or says why they can't be.
    fn start(item: &Item, cx: &App) -> Result<Self, String> {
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
    fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// What to say once the review is over, or none while it's still running.
    fn finished(&self) -> Option<String> {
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
    use super::{SLASH, slash_command, why};
    use crate::commands::COMMANDS;

    #[test]
    fn slash_specialists_runs_the_review_and_slash_stop_specialists_stops_it() {
        assert_eq!(slash_command("specialists"), Some("ask.specialists"));
        assert_eq!(
            slash_command("stop-specialists"),
            Some("ask.stop-specialists")
        );
        assert_eq!(slash_command("review"), None, "a prompt, not one of these");
        for (_, command, _) in SLASH {
            assert!(COMMANDS.contains(&command), "{command} is a Command");
        }
    }

    #[test]
    fn no_built_in_prompt_is_hidden_behind_a_specialists_slash() {
        for prompt in redpen_core::prompts::all(&[]) {
            let slash = redpen_core::prompts::slash(&prompt);
            assert_eq!(slash_command(&slash), None, "/{slash} is taken");
        }
    }

    #[test]
    fn a_failed_review_is_told_by_its_first_line_of_why() {
        let said = "## acme/api#1: Pools\n\nIt couldn't be reviewed: No specialist could answer.\n\n### tests\n\n…";
        assert_eq!(why(said), "No specialist could answer.");
        let said = "## acme/api#1: Pools\n\nIt couldn't be reviewed: The collector couldn't check and post what the \
                    specialists found.\n\n### tests\n\nI found one problem.";
        assert_eq!(
            why(said),
            "The collector couldn't check and post what the specialists found."
        );
        assert_eq!(
            why("Red Pen isn't tracking acme/api#1."),
            "Red Pen isn't tracking acme/api#1."
        );
    }
}
