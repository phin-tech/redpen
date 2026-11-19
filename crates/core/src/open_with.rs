//! Open With: commands of your own, run on a pull request's folder or Local Changes' clone, to open it in another app
//! (Herdr, a terminal, an editor) or start an agent there. Each is `[[open_with]]` in the settings file:
//!
//! ```toml
//! [[open_with]]
//! name = "Herdr"
//! command = 'herdr-app do space.new --name "$REDPEN_NAME" --folder "$REDPEN_FOLDER"'
//! ```
//!
//! The command is run by `/bin/sh -c` in the folder, with your login shell's PATH, or with `login = true` by your
//! login shell itself (`$SHELL -l -c`, as hooks are), for a command that needs what your shell's profile sets up or
//! is written in its language. What it's about is in its environment (`environment`), so nothing of the pull
//! request's is ever pasted into the command's text to be read by a shell.

use std::io::{self, Read as _};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// A command of yours, under the name the menus list it by: Pull Request › Open With › Herdr. Each part has a default,
/// as `[[specialist]]`'s do, so one left out never stops the settings file being read, and what's wrong is said when
/// it's run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenWith {
    pub name: String,
    pub command: String,
    /// Run by your login shell rather than `/bin/sh`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub login: bool,
}

impl OpenWith {
    /// What the menus call the `at`th (from 0): its name, or with none, its place.
    pub fn label(&self, at: usize) -> String {
        if self.name.trim().is_empty() {
            format!("Command {}", at + 1)
        } else {
            self.name.clone()
        }
    }
}

