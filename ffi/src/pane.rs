//! `redpen pane …`: what a review drawn outside the app, such as the Herdr mod's tab, reads and writes. It makes the
//! same calls the app makes on Local Changes, so a note or a round from there is one from the app.

use serde_json::{Value, json};

use redpen_core::notes::{self, Side};

use crate::review::{NoteInk, ReviewVerdict};
use crate::{Core, LocalChanges};

const USAGE: &str = "Usage: redpen pane state <folder>
       redpen pane note <folder> <path> <line> old|new <text>
       redpen pane include <id> on|off
       redpen pane resolve <id>
       redpen pane send <folder> approve|changes [summary]";

/// Answers `redpen pane …` with JSON; `words` are those after `pane`.
pub fn run(core: &Core, words: &[String]) -> Result<String, String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let answer = match words.as_slice() {
        ["state", folder] => state(core, folder)?,
        ["note", folder, path, line, side @ ("old" | "new"), body] => {
            let line = line.parse().map_err(|_| format!("{line} isn't a line."))?;
            note(core, folder, path, line, *side == "old", body)?
        }
        ["include", id, on @ ("on" | "off")] => {
            core.promote_note(number(id)?, *on == "on").map_err(said)?;
            json!({})
        }
        ["resolve", id] => {
            core.resolve_note(number(id)?, true).map_err(said)?;
            json!({})
        }
        ["send", folder, verdict @ ("approve" | "changes"), rest @ ..] => {
            let verdict = if *verdict == "approve" {
                ReviewVerdict::Approve
            } else {
                ReviewVerdict::RequestChanges
            };
            send(core, folder, verdict, &rest.join(" "))?
        }
        _ => return Err(USAGE.to_string()),
    };
    Ok(answer.to_string())
}

fn said(error: crate::FfiError) -> String {
    error.to_string()
}

fn number(id: &str) -> Result<i64, String> {
    id.parse().map_err(|_| format!("{id} isn't a note."))
}

fn read(core: &Core, folder: &str) -> Result<LocalChanges, String> {
    core.local_changes(folder.to_string()).map_err(said)
}

fn state(core: &Core, folder: &str) -> Result<Value, String> {
    let local = read(core, folder)?;
    let notes: Vec<Value> = core
        .load_notes(local.key.clone(), local.repo.clone(), local.patch.clone())
        .map_err(said)?
        .into_iter()
        .map(|note| {
            json!({
                "id": note.id, "path": note.path, "line": note.line, "oldSide": note.old_side,
                "ink": note.ink, "body": note.body, "by": note.by, "resolved": note.resolved,
                "included": note.promoted, "sent": note.posted,
            })
        })
        .collect();
    Ok(json!({
        "name": local.name, "base": local.base, "patch": local.patch, "notes": notes,
    }))
}

/// A note of yours on one line of the diff. It goes in the next round, as writing it here is asking for that.
fn note(
    core: &Core,
    folder: &str,
    path: &str,
    line: u32,
    old_side: bool,
    body: &str,
) -> Result<Value, String> {
    let local = read(core, folder)?;
    let side = if old_side { Side::Old } else { Side::New };
    let code = notes::lines_of(&local.patch, path, side)
        .into_iter()
        .find(|(number, _)| *number == line)
        .map(|(_, code)| code.to_string())
        .ok_or_else(|| format!("{path}:{line} isn't in the diff."))?;
    let id = core
        .write_note(
            local.key,
            local.repo,
            local.head,
            path.to_string(),
            line,
            old_side,
            code,
            NoteInk::Note,
            body.to_string(),
        )
        .map_err(said)?;
    core.promote_note(id, true).map_err(said)?;
    Ok(json!({ "id": id }))
}

fn send(core: &Core, folder: &str, verdict: ReviewVerdict, summary: &str) -> Result<Value, String> {
    let local = read(core, folder)?;
    let id = core
        .send_round(
            folder.to_string(),
            local.key,
            local.patch,
            summary.to_string(),
            verdict,
        )
        .map_err(said)?;
    Ok(json!({ "round": id }))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use redpen_mcp::Polled;

    use super::*;
    use crate::hooks::scratch_core;

    fn git(folder: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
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

    fn ask(core: &Core, words: &[&str]) -> Result<Value, String> {
        let words: Vec<String> = words.iter().map(ToString::to_string).collect();
        run(core, &words).map(|text| serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn a_note_written_from_the_pane_goes_to_the_agent_in_the_round_sent_from_it() {
        let core = scratch_core("pane-round", "");
        let folder = core.folder.join("clones/pool");
        std::fs::create_dir_all(&folder).unwrap();
        git(&folder, &["init", "-q", "-b", "main"]);
        git(
            &folder,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/pool.git",
            ],
        );
        std::fs::write(folder.join("pool.rs"), "fn run() {}\n").unwrap();
        git(&folder, &["add", "."]);
        git(&folder, &["commit", "-qm", "a"]);
        git(&folder, &["checkout", "-qb", "lease"]);
        // Left uncommitted, as an agent's work often is.
        std::fs::write(folder.join("pool.rs"), "fn run() {\n    lease();\n}\n").unwrap();
        let name = folder.display().to_string();

        let id = ask(
            &core,
            &["note", &name, "pool.rs", "2", "new", "Never released."],
        )
        .unwrap()["id"]
            .as_i64()
            .unwrap();
        let state = ask(&core, &["state", &name]).unwrap();
        assert!(state["patch"].as_str().unwrap().contains("+    lease();"));
        assert_eq!(state["notes"][0]["id"], id);
        assert_eq!(state["notes"][0]["included"], true);

        ask(&core, &["send", &name, "changes", "Release", "it."]).unwrap();
        let Polled::Round(round) = redpen_mcp::poll(
            &core.database(),
            &folder,
            Some(Duration::ZERO),
            Duration::ZERO,
        )
        .unwrap() else {
            panic!("no round was waiting");
        };
        let text = format!("{round:?}");
        assert!(
            text.contains("Release it.") && text.contains("Never released."),
            "{text}"
        );
        assert_eq!(
            ask(&core, &["state", &name]).unwrap()["notes"][0]["sent"],
            true
        );

        ask(&core, &["include", &id.to_string(), "off"]).unwrap_err();
        ask(&core, &["resolve", &id.to_string()]).unwrap();
        assert_eq!(
            ask(&core, &["state", &name]).unwrap()["notes"][0]["resolved"],
            true
        );
        assert!(ask(&core, &["note", &name, "pool.rs", "99", "new", "x"]).is_err());
        assert!(
            ask(&core, &["send", &name, "maybe"])
                .unwrap_err()
                .starts_with("Usage")
        );
    }
}
