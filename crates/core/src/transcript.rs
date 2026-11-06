//! The Agent panel's conversations, kept between runs: a file for each pull request, a line of JSON for each thing
//! said, so they can be read, searched or deleted by hand. The file also keeps the agent's session id, so the agent
//! picks up where it left off, as well as showing what was said.
//!
//! Lines are only ever added. A crash midway through one leaves half a line at the end, which reading skips, so
//! nothing before it is lost.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::AgentKind;

/// One line of a conversation's file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Entry {
    /// The agent's session from here on: a conversation that changes agent starts a new one.
    Session {
        agent: AgentKind,
        id: String,
    },
    You(String),
    Agent(String),
    Tool {
        name: String,
        input: String,
    },
    Failed(String),
}

/// The file in `folder` for the conversation about `pull` (`owner/repo#number`), or about no pull request.
pub fn file(folder: &Path, pull: Option<&str>) -> PathBuf {
    let Some(pull) = pull else {
        return folder.join("none.jsonl");
    };
    // A folder for each owner. Whatever a name holds, the file stays inside `folder`.
    let mut path = folder.to_path_buf();
    let parts: Vec<&str> = pull.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        let safe: String = part
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || "-_.#".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let safe = if safe.trim_matches('.').is_empty() {
            "_".to_string()
        } else {
            safe
        };
        if index + 1 == parts.len() {
            path.push(format!("{safe}.jsonl"));
        } else {
            path.push(safe);
        }
    }
    path
}

/// What's kept in `path`, oldest first; nothing if there's no file yet.
pub fn read(path: &Path) -> io::Result<Vec<Entry>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error),
    };
    Ok(text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect())
}

/// Adds `entries` to the end of `path`, making it and its folder if they're missing.
pub fn append(path: &Path, entries: &[Entry]) -> io::Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut text = String::new();
    for entry in entries {
        text.push_str(&serde_json::to_string(entry).map_err(io::Error::other)?);
        text.push('\n');
    }
    // One write, so a line is never split between two.
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// Puts `path` aside, named for `now`, so the next message starts a new conversation and the old one is still there.
pub fn put_aside(path: &Path, now: Timestamp) -> io::Result<()> {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let aside = path.with_file_name(format!("{stem} {}.jsonl", now.as_second()));
    match fs::rename(path, aside) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// The agent's session, from the last line that says one.
pub fn session(entries: &[Entry]) -> Option<(AgentKind, String)> {
    entries.iter().rev().find_map(|entry| match entry {
        Entry::Session { agent, id } => Some((*agent, id.clone())),
        _ => None,
    })
}

/// What was said, for an agent that can't pick up its own session: the last of the conversation, as text.
pub fn recap(entries: &[Entry], most: usize) -> String {
    let said: Vec<String> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::You(text) => Some(format!("User: {text}")),
            Entry::Agent(text) => Some(format!("You: {text}")),
            _ => None,
        })
        .collect();
    said[said.len().saturating_sub(most)..].join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::{Entry, append, file, put_aside, read, recap, session};
    use crate::AgentKind;
    use std::path::Path;

    #[test]
    fn each_pull_request_has_a_file_in_its_owners_folder_and_none_reaches_outside() {
        let folder = Path::new("/c");
        assert_eq!(
            file(folder, Some("acme/api#12")),
            Path::new("/c/acme/api#12.jsonl")
        );
        assert_eq!(file(folder, None), Path::new("/c/none.jsonl"));
        assert_eq!(
            file(folder, Some("../../etc#1")),
            Path::new("/c/_/_/etc#1.jsonl")
        );
    }

    #[test]
    fn a_conversation_is_kept_line_by_line_and_read_back_with_its_session() {
        let folder = std::env::temp_dir().join(format!("redpen-transcript-{}", std::process::id()));
        let path = file(&folder, Some("acme/api#12"));
        let said = [
            Entry::Session {
                agent: AgentKind::Claude,
                id: "s1".into(),
            },
            Entry::You("What does this change?".into()),
            Entry::Tool {
                name: "diff".into(),
                input: "acme/api#12".into(),
            },
            Entry::Agent("It moves the pool onto tokio.".into()),
        ];
        append(&path, &said[..2]).unwrap();
        append(&path, &said[2..]).unwrap();
        // Half a line, from a crash, is skipped.
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .map(|mut file| std::io::Write::write_all(&mut file, b"{\"you\":\"half"))
            .unwrap()
            .unwrap();
        let read_back = read(&path).unwrap();
        assert_eq!(read_back, said);
        assert_eq!(session(&read_back), Some((AgentKind::Claude, "s1".into())));
        insta::assert_snapshot!(recap(&read_back, 10), @r"
        User: What does this change?

        You: It moves the pool onto tokio.
        ");
        // Put aside, it's no longer read as the conversation, but it's still there.
        put_aside(&path, "2026-11-06T09:00:00Z".parse().unwrap()).unwrap();
        assert_eq!(read(&path).unwrap(), []);
        assert!(path.with_file_name("api#12 1793955600.jsonl").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
