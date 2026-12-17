//! Installing the `redpen` command and the agent skill that runs it, as the GPUI app's `cli.rs` does from Settings. The
//! command is a link in `~/.local/bin` (`redpen_core::cli`) to Red Pen's own binary, the one `REDPEN_BINARY` names, since
//! this app has no command line of its own. The skill is that binary's: `redpen skill` prints it and
//! `redpen skill install <folder>` writes it, so it always matches the command it tells an agent to run.
//!
//! Each call is given the home folder to work in, so a scripted run installs into its copy rather than yours.

use std::path::{Path, PathBuf};
use std::process::Command;

use redpen_core::cli::{self, Linked};

use crate::FfiError;

/// Whether something is installed, and if so, whether it's for the binary given.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Installed {
    No,
    Current,
    /// Installed, but for another binary or version: what it is, said for Settings.
    Other {
        what: String,
    },
}

/// The command's and the skill's state, and where each goes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CliState {
    pub command: Installed,
    pub skill: Installed,
    /// Cross-agent skill copy in `~/.agents/skills/redpen/SKILL.md`.
    pub agents_skill: Installed,
    /// `~/.local/bin/redpen`, written from the tilde.
    pub command_at: String,
    pub skill_at: String,
    pub agents_skill_at: String,
    /// Command to register Red Pen's MCP server in Claude Code.
    pub mcp_command: String,
    /// Generic JSON snippet for MCP clients (Cursor, Codex, Antigravity, etc.).
    pub mcp_json: String,
}

fn skill_folder(home: &Path) -> PathBuf {
    home.join(".claude/skills/redpen")
}

fn agents_skill_folder(home: &Path) -> PathBuf {
    home.join(".agents/skills/redpen")
}

/// The `claude mcp add` command for `binary`.
pub fn mcp_claude_command(binary: &str) -> String {
    if binary.contains(' ') {
        format!("claude mcp add redpen -- \"{binary}\" mcp")
    } else {
        format!("claude mcp add redpen -- {binary} mcp")
    }
}

/// The generic MCP client JSON snippet for `binary`.
pub fn mcp_config_json(binary: &str) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "mcpServers": {
            "redpen": {
                "command": binary,
                "args": ["mcp"]
            }
        }
    }))
    .unwrap_or_default()
}

