//! House notes kept as files in a repository (`redpen_core::house`): reading them at a pull request's head commit,
//! and proposing a new one as a pull request that adds its file.

use anyhow::Context as _;
use redpen_core::house::{self, FOLDER, HouseNote};
use redpen_core::{Account, Forge, Pull};
use serde_json::{Value, json};

use crate::{call, call_json, github, token};

/// Where the Account's API is, and how a request to it signs in.
fn api(account: &Account, token: &str) -> (String, String) {
    match account.forge {
        Forge::GitHub => (github::rest(&account.host), format!("bearer {token}")),
        Forge::Forgejo | Forge::Gitea => (
            format!("https://{}/api/v1", account.host),
            format!("token {token}"),
        ),
    }
}

/// The House notes in `pull`'s repository as its head commit has them, which includes any the pull request adds. A
/// repository without the folder has none.
pub fn house_notes(account: &Account, pull: &Pull) -> anyhow::Result<Vec<HouseNote>> {
    let token = token::get(account)?;
    let (base, auth) = api(account, &token);
    let listing = format!(
        "{base}/repos/{}/contents/{FOLDER}?ref={}",
        pull.repo, pull.head
    );
    let (status, text) = call("GET", &listing, &auth, "application/json", None)?;
    if status == 404 {
        return Ok(vec![]);
    }
    anyhow::ensure!(
        (200..300).contains(&status),
        "{} didn't list {FOLDER}: {status}",
        account.host
    );
    let entries: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
    let mut notes = vec![];
    for entry in entries {
        let (Some(path), Some("file")) = (
            entry.get("path").and_then(Value::as_str),
            entry.get("type").and_then(Value::as_str),
        ) else {
            continue;
        };
        if !path.ends_with(".md") {
            continue;
        }
        let raw = match account.forge {
            Forge::GitHub => format!(
                "{base}/repos/{}/contents/{path}?ref={}",
                pull.repo, pull.head
            ),
            Forge::Forgejo | Forge::Gitea => {
                format!("{base}/repos/{}/raw/{path}?ref={}", pull.repo, pull.head)
            }
        };
        let (status, text) = call("GET", &raw, &auth, "application/vnd.github.raw", None)?;
        // A file that isn't a House note, such as a README, is passed over.
        if (200..300).contains(&status)
            && let Some(note) = house::read(path, &text)
        {
            notes.push(note);
        }
    }
    Ok(notes)
}

/// Proposes `note` to `pull`'s repository: a branch from its default branch adding the note's file, and a pull
/// request to merge it, whose address it says.
pub fn propose_house_note(
    account: &Account,
    pull: &Pull,
    note: &HouseNote,
) -> anyhow::Result<String> {
    let token = token::get(account)?;
    let (base, auth) = api(account, &token);
    let repo = &pull.repo;
    let about = call_json("GET", &format!("{base}/repos/{repo}"), &auth, None)
        .with_context(|| format!("{repo} couldn't be read"))?;
    let default = about
        .get("default_branch")
        .and_then(Value::as_str)
        .unwrap_or("main")
        .to_string();
    let stem = note
        .file
        .rsplit('/')
        .next()
        .unwrap_or("note.md")
        .trim_end_matches(".md");
    let branch = format!("house-note/{stem}-{}", jiff::Timestamp::now().as_second());
    let content = base64(house::write(note).as_bytes());
    let message = format!("Add a House note on {}", note.path);
    match account.forge {
        Forge::GitHub => {
            let head = call_json(
                "GET",
                &format!("{base}/repos/{repo}/git/ref/heads/{default}"),
                &auth,
                None,
            )
            .context("the default branch couldn't be read")?;
            let sha = head
                .pointer("/object/sha")
                .and_then(Value::as_str)
                .context("the default branch has no commit")?;
            call_json(
                "POST",
                &format!("{base}/repos/{repo}/git/refs"),
                &auth,
                Some(&json!({"ref": format!("refs/heads/{branch}"), "sha": sha})),
            )
            .context("the branch couldn't be made")?;
            call_json(
                "PUT",
                &format!("{base}/repos/{repo}/contents/{}", note.file),
                &auth,
                Some(&json!({"message": message, "content": content, "branch": branch})),
            )
            .context("the note's file couldn't be added")?;
        }
        // Forgejo and Gitea make the branch and add the file in one.
        Forge::Forgejo | Forge::Gitea => {
            call_json(
                "POST",
                &format!("{base}/repos/{repo}/contents/{}", note.file),
                &auth,
                Some(&json!({
                    "message": message,
                    "content": content,
                    "branch": default,
                    "new_branch": branch,
                })),
            )
            .context("the note's file couldn't be added")?;
        }
    }
    let opened = call_json(
        "POST",
        &format!("{base}/repos/{repo}/pulls"),
        &auth,
        Some(&json!({
            "title": message,
            "head": branch,
            "base": default,
            "body": format!(
                "A House note, proposed from Red Pen: what the team knows about this code, for every pull request \
                 that touches it. Merging it makes it the team's.\n\n> {}",
                note.body.replace('\n', "\n> ")
            ),
        })),
    )
    .context("the pull request couldn't be opened")?;
    Ok(opened
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string())
}

/// `bytes` in standard Base64, as the contents APIs take a file.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                text.push(ALPHABET[(n >> shift & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn a_file_is_sent_in_base64_padded_to_whole_groups() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"---\npath: a\n"), "LS0tCnBhdGg6IGEK");
    }
}
