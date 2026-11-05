//! Runs the hooks in `hooks.toml` (`redpen_core::hooks`) when something happens on a pull request.
//!
//! They run one at a time, in order, on a thread of their own: two hooks appending to one file never interleave,
//! and a slow one never holds up the app. Each gets the pull request as JSON on its standard input, and the main
//! facts in `REDPEN_*` variables. What one prints goes to the log.

use std::io::{Read as _, Write as _};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use jiff::Timestamp;
use redpen_core::hooks::{environment, payload};
use redpen_core::{Event, Hook, Pull};

use crate::{queue, settings};

/// How long a hook may run before it's stopped, so one that hangs doesn't keep the rest from running.
const TIMEOUT: Duration = Duration::from_secs(30);

/// One hook to run, with what it's given.
struct Run {
    hook: Hook,
    input: String,
    environment: Vec<(String, String)>,
}

/// Runs every hook for `event` on `pull`, which has `marks` now. Captures, made-up data and tests run none: they're
/// not your pull requests.
pub fn fire(event: &Event, pull: &Pull, marks: &[String]) {
    if queue::showing_sample() || cfg!(test) {
        return;
    }
    let Some(path) = settings::file("hooks.toml") else {
        return;
    };
    // Read each time, so a hook added while Red Pen is running works without a restart.
    let hooks = match Hook::load(&path) {
        Ok(hooks) => hooks,
        Err(error) => {
            tracing::warn!("no hooks run: {:#}", anyhow::Error::from(error));
            return;
        }
    };
    let input = payload(event, pull, marks, Timestamp::now()).to_string();
    for hook in hooks {
        if !hook.knows_its_event() {
            tracing::warn!(
                "a hook in {} is on \"{}\", which isn't an event: it never runs",
                path.display(),
                hook.on
            );
            continue;
        }
        if hook.on != event.name() {
            continue;
        }
        let run = Run {
            hook,
            input: input.clone(),
            environment: environment(event, pull, marks),
        };
        if worker().send(run).is_err() {
            tracing::warn!("the hooks' thread has stopped");
        }
    }
}

/// The thread hooks run on, started the first time one runs.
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
                        Ok(output) => tracing::info!(
                            "hook `{}` ran on {} in {:.1?}{output}",
                            run.hook.run,
                            run.hook.on,
                            started.elapsed()
                        ),
                        Err(error) => tracing::warn!("hook `{}`: {error:#}", run.hook.run),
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

#[cfg(test)]
mod tests {
    use super::{Run, run_one};
    use redpen_core::Hook;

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
}