/// Commands to start from, for Settings › Reviewing › Open With to add: each a good guess for an app that's often
/// installed, to be changed to taste. Herdr's ask its window for a space (`herdr-app do`); herdr-core's run an agent
/// in a terminal that outlives everything (`hc run --bg`).
pub fn examples() -> Vec<OpenWith> {
    let example = |name: &str, command: &str| OpenWith {
        name: name.to_string(),
        command: command.to_string(),
        login: false,
    };
    vec![
        example(
            "Herdr",
            r#"herdr-app do space.new --name "$REDPEN_NAME" --folder "$REDPEN_FOLDER""#,
        ),
        example(
            "Herdr with Claude",
            r#"herdr-app do space.new --name "$REDPEN_NAME" --folder "$REDPEN_FOLDER" --argv '["claude"]' --task "Review $REDPEN_REPO#$REDPEN_NUMBER, $REDPEN_TITLE: $REDPEN_URL""#,
        ),
        example(
            "Claude in herdr-core",
            r#"hc run --bg --no-parent --name "rp-$REDPEN_NUMBER" --cwd "$REDPEN_FOLDER" claude "Review $REDPEN_URL""#,
        ),
        example("Terminal", r#"open -a Terminal "$REDPEN_FOLDER""#),
        example(
            "Ghostty",
            r#"open -na Ghostty --args --working-directory="$REDPEN_FOLDER""#,
        ),
        example("Zed", r#"zed "$REDPEN_FOLDER""#),
        example("Visual Studio Code", r#"code "$REDPEN_FOLDER""#),
        example("Finder", r#"open "$REDPEN_FOLDER""#),
    ]
}

/// A pull request's folder to run a command in, and the commit its files are at: the first of `clones` (yours of its
/// repository) that has its head commit, or else its Repository Copy under `caches`, fetched from `remote` if need be,
/// which may be at a later commit than `head` if the pull request has moved on.
pub fn folder_of(
    pull: &crate::Pull,
    host: &str,
    clones: Vec<PathBuf>,
    caches: Option<&std::path::Path>,
    remote: impl FnOnce() -> crate::copies::Remote,
) -> Result<(PathBuf, String), FolderError> {
    if let Some(clone) = clones
        .into_iter()
        .find(|root| crate::clones::has_commit(root, &pull.head))
    {
        return Ok((clone, pull.head.clone()));
    }
    let caches = caches.ok_or(FolderError::NoHome)?;
    let copy = crate::copies::at_head(caches, host, &pull.repo, pull.number, &pull.head, remote)?;
    Ok((copy.folder, copy.commit))
}

#[derive(Debug, thiserror::Error)]
pub enum FolderError {
    #[error("there's no home folder to keep a copy of the repository in")]
    NoHome,
    #[error(transparent)]
    Copy(#[from] crate::copies::CopyError),
}

impl Opening {
    /// A pull request's, in `folder` with its files at `head`.
    pub fn pull(pull: &crate::Pull, folder: PathBuf, head: String) -> Opening {
        Opening {
            folder,
            repo: pull.repo.clone(),
            number: Some(pull.number),
            title: pull.title.clone(),
            url: pull.url.clone(),
            branch: pull.branch.clone(),
            base: pull.base.clone(),
            head,
        }
    }

    /// Local Changes', in their clone.
    pub fn local(checkout: &crate::local::Checkout) -> Opening {
        Opening {
            folder: checkout.root.clone(),
            repo: checkout.repo.clone(),
            number: None,
            title: String::new(),
            url: String::new(),
            branch: checkout.branch.clone(),
            base: checkout.base.clone(),
            head: checkout.head.clone(),
        }
    }
}

/// What's opened: a folder, and what the command is told about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opening {
    /// Where the command runs: your clone, the Repository Copy, or Local Changes' clone.
    pub folder: PathBuf,
    /// `owner/name`.
    pub repo: String,
    /// None for Local Changes, which aren't a pull request.
    pub number: Option<u64>,
    pub title: String,
    /// The pull request on its Forge; empty for Local Changes.
    pub url: String,
    pub branch: String,
    pub base: String,
    pub head: String,
}

impl Opening {
    /// A short name for a window, tab or space: `redpen#12`, or for Local Changes the repository and branch.
    pub fn name(&self) -> String {
        let short = self.repo.rsplit('/').next().unwrap_or(&self.repo);
        match self.number {
            Some(number) => format!("{short}#{number}"),
            None => format!("{short} {}", self.branch),
        }
    }

    /// What the command is given in its environment.
    pub fn environment(&self) -> Vec<(&'static str, String)> {
        vec![
            ("REDPEN_FOLDER", self.folder.display().to_string()),
            ("REDPEN_REPO", self.repo.clone()),
            (
                "REDPEN_NUMBER",
                self.number.map(|n| n.to_string()).unwrap_or_default(),
            ),
            ("REDPEN_TITLE", self.title.clone()),
            ("REDPEN_URL", self.url.clone()),
            ("REDPEN_BRANCH", self.branch.clone()),
            ("REDPEN_BASE", self.base.clone()),
            ("REDPEN_HEAD", self.head.clone()),
            ("REDPEN_NAME", self.name()),
        ]
    }
}

/// How long a command is waited for before it's taken to have started something that keeps running, such as an agent
/// in a terminal, and left to run.
const WAITED: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub enum Ran {
    /// It finished, and went well.
    Done,
    /// It's still running, and is left to.
    Running,
}

#[derive(Debug, thiserror::Error)]
pub enum OpenWithError {
    #[error("it has no command")]
    NoCommand,
    #[error("the command couldn't be started: {0}")]
    Start(#[source] io::Error),
    #[error("the command failed ({status}): {said}")]
    Failed { status: String, said: String },
}

/// Runs `command` on `opening` with `path` (your login shell's, an app opened from the Dock having none of it) and
/// `shell` (your login shell, for one with `login`), waiting a little to say whether it failed.
pub fn run(
    command: &OpenWith,
    opening: &Opening,
    path: &str,
    shell: &str,
) -> Result<Ran, OpenWithError> {
    if command.command.trim().is_empty() {
        return Err(OpenWithError::NoCommand);
    }
    let mut run = match command.login {
        true => {
            let mut run = Command::new(shell);
            run.arg("-l");
            run
        }
        false => Command::new("/bin/sh"),
    };
    let mut child = run
        .arg("-c")
        .arg(&command.command)
        .current_dir(&opening.folder)
        .envs(opening.environment())
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(OpenWithError::Start)?;
    // Read as it's written, so a command that says a lot never stops on a full pipe.
    let mut stderr = child.stderr.take();
    let (tell, said) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(stderr) = stderr.as_mut() {
            let _ = stderr.read_to_string(&mut text);
        }
        let _ = tell.send(text);
    });
    let started = Instant::now();
    loop {
        match child.try_wait().map_err(OpenWithError::Start)? {
            Some(status) if status.success() => return Ok(Ran::Done),
            Some(status) => {
                // Not waited for long: something it started in the background may hold its errors open.
                let said = said
                    .recv_timeout(Duration::from_secs(1))
                    .unwrap_or_default();
                let said = said.trim();
                return Err(OpenWithError::Failed {
                    status: status.to_string(),
                    said: if said.is_empty() {
                        "it said nothing".to_string()
                    } else {
                        said.to_string()
                    },
                });
            }
            None if started.elapsed() >= WAITED => {
                // Waited for when it ends, so it doesn't linger as a zombie.
                std::thread::spawn(move || child.wait());
                return Ok(Ran::Running);
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn pull(folder: &Path) -> Opening {
        Opening {
            folder: folder.to_path_buf(),
            repo: "phin-tech/redpen".to_string(),
            number: Some(12),
            title: "Open \"it\" with $HOME".to_string(),
            url: "https://github.com/phin-tech/redpen/pull/12".to_string(),
            branch: "open-with".to_string(),
            base: "main".to_string(),
            head: "abc123".to_string(),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("redpen-open-with-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn command(text: &str) -> OpenWith {
        OpenWith {
            name: "Test".into(),
            command: text.into(),
            login: false,
        }
    }

    #[test]
    fn a_command_runs_in_the_folder_told_about_the_pull_request() {
        let folder = scratch("told");
        let ran = run(
            &command(
                r#"printf '%s\n' "$PWD" "$REDPEN_NAME" "$REDPEN_NUMBER" "$REDPEN_TITLE" > told"#,
            ),
            &pull(&folder),
            "/usr/bin:/bin",
            "/bin/sh",
        );
        assert_eq!(ran.unwrap(), Ran::Done);
        let told = std::fs::read_to_string(folder.join("told")).unwrap();
        let real = folder.canonicalize().unwrap();
        assert_eq!(
            told,
            format!(
                "{}\nredpen#12\n12\nOpen \"it\" with $HOME\n",
                real.display()
            )
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_command_that_fails_says_why() {
        let folder = scratch("fails");
        let error = run(
            &command("echo no such space >&2; exit 3"),
            &pull(&folder),
            "/usr/bin:/bin",
            "/bin/sh",
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "the command failed (exit status: 3): no such space"
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn every_example_is_named_and_runs_in_the_folder() {
        for example in examples() {
            assert!(!example.name.is_empty());
            assert!(
                example.command.contains("$REDPEN_FOLDER"),
                "{}",
                example.name
            );
        }
    }

    #[test]
    fn local_changes_are_named_after_their_branch() {
        let local = Opening {
            number: None,
            url: String::new(),
            ..pull(Path::new("/tmp"))
        };
        assert_eq!(local.name(), "redpen open-with");
    }

    #[test]
    fn a_command_left_out_is_said_when_it_runs_and_the_rest_of_the_settings_are_kept() {
        let text = r#"
            refresh_minutes = 10
            [[open_with]]
            name = "No command"
            [[open_with]]
            command = "zed ."
            login = true
        "#;
        let settings: crate::Settings = toml::from_str(text).unwrap();
        assert_eq!(settings.refresh_minutes, 10);
        assert_eq!(settings.open_with[1].label(1), "Command 2");
        assert!(settings.open_with[1].login);
        let error = run(
            &settings.open_with[0],
            &pull(Path::new("/")),
            "/usr/bin:/bin",
            "/bin/sh",
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "it has no command");
    }

    #[test]
    fn a_login_command_is_run_by_the_login_shell() {
        let folder = scratch("login");
        let shell = folder.join("shell");
        std::fs::write(
            &shell,
            "#!/bin/sh
echo \"$1 $2 $3\" > \"$REDPEN_FOLDER/asked\"
",
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let login = OpenWith {
            login: true,
            ..command("open .")
        };
        run(
            &login,
            &pull(&folder),
            "/usr/bin:/bin",
            &shell.display().to_string(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("asked")).unwrap(),
            "-l -c open .
"
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
