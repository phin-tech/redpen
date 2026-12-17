//! Open With: your own commands from `[[open_with]]` in the settings file (`redpen_core::open_with`), run on a pull
//! request's folder or Local Changes' clone with `REDPEN_*` telling them what it is, as the GPUI app's `open_with.rs`
//! runs them. A pull request's folder is a clone of yours with its head commit, found under the clone folders in
//! Settings, or else its Repository Copy, which is fetched from its Forge if it isn't there yet.

use std::path::{Path, PathBuf};

use redpen_core::Settings;
use redpen_core::local::Checkout;
use redpen_core::open_with::{self, OpenWith, Opening, Ran};

use crate::{Core, FfiError};

/// One of your commands, as Settings and the menus list it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenWithRow {
    pub name: String,
    /// What the menus call it: its name, or with none, its place.
    pub label: String,
    pub command: String,
    /// Run by your login shell rather than `/bin/sh`.
    pub login: bool,
}

fn row(at: usize, command: &OpenWith) -> OpenWithRow {
    OpenWithRow {
        name: command.name.clone(),
        label: command.label(at),
        command: command.command.clone(),
        login: command.login,
    }
}

/// Commands to start from, for Settings to add: Herdr, herdr-core, Terminal, Ghostty, Zed…
#[uniffi::export]
pub fn open_with_examples() -> Vec<OpenWithRow> {
    open_with::examples()
        .iter()
        .enumerate()
        .map(|(at, command)| row(at, command))
        .collect()
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Runs `command` on `opening` with your login shell's PATH, the agent's folder's `bin` first so `redpen` is there
/// too, and says what happened.
fn run(at: usize, command: &OpenWith, opening: &Opening) -> Result<String, FfiError> {
    let bin = crate::agent_settings::agent_folder()?.join("bin");
    let path = typecase_agent::path::search_path(&bin);
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    let name = command.label(at);
    let ran = open_with::run(command, opening, &path, &shell).map_err(|error| {
        FfiError::Other(format!("{name} couldn't open {}: {error}", opening.name()))
    })?;
    Ok(match ran {
        Ran::Done => format!("Opened {} with {name}.", opening.name()),
        Ran::Running => format!("{name} is running on {}.", opening.name()),
    })
}

impl Core {
    fn open_with_settings(&self) -> Settings {
        Settings::load(&self.settings_file())
    }

    /// Keeps `commands` as yours. The list is left out of the file when it's empty, so it'd come back from the old
    /// file in the merge `Settings::save` does; it's taken out by name.
    fn keep_open_with(&self, commands: Vec<OpenWith>) -> Result<(), FfiError> {
        let mut settings = self.open_with_settings();
        let empty = commands.is_empty();
        settings.open_with = commands;
        self.write_settings(&settings)?;
        if empty {
            let path = self.settings_file();
            let text = std::fs::read_to_string(&path)
                .map_err(|error| FfiError::Other(format!("{error}")))?;
            let mut table: toml::Table = text
                .parse()
                .map_err(|error| FfiError::Other(format!("{error}")))?;
            if table.remove("open_with").is_some() {
                let text =
                    toml::to_string(&table).map_err(|error| FfiError::Other(format!("{error}")))?;
                redpen_core::write_atomically(&path, text.as_bytes())
                    .map_err(|error| FfiError::Other(format!("{error}")))?;
            }
        }
        Ok(())
    }

    /// The command in `slot` (from 1, as the menus number them).
    fn command_in(&self, slot: u32) -> Result<(usize, OpenWith), FfiError> {
        let at = usize::try_from(slot)
            .unwrap_or(usize::MAX)
            .saturating_sub(1);
        let command = self.open_with_settings().open_with.get(at).cloned().ok_or_else(|| {
            FfiError::Other(
                "There's no command of yours there. Add one in Settings › Reviewing › Open With.".into(),
            )
        })?;
        Ok((at, command))
    }
}

#[uniffi::export]
impl Core {
    /// Your commands, in the settings file's order: the first nine are Pull Request › Open With's.
    pub fn open_with_commands(&self) -> Vec<OpenWithRow> {
        self.open_with_settings()
            .open_with
            .iter()
            .enumerate()
            .map(|(at, command)| row(at, command))
            .collect()
    }

    /// Adds a command after yours.
    pub fn add_open_with(
        &self,
        name: String,
        command: String,
        login: bool,
    ) -> Result<(), FfiError> {
        if command.trim().is_empty() {
            return Err(FfiError::Other("A command needs something to run.".into()));
        }
        let mut commands = self.open_with_settings().open_with;
        commands.push(OpenWith {
            name: name.trim().to_string(),
            command,
            login,
        });
        self.keep_open_with(commands)
    }

    /// Takes away the command at `at` (from 0); the rest move up.
    pub fn remove_open_with(&self, at: u32) -> Result<(), FfiError> {
        let mut commands = self.open_with_settings().open_with;
        let at = usize::try_from(at).unwrap_or(usize::MAX);
        if at >= commands.len() {
            return Err(FfiError::Other("That command isn't there any more.".into()));
        }
        commands.remove(at);
        self.keep_open_with(commands)
    }

    /// Runs the command in `slot` (from 1) on Local Changes' clone at `folder`, and says what happened. It may take a
    /// few seconds, to say whether it failed.
    pub fn open_local_with(&self, slot: u32, folder: String) -> Result<String, FfiError> {
        let (at, command) = self.command_in(slot)?;
        let checkout = Checkout::open(Path::new(&folder))?;
        run(at, &command, &Opening::local(&checkout))
    }

    /// Runs the command in `slot` (from 1) on the pull request `key` names, in a clone of yours with its head commit,
    /// or with `fetch`, else its Repository Copy, fetched from its Forge if it isn't there yet. Says what happened.
    pub fn open_pull_with(&self, slot: u32, key: String, fetch: bool) -> Result<String, FfiError> {
        let (at, command) = self.command_in(slot)?;
        self.refuse_made_up()?;
        let (pull, account) = self.pull_and_account(&key)?;
        let settings = self.open_with_settings();
        let folders = redpen_core::clones::folders(&settings.clones, home().as_deref());
        let clones = redpen_core::clones::index(&folders)
            .remove(&pull.repo.to_lowercase())
            .unwrap_or_default();
        let mine = clones
            .into_iter()
            .find(|root| redpen_core::clones::has_commit(root, &pull.head));
        let (folder, head) = match (mine, fetch) {
            (Some(clone), _) => (clone, pull.head.clone()),
            (None, false) => {
                return Err(FfiError::Other(format!(
                    "No clone of {} under the clone folders has its head commit.",
                    pull.repo
                )));
            }
            (None, true) => open_with::folder_of(
                &pull,
                &account.host,
                vec![],
                redpen_core::copies::folder().as_deref(),
                || redpen_forges::remote(&account, &pull.repo),
            )
            .map_err(|error| {
                FfiError::Other(format!("No folder of {} to open: {error}", pull.repo))
            })?,
        };
        run(at, &command, &Opening::pull(&pull, folder, head))
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::hooks::scratch_core;

    #[test]
    fn commands_are_added_listed_and_removed_down_to_none() {
        let core = scratch_core("open-with-list", "refresh_minutes = 5\n");
        assert!(core.open_with_commands().is_empty());
        core.add_open_with("Finder".into(), r#"open "$REDPEN_FOLDER""#.into(), false)
            .unwrap();
        core.add_open_with(String::new(), "zed .".into(), true)
            .unwrap();
        let listed = core.open_with_commands();
        assert_eq!(
            listed
                .iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            ["Finder", "Command 2"]
        );
        assert!(listed[1].login);
        core.remove_open_with(0).unwrap();
        core.remove_open_with(0).unwrap();
        assert!(core.open_with_commands().is_empty());
        let file = std::fs::read_to_string(core.settings_file()).unwrap();
        assert!(!file.contains("open_with"), "{file}");
        assert!(file.contains("refresh_minutes = 5"), "{file}");
        assert!(core.remove_open_with(0).is_err());
        assert!(
            core.add_open_with("Blank".into(), " ".into(), false)
                .is_err()
        );
    }

    #[test]
    fn the_examples_are_the_gpui_apps() {
        let examples = open_with_examples();
        assert!(examples.iter().any(|row| row.name == "Terminal"));
        assert!(examples.iter().all(|row| row.command.contains("REDPEN_")));
    }

    fn git(folder: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(folder)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A clone of `acme/api` on a branch with a commit past `main`.
    fn clone(core: &Core) -> PathBuf {
        let folder = core.folder.join("clones/api");
        std::fs::create_dir_all(&folder).unwrap();
        git(&folder, &["init", "-q", "-b", "main"]);
        git(
            &folder,
            &["remote", "add", "origin", "https://github.com/acme/api.git"],
        );
        std::fs::write(folder.join("a.txt"), "a\n").unwrap();
        git(&folder, &["add", "."]);
        git(&folder, &["commit", "-qm", "a"]);
        git(&folder, &["checkout", "-qb", "paginate"]);
        std::fs::write(folder.join("a.txt"), "b\n").unwrap();
        git(&folder, &["commit", "-qam", "b"]);
        folder
    }

    #[test]
    fn a_command_runs_in_local_changes_clone_told_what_they_are() {
        let core = scratch_core("open-with-local", "");
        let folder = clone(&core);
        let told = core.folder.join("told");
        core.add_open_with(
            "Echo".into(),
            format!(
                r#"echo "$REDPEN_NAME $REDPEN_BRANCH" > '{}'"#,
                told.display()
            ),
            false,
        )
        .unwrap();
        let said = core
            .open_local_with(1, folder.display().to_string())
            .unwrap();
        assert_eq!(said, "Opened api paginate with Echo.");
        assert_eq!(
            std::fs::read_to_string(&told).unwrap(),
            "api paginate paginate\n"
        );
        assert!(
            core.open_local_with(2, folder.display().to_string())
                .is_err()
        );
    }

    #[test]
    fn a_pull_request_opens_in_a_clone_with_its_head_and_without_one_is_never_fetched_unless_asked()
    {
        let core = scratch_core("open-with-pull", "");
        let folder = clone(&core);
        let head = String::from_utf8(
            Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&folder)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let id = crate::hooks::tests::account(&core);
        let mut pull = crate::hooks::tests::pull(id, 12);
        pull.head = head.trim().to_string();
        let mut gone = crate::hooks::tests::pull(id, 13);
        gone.head = "0".repeat(40);
        core.database()
            .cache_pulls(id, &[pull.clone(), gone.clone()])
            .unwrap();
        std::fs::write(
            core.settings_file(),
            format!("clones = ['{}']\n", core.folder.join("clones").display()),
        )
        .unwrap();
        let told = core.folder.join("told");
        core.add_open_with(
            "Echo".into(),
            format!(
                r#"echo "$REDPEN_NAME $REDPEN_NUMBER $PWD" > '{}'"#,
                told.display()
            ),
            false,
        )
        .unwrap();
        let said = core.open_pull_with(1, pull.key(), false).unwrap();
        assert_eq!(said, "Opened api#12 with Echo.");
        let real = folder.canonicalize().unwrap();
        assert_eq!(
            std::fs::read_to_string(&told).unwrap(),
            format!("api#12 12 {}\n", real.display())
        );
        let error = core.open_pull_with(1, gone.key(), false).unwrap_err();
        assert!(
            format!("{error}").contains("No clone of acme/api"),
            "{error}"
        );
    }
}
