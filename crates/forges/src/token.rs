//! Where each Account's token comes from: the Keychain, or `gh`.

use std::process::Command;

use anyhow::{Context as _, bail};
use redpen_core::{Account, TokenSource};
use security_framework::passwords::{get_generic_password, set_generic_password};

/// The Keychain service Red Pen's tokens are filed under.
const SERVICE: &str = "Red Pen";

/// The Keychain account a token is filed under: `login@host`.
fn keychain_name(host: &str, login: &str) -> String {
    format!("{login}@{host}")
}

pub fn get(account: &Account) -> anyhow::Result<String> {
    match account.token {
        TokenSource::Gh => gh(&account.host),
        TokenSource::Keychain => {
            let bytes =
                get_generic_password(SERVICE, &keychain_name(&account.host, &account.login))
                    .with_context(|| {
                        format!(
                            "no token in the Keychain for {}@{}",
                            account.login, account.host
                        )
                    })?;
            Ok(String::from_utf8(bytes)?.trim().to_string())
        }
    }
}

/// Files a token pasted into Settings.
pub fn save(host: &str, login: &str, token: &str) -> anyhow::Result<()> {
    set_generic_password(
        SERVICE,
        &keychain_name(host, login),
        token.trim().as_bytes(),
    )?;
    Ok(())
}

/// The token `gh` is signed in with on `host`.
pub fn gh(host: &str) -> anyhow::Result<String> {
    let output = Command::new(gh_path())
        .args(["auth", "token", "--hostname", host])
        .output()
        .context("gh isn't installed")?;
    if !output.status.success() {
        bail!("gh isn't signed in to {host}");
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

/// `gh`, wherever Homebrew put it: an app opened from Finder doesn't get the shell's PATH.
fn gh_path() -> &'static str {
    ["/opt/homebrew/bin/gh", "/usr/local/bin/gh"]
        .into_iter()
        .find(|path| std::path::Path::new(path).exists())
        .unwrap_or("gh")
}
