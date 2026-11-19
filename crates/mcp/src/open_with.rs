//! The `open_with` tool and `redpen open-with`: your Open With commands (`[[open_with]]` in the settings file,
//! `redpen_core::open_with`), listed, or one run on a pull request or Local Changes as the app runs it. The agent only
//! ever runs a command you wrote, by its name; it can't give one of its own.

use std::path::PathBuf;
use std::sync::OnceLock;

use redpen_core::Settings;
use redpen_core::database::Database;
use redpen_core::open_with::{self, OpenWith, Opening, Ran};
use serde_json::{Value, json};

use crate::{On, PULL_OR_FOLDER, account_of, on};

/// Where the settings file is, and the folder of commands put first on the PATH (the agent's `bin`, with `redpen` in
/// it): the app's binary knows both and says so as it starts, before the server or a command runs.
static PLACES: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();

/// Tells this crate where the settings file and the agent's `bin` folder are.
pub fn configure(settings: PathBuf, bin: PathBuf) {
    let _ = PLACES.set((settings, bin));
}

fn settings() -> Settings {
    PLACES
        .get()
        .map(|(file, _)| Settings::load(file))
        .unwrap_or_default()
}

pub(crate) fn tool() -> Value {
    json!({
        "name": "open_with",
        "description": "The user's own Open With commands, each a shell command they wrote that opens a pull \
            request's folder in another app or starts something there: a terminal, an editor, Herdr. With no command, \
            lists them by name. With a command's name and a pull request, runs it in the pull request's folder (a \
            clone of theirs at its head commit, else Red Pen's copy) or, for a folder, its clone's Local Changes. Only \
            when the user asks to open one somewhere; it can't run anything they haven't set up.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "command": { "type": "string", "description": "A command's name, as the list gives it." },
                "pull": { "type": "string", "description": PULL_OR_FOLDER },
            },
        },
    })
}

pub(crate) fn call(database: &Database, arguments: &Value) -> Result<String, String> {
    let commands = settings().open_with;
    let Some(wanted) = arguments
        .get("command")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
    else {
        return Ok(listed(&commands));
    };
    let command = find(&commands, wanted).ok_or_else(|| {
        format!(
            "The user has no Open With command called {wanted}. {}",
            listed(&commands)
        )
    })?;
    if arguments
        .get("pull")
        .and_then(Value::as_str)
        .is_none_or(|pull| pull.trim().is_empty())
    {
        return Err("Which pull request? Give pull as owner/name#number, or a folder.".to_string());
    }
    let opening = opening(database, &on(database, arguments)?)?;
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    let bin = PLACES.get().map(|(_, bin)| bin.clone()).unwrap_or_default();
    let path = typecase_agent::path::search_path(&bin);
    let name = opening.name();
    match open_with::run(&command, &opening, &path, &shell) {
        Ok(Ran::Done) => Ok(format!("Ran {} on {name}.", command.name)),
        Ok(Ran::Running) => Ok(format!("{} is running on {name}.", command.name)),
        Err(error) => Err(format!("{} couldn't open {name}: {error}", command.name)),
    }
}

/// The command called `wanted`, in any case.
fn find(commands: &[OpenWith], wanted: &str) -> Option<OpenWith> {
    let wanted = wanted.trim();
    commands
        .iter()
        .enumerate()
        .find(|(at, command)| command.label(*at).eq_ignore_ascii_case(wanted))
        .map(|(_, command)| command.clone())
}

fn listed(commands: &[OpenWith]) -> String {
    if commands.is_empty() {
        return "The user has no Open With commands yet. They add them in Settings › Reviewing › Open With, or as \
                [[open_with]] in the settings file."
            .to_string();
    }
    let mut text = "The user's Open With commands:".to_string();
    for (at, command) in commands.iter().enumerate() {
        text.push_str(&format!("\n- {}: {}", command.label(at), command.command));
    }
    text
}

/// The folder `on` is in, found as the app finds it: a clone of yours at the head, else the Repository Copy.
fn opening(database: &Database, on: &On) -> Result<Opening, String> {
    match on {
        On::Local(checkout) => Ok(Opening::local(checkout)),
        On::Pull(item) => {
            let pull = &item.pull;
            let account = account_of(database, pull)?;
            let settings = settings();
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let folders = redpen_core::clones::folders(&settings.clones, home.as_deref());
            let clones = redpen_core::clones::index(&folders)
                .remove(&pull.repo.to_lowercase())
                .unwrap_or_default();
            let (folder, head) = open_with::folder_of(
                pull,
                &account.host,
                clones,
                redpen_core::copies::folder().as_deref(),
                || redpen_forges::remote(&account, &pull.repo),
            )
            .map_err(|error| error.to_string())?;
            Ok(Opening::pull(pull, folder, head))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str) -> OpenWith {
        OpenWith {
            name: name.into(),
            command: format!("{} .", name.to_lowercase()),
            login: false,
        }
    }

    #[test]
    fn a_command_is_found_by_its_name_in_any_case() {
        let commands = [command("Herdr"), command("Zed")];
        assert_eq!(find(&commands, " zed "), Some(command("Zed")));
        assert_eq!(find(&commands, "vim"), None);
    }

    #[test]
    fn the_list_gives_each_command_and_what_it_runs() {
        insta::assert_snapshot!(listed(&[command("Herdr"), command("")]), @r"
        The user's Open With commands:
        - Herdr: herdr .
        - Command 2:  .
        ");
    }
}
