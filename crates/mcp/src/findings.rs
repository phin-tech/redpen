//! What a specialist reports in a review that several make at once. It can read the pull request and say what's
//! wrong, but it writes no notes: each problem it can show goes to a file of its own as a line of JSON, with
//! `report_finding`. When they've all finished, a collector reads every file, merges what's the same, checks what's
//! left and posts the notes. So no one agent's notes are another's to read, and the notes that reach the diff have
//! been looked at once more, by one reader that has them all.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Where `report_finding` writes, when this process is a specialist's: the file named by `REDPEN_FINDINGS`.
pub(crate) fn file() -> Option<PathBuf> {
    std::env::var_os("REDPEN_FINDINGS")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

/// The tools that write what the person sees, which a specialist doesn't have: it reports instead.
pub(crate) const WRITES: [&str; 9] = [
    "open_with",
    "add_note",
    "suggest_change",
    "start_tour",
    "set_tour_diagram",
    "tour_reply",
    "draft_reply",
    "resolve_note",
    "propose_resolution",
];

/// The tool a specialist reports with.
pub(crate) fn tool() -> Value {
    json!({
        "name": "report_finding",
        "description": "Reports one problem you can show in this change, to the collector that reads every specialist's \
            reports, merges what's the same and posts the notes. You can't write notes yourself. Report each problem \
            once, with the input or state that breaks it and what goes wrong at which line, and the lines you read that \
            show it, quoted as a tool printed them. Report a problem you think is real even if one fact you couldn't \
            read would decide it: give it confidence 0.6 and end the failure with `Not shown: <that fact>`. Report \
            nothing you can't tie to a line.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "The file, as the diff names it." },
                "start": { "type": "integer", "description": "The first line, by the diff's numbering." },
                "end": { "type": "integer", "description": "The last line; the first if left out." },
                "priority": { "type": "string", "enum": ["P0", "P1", "P2"], "description": "P0 it breaks badly or is unsafe, P1 it's wrong in a case that happens, P2 an edge case or a weak spot." },
                "title": { "type": "string", "description": "A few words: what's wrong." },
                "failure": { "type": "string", "description": "The input or state, what goes wrong and where, and the fix in a sentence." },
                "evidence": { "type": "string", "description": "path:line \"text\" for each line you read that shows it." },
                "confidence": { "type": "number", "description": "0 to 1: 0.6 if one fact you couldn't read would decide it, else 0.8 or more." },
            },
            "required": ["path", "start", "priority", "title", "failure"],
        },
    })
}

/// Keeps one finding in `file`, from `by`, and says what was kept.
pub(crate) fn report(file: &Path, by: &str, arguments: &Value) -> Result<String, String> {
    let text = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let path = text("path").ok_or("Which file? Give its path as the diff names it.")?;
    let title = text("title").ok_or("Give the problem a title.")?;
    let failure = text("failure").ok_or("Say what goes wrong, and where.")?;
    let priority = text("priority")
        .filter(|priority| ["P0", "P1", "P2"].contains(priority))
        .ok_or("Give a priority: P0, P1 or P2.")?;
    let start = arguments
        .get("start")
        .and_then(Value::as_u64)
        .filter(|line| *line > 0)
        .ok_or("Which line? Give its number in the diff.")?;
    let end = arguments
        .get("end")
        .and_then(Value::as_u64)
        .filter(|line| *line >= start)
        .unwrap_or(start);
    let confidence = arguments
        .get("confidence")
        .and_then(Value::as_f64)
        .unwrap_or(0.8)
        .clamp(0.0, 1.0);
    let line = json!({
        "by": by,
        "priority": priority,
        "path": path,
        "start": start,
        "end": end,
        "title": title,
        "failure": failure,
        "evidence": text("evidence").unwrap_or(""),
        "confidence": confidence,
    });
    let mut kept = OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .map_err(|error| format!("{}: {error}", file.display()))?;
    // One write, so lines from two reports never mix.
    kept.write_all(format!("{line}\n").as_bytes())
        .map_err(|error| error.to_string())?;
    Ok(format!(
        "Reported {priority} at {path}:{start}: {title}. The collector will read it."
    ))
}

/// Every finding in `file`, oldest first. A file that isn't there has none, and a line that isn't a finding is left
/// out.
pub(crate) fn read(file: &Path) -> Vec<Value> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|finding| finding.get("path").is_some() && finding.get("title").is_some())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{read, report};
    use serde_json::json;

    fn file(name: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("findings-{name}-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn a_reported_finding_is_kept_with_who_reported_it() {
        let path = file("kept");
        let said = report(
            &path,
            "oh-my-pi · concurrency",
            &json!({"path": "src/a.rs", "start": 10, "priority": "P1", "title": "Races", "failure": "Two callers…"}),
        )
        .unwrap();
        assert!(said.contains("P1") && said.contains("src/a.rs:10"));
        let all = read(&path);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0]["by"], "oh-my-pi · concurrency");
        assert_eq!(all[0]["end"], 10, "the end is the start when it's left out");
        assert_eq!(all[0]["confidence"], 0.8);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_finding_that_says_too_little_is_refused_and_not_kept() {
        let path = file("refused");
        for arguments in [
            json!({"start": 1, "priority": "P1", "title": "t", "failure": "f"}),
            json!({"path": "a", "start": 1, "priority": "P9", "title": "t", "failure": "f"}),
            json!({"path": "a", "priority": "P1", "title": "t", "failure": "f"}),
            json!({"path": "a", "start": 1, "priority": "P1", "failure": "f"}),
        ] {
            assert!(report(&path, "x", &arguments).is_err(), "{arguments}");
        }
        assert!(read(&path).is_empty());
    }

    #[test]
    fn what_is_not_a_finding_is_left_out_when_reading() {
        let path = file("read");
        std::fs::write(
            &path,
            "not json\n{\"path\":\"a\",\"title\":\"t\"}\n{\"x\":1}\n",
        )
        .unwrap();
        assert_eq!(read(&path).len(), 1);
        let _ = std::fs::remove_file(&path);
    }
}