/// `path`, with the home folder written `~`, as it would be typed.
fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Runs `binary` with `args` and gives what it printed, or what went wrong.
fn ask(binary: &str, args: &[&str]) -> Result<String, FfiError> {
    let output = Command::new(binary)
        .args(args)
        .output()
        .map_err(|error| FfiError::Other(format!("{binary} couldn't be run: {error}")))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(FfiError::Other(format!(
            "redpen {} failed: {}",
            args.join(" "),
            said.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The state of both, read from the disk and by asking `binary` for its skill: quick enough to ask whenever
/// Settings shows them.
#[uniffi::export]
pub fn cli_state(binary: String, home: String) -> CliState {
    let home = PathBuf::from(home);
    let folder = cli::default_folder(&home);
    let command = match cli::linked(&folder) {
        None => Installed::No,
        Some(target) if target == Path::new(&binary) => Installed::Current,
        Some(target) => Installed::Other {
            what: format!("runs {}", target.display()),
        },
    };
    let skills = skill_folder(&home);
    let agents_skills = agents_skill_folder(&home);
    let expected_skill = ask(&binary, &["skill"]);
    let check_skill = |folder: &Path| match std::fs::read_to_string(folder.join("SKILL.md")) {
        Err(_) => Installed::No,
        Ok(installed) => match &expected_skill {
            Ok(text) if text.trim_end() == installed.trim_end() => Installed::Current,
            Ok(_) => Installed::Other {
                what: "from another version of Red Pen".into(),
            },
            Err(_) => Installed::Other {
                what: "Red Pen’s binary can’t be asked for its own".into(),
            },
        },
    };
    let skill = check_skill(&skills);
    let agents_skill = check_skill(&agents_skills);
    CliState {
        command,
        skill,
        agents_skill,
        command_at: tilde(&folder.join(cli::NAME), &home),
        skill_at: tilde(&skills.join("SKILL.md"), &home),
        agents_skill_at: tilde(&agents_skills.join("SKILL.md"), &home),
        mcp_command: mcp_claude_command(&binary),
        mcp_json: mcp_config_json(&binary),
    }
}

/// Links `redpen` in `home`'s `.local/bin` to `binary`, and says how it went, with what to do if the shell won't find
/// it there. Asks your login shell for its PATH, so it takes a moment.
#[uniffi::export]
pub fn install_command(binary: String, home: String) -> Result<String, FfiError> {
    let home = PathBuf::from(home);
    let binary = PathBuf::from(binary);
    if !binary.is_file() {
        return Err(FfiError::Other(format!(
            "There's no redpen command at {}. Build Red Pen first.",
            binary.display()
        )));
    }
    let folder = cli::default_folder(&home);
    let at = tilde(&folder.join(cli::NAME), &home);
    let linked =
        cli::link(&binary, &folder).map_err(|error| FfiError::Other(format!("{error}")))?;
    let mut said = match linked {
        Linked::Made => format!("Installed redpen at {at}."),
        Linked::Already => format!("redpen at {at} already runs this Red Pen."),
        Linked::Moved(was) => format!(
            "redpen at {at} ran {}; it runs {} now.",
            was.display(),
            binary.display()
        ),
    };
    // An app is launched with a PATH of its own, so it's the login shell that says what a terminal will find.
    if let Some(path) = login_path()
        && !cli::on_path(&folder, &path)
    {
        said.push_str(&format!(
            "\n\n{} isn't on your shell's PATH yet, so add it: {}",
            tilde(&folder, &home),
            add_to_path()
        ));
    }
    Ok(said)
}

/// Installs `binary`'s skill where Claude Code (`~/.claude/skills/redpen`) and cross-agent tools
/// (`~/.agents/skills/redpen`) find it, in `home`, and says how it went.
#[uniffi::export]
pub fn install_skill(binary: String, home: String) -> Result<String, FfiError> {
    let home = PathBuf::from(home);
    let folder = skill_folder(&home);
    let agents_folder = agents_skill_folder(&home);
    let said = ask(
        &binary,
        &["skill", "install", &folder.display().to_string()],
    )?;
    // Also sync to ~/.agents/skills/redpen so Codex, Antigravity, Cursor, and other agents pick it up automatically.
    let _ = ask(
        &binary,
        &["skill", "install", &agents_folder.display().to_string()],
    );
    // Only its first paragraph: the binary goes on to judge the PATH by the app's, which isn't a terminal's.
    let mut said = said
        .trim()
        .split("\n\n")
        .next()
        .unwrap_or_default()
        .to_string();
    if cli::linked(&cli::default_folder(&home)).is_none() {
        said.push_str("\n\nThe skill runs redpen, so install the command too.");
    }
    Ok(said)
}

/// The user's shell, as it says it is to programs it starts.
fn shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string())
}

/// The PATH a terminal has, from a login shell; none if the shell can't be asked.
fn login_path() -> Option<String> {
    let output = Command::new(shell())
        .args(["-l", "-c", "printenv PATH"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    // The last line, past anything a login script prints.
    let path = text.lines().last()?.trim();
    (output.status.success() && !path.is_empty()).then(|| path.to_string())
}

/// How to put `~/.local/bin` on the PATH in the user's shell.
fn add_to_path() -> String {
    let shell = shell();
    match shell.rsplit('/').next().unwrap_or_default() {
        "fish" => "fish_add_path ~/.local/bin".to_string(),
        "bash" => "echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.bash_profile".to_string(),
        _ => "echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.zshrc".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("redpen-ffi-cli-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A stand-in for Red Pen's binary that answers `skill` and `skill install <folder>` as it does.
    fn binary(folder: &Path, skill: &str) -> String {
        let path = folder.join("redpen");
        fs::write(
            &path,
            format!(
                "#!/bin/sh\nif [ \"$2\" = install ]; then mkdir -p \"$3\" && printf '%s\\n' '{skill}' > \"$3/SKILL.md\" \
                 && echo \"Installed the skill at $3/SKILL.md.\"; else printf '%s\\n' '{skill}'; fi\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.display().to_string()
    }

    #[test]
    fn nothing_is_installed_in_a_new_home_and_both_are_once_installed() {
        let home = scratch("both");
        let redpen = binary(&home, "the skill");
        let state = cli_state(redpen.clone(), home.display().to_string());
        assert_eq!((state.command, state.skill), (Installed::No, Installed::No));
        assert_eq!(state.command_at, "~/.local/bin/redpen");
        assert_eq!(state.skill_at, "~/.claude/skills/redpen/SKILL.md");

        let said = install_skill(redpen.clone(), home.display().to_string()).unwrap();
        assert!(said.ends_with("install the command too."), "{said}");
        let said = install_command(redpen.clone(), home.display().to_string()).unwrap();
        assert!(
            said.starts_with("Installed redpen at ~/.local/bin/redpen."),
            "{said}"
        );
        let state = cli_state(redpen.clone(), home.display().to_string());
        assert_eq!(
            (state.command, state.skill),
            (Installed::Current, Installed::Current)
        );
        let again = install_command(redpen, home.display().to_string()).unwrap();
        assert!(
            again.starts_with("redpen at ~/.local/bin/redpen already runs"),
            "{again}"
        );
    }

    #[test]
    fn another_binarys_command_or_skill_is_said_to_be_another() {
        let home = scratch("other");
        let first = scratch("other-first");
        let older = binary(&first, "old skill");
        install_command(older.clone(), home.display().to_string()).unwrap();
        install_skill(older, home.display().to_string()).unwrap();
        let newer = binary(&home, "new skill");
        let state = cli_state(newer.clone(), home.display().to_string());
        assert!(
            matches!(state.command, Installed::Other { .. }),
            "{state:?}"
        );
        assert!(matches!(state.skill, Installed::Other { .. }), "{state:?}");
        let moved = install_command(newer, home.display().to_string()).unwrap();
        assert!(moved.contains("it runs"), "{moved}");
    }

    #[test]
    fn a_missing_binary_is_refused_before_anything_is_linked() {
        let home = scratch("missing");
        let error =
            install_command("/nowhere/redpen".into(), home.display().to_string()).unwrap_err();
        assert!(format!("{error}").contains("no redpen command"), "{error}");
        assert!(!home.join(".local/bin/redpen").exists());
    }
}
