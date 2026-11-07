//! Installing the `redpen` command and the agent skill that runs it, from Settings or the Red Pen menu. The command is
//! a link in `~/.local/bin` to this binary (`redpen_core::cli`); the skill is `redpen_mcp`'s, in Claude Code's skills.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Context as _;
use redpen_core::cli::{self, Linked};
use rust_i18n::t;

/// Whether something is installed, and if so, whether it's this Red Pen's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    No,
    /// Installed, for this copy and version of Red Pen.
    Current,
    /// Installed, but for another copy of Red Pen, or another version: what it is, said for Settings.
    Other(String),
}

/// The `redpen` command's state, read from the disk: cheap enough to ask whenever Settings comes forward.
pub fn command_status() -> Installed {
    let (Some(home), Ok(binary)) = (home(), std::env::current_exe()) else {
        return Installed::No;
    };
    match cli::linked(&cli::default_folder(&home)) {
        None => Installed::No,
        Some(target) if target == binary => Installed::Current,
        Some(target) => Installed::Other(target.display().to_string()),
    }
}

/// The skill's state, the same way.
pub fn skill_status() -> Installed {
    let Some(folder) = redpen_mcp::skill_folder() else {
        return Installed::No;
    };
    match redpen_mcp::skill_is_current(&folder) {
        None => Installed::No,
        Some(true) => Installed::Current,
        Some(false) => Installed::Other(t!("from another version of Red Pen").into_owned()),
    }
}

/// Links `redpen` in `~/.local/bin` to this binary, and says how it went, with what to do if the shell won't find it
/// there. Runs the login shell to ask its PATH, so it's for a background thread.
pub fn install_command() -> anyhow::Result<String> {
    let home = home().context("there's no home folder to install it in")?;
    let binary = std::env::current_exe().context("Red Pen can't tell where it is")?;
    let folder = cli::default_folder(&home);
    let at = tilde(&folder.join(cli::NAME), &home);
    let mut said = match cli::link(&binary, &folder)? {
        Linked::Made => t!("Installed redpen at %{at}.", at = at),
        Linked::Already => t!("redpen at %{at} already runs this Red Pen.", at = at),
        Linked::Moved(was) => t!(
            "redpen at %{at} ran %{was}; it runs this Red Pen now.",
            at = at,
            was = was.display()
        ),
    }
    .into_owned();
    // An app is launched with a PATH of its own, so it's the login shell that says what a terminal will find.
    if let Some(path) = login_path()
        && !cli::on_path(&folder, &path)
    {
        said.push_str("\n\n");
        said.push_str(&t!(
            "%{folder} isn't on your shell's PATH yet, so add it: %{how}",
            folder = tilde(&folder, &home),
            how = add_to_path()
        ));
    }
    Ok(said)
}

/// Installs the skill where Claude Code finds it, and says how it went.
pub fn install_skill() -> anyhow::Result<String> {
    let folder = redpen_mcp::skill_folder().context("there's no home folder to install it in")?;
    let mut said = redpen_mcp::install_skill(&folder).map_err(anyhow::Error::msg)?;
    if command_status() == Installed::No {
        said.push_str("\n\n");
        said.push_str(&t!("The skill runs redpen, so install the command too."));
    }
    Ok(said)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `path`, with the home folder written `~`, as it would be typed.
fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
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
    let name = shell.rsplit('/').next().unwrap_or_default();
    match name {
        "fish" => "fish_add_path ~/.local/bin".to_string(),
        "bash" => "echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.bash_profile".to_string(),
        _ => "echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.zshrc".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::tilde;

    #[test]
    fn a_path_in_the_home_folder_is_written_from_the_tilde() {
        let home = Path::new("/Users/sam");
        assert_eq!(
            tilde(Path::new("/Users/sam/.local/bin"), home),
            "~/.local/bin"
        );
        assert_eq!(tilde(Path::new("/opt/bin"), home), "/opt/bin");
    }
}
