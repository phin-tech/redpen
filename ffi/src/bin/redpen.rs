//! Bundled `redpen` CLI and MCP server for Red Pen Native (`Contents/Helpers/redpen`).
//!
//! Wraps `redpen_mcp` so every standard Red Pen command and MCP tool works standalone, and extends it with:
//! - Live review heartbeats (`Agent listening` in Red Pen Native) on `wait_for_round`, `wait_for_plan_review`, and `poll`
//! - `open_local` / `redpen open [folder]` to focus Local Changes in Red Pen Native
//! - `local_diff` so MCP agents can inspect Local Changes diffs directly
//! - Full Plan Review tools (`open_plan`, `update_plan`, `list_plan_notes`, `add_plan_note`, `reply_plan_note`,
//!   `resolve_plan_note`, `wait_for_plan_review`) and `redpen plan <file> [--wait] [--json]`
//! - `redpen doctor` to verify CLI, skills, database, and MCP health.

use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use redpen_core::database::Database;
use redpen_core::local::Checkout;
use redpen_ffi::live::{self, ListenerGuard};
use redpen_ffi::{NoteInk, ReviewVerdict};
use serde_json::{Value, json};

const SKILL_TEMPLATE: &str = include_str!("skill.md");
const MAX_WAIT_SECS: u64 = 110;
const DEFAULT_WAIT_SECS: u64 = 90;

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let code = run(&words);
    std::process::exit(code);
}

fn data_folder() -> Result<PathBuf, String> {
    if let Ok(named) = std::env::var("REDPEN_DATA")
        && !named.trim().is_empty()
    {
        return Ok(PathBuf::from(named));
    }
    if let Ok(settings) = std::env::var("REDPEN_SETTINGS")
        && !settings.trim().is_empty()
        && let Some(parent) = Path::new(&settings).parent()
    {
        return Ok(parent.to_path_buf());
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "no home folder to find Red Pen's data in".to_string())?;
    Ok(home.join(".config/redpen"))
}

fn open_database(folder: &Path) -> Result<Database, String> {
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("couldn't create {}: {e}", folder.display()))?;
    Database::open(&folder.join("data.sqlite")).map_err(|e| format!("Red Pen: {e}"))
}

fn configure_open_with(folder: &Path) {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let bin = home.join("Library/Caches/tech.phin.redpen/agent/bin");
        redpen_mcp::configure_open_with(folder.join("settings.toml"), bin);
    }
}

fn agent_label() -> String {
    std::env::var("REDPEN_AGENT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Agent".to_string())
}

fn skill_text() -> String {
    SKILL_TEMPLATE.replace("{version}", redpen_core::VERSION)
}

fn run(words: &[String]) -> i32 {
    let first = words.first().map(String::as_str);
    match first {
        None | Some("help") | Some("--help") | Some("-h") => {
            println!(
                "{}\n\nRed Pen Native extras:\n  open [folder]            focuses Local Changes in Red Pen Native\n  plan <file|-> [--title T] [--id ID] [--wait] [--timeout S] [--json]\n                           opens a Markdown plan in Red Pen Native (and waits for review with --wait)\n  hook exit-plan           Claude Code ExitPlanMode hook entry point (reads hook JSON on stdin)\n  hook install             installs the ExitPlanMode hook into ~/.claude/settings.json\n  pane state <folder>      prints Local Changes and their notes as JSON, for a review drawn outside the app\n  pane note <folder> <path> <line> old|new <text>\n                           writes a note on a line of them\n  pane include <id> on|off puts a note in the next round, or leaves it out\n  pane resolve <id>        resolves a note\n  pane send <folder> approve|changes [summary]\n                           sends the round to the agent waiting for it\n  doctor                   checks CLI link, PATH, skills, database, and MCP handshake",
                redpen_mcp::USAGE
            );
            0
        }
        Some("--version") | Some("-V") => {
            println!("redpen {} (Red Pen Native)", redpen_core::VERSION);
            0
        }
        Some("skill") => answered(skill_command(words).map(|text| (text, 0))),
        Some("doctor") => run_doctor(),
        Some("open") => answered(open_command(words).map(|text| (text, 0))),
        Some("pane") => answered(data_folder().and_then(|folder| {
            let core =
                redpen_ffi::Core::open(folder.display().to_string()).map_err(|e| e.to_string())?;
            redpen_ffi::pane::run(&core, &words[1..]).map(|text| (text, 0))
        })),
        Some("hook") => match data_folder() {
            Ok(folder) => answered(hook_command(&folder, words)),
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
        Some("plan") => match data_folder() {
            Ok(folder) => answered(plan_command(&folder, words)),
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
        Some("mcp") => match data_folder().and_then(|f| {
            configure_open_with(&f);
            open_database(&f).map(|db| (f, db))
        }) {
            Ok((folder, database)) => {
                match serve_mcp(&folder, &database, io::stdin().lock(), io::stdout().lock()) {
                    Ok(()) => 0,
                    Err(error) => {
                        eprintln!("Red Pen: {error}");
                        1
                    }
                }
            }
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
        Some("poll") => match data_folder().and_then(|f| {
            configure_open_with(&f);
            open_database(&f).map(|db| (f, db))
        }) {
            Ok((folder, database)) => answered(poll_with_heartbeat(&folder, &database, words)),
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
        Some("track") => match data_folder().and_then(|f| {
            configure_open_with(&f);
            open_database(&f)
        }) {
            Ok(database) => answered(redpen_mcp::track_command(&database, words)),
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
        Some("review") => match data_folder().and_then(|f| {
            configure_open_with(&f);
            open_database(&f).map(|db| (f, db))
        }) {
            Ok((folder, database)) => {
                let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
                    eprintln!("Red Pen: no home folder for the agent to work in");
                    return 1;
                };
                let Ok(binary) = std::env::current_exe() else {
                    eprintln!("Red Pen: couldn't locate current executable");
                    return 1;
                };
                let reviewer = redpen_mcp::Reviewer {
                    settings: redpen_core::Settings::load(&folder.join("settings.toml")),
                    binary,
                    folder: home.join("Library/Caches/tech.phin.redpen/agent"),
                    conversations: Some(folder.join("conversations")),
                    stop: Arc::default(),
                };
                answered(redpen_mcp::review_command(
                    &database,
                    &reviewer,
                    words,
                    |doing| eprintln!("{doing}"),
                ))
            }
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
        Some(_) => match data_folder().and_then(|f| {
            configure_open_with(&f);
            open_database(&f)
        }) {
            Ok(database) => answered(redpen_mcp::command(&database, words).map(|text| (text, 0))),
            Err(why) => {
                eprintln!("{why}");
                1
            }
        },
    }
}

fn answered(answer: Result<(String, i32), String>) -> i32 {
    match answer {
        Ok((text, status)) => {
            if !text.is_empty() {
                println!("{text}");
            }
            status
        }
        Err(why) => {
            eprintln!("{why}");
            1
        }
    }
}

// MARK: URL opening (`redpen-native:...`)

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn open_url(url: &str) -> Result<(), String> {
    if std::env::var("REDPEN_NO_OPEN").as_deref() == Ok("1") {
        return Ok(());
    }
    let status = Command::new("/usr/bin/open")
        .arg(url)
        .status()
        .map_err(|e| format!("couldn't run open: {e}"))?;
    if !status.success() {
        return Err(format!("open {url} failed with {status}"));
    }
    Ok(())
}

fn open_command(words: &[String]) -> Result<String, String> {
    let target = words.get(1).map(String::as_str).unwrap_or(".");
    let checkout = Checkout::open(Path::new(target)).map_err(|e| e.to_string())?;
    let path = checkout.root.display().to_string();
    let url = format!("redpen-native:local/{}", percent_encode(&path));
    open_url(&url)?;
    Ok(format!(
        "Opened {} ({}) in Red Pen Native.",
        path, checkout.branch
    ))
}

// MARK: `redpen poll` with live heartbeat

fn poll_with_heartbeat(
    data_folder: &Path,
    database: &Database,
    words: &[String],
) -> Result<(String, i32), String> {
    // Parse target folder just as `redpen_mcp::poll_command` does, so we know which branch key to heartbeat.
    let mut folder = PathBuf::from(".");
    let mut rest = words.iter().skip(1);
    while let Some(word) = rest.next() {
        if word == "--timeout" {
            let _ = rest.next();
        } else {
            folder = PathBuf::from(word);
        }
    }
    let checkout = Checkout::open(&folder).map_err(|e| e.to_string())?;
    let key = checkout.key();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let data_bg = data_folder.to_path_buf();
    let agent = agent_label();
    let heartbeat = std::thread::spawn(move || {
        let guard = ListenerGuard::start(&data_bg, &key, &agent);
        while !stop_bg.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            if !stop_bg.load(Ordering::Relaxed) {
                guard.refresh();
            }
        }
    });
    let result = redpen_mcp::poll_command(database, words);
    stop.store(true, Ordering::Relaxed);
    let _ = heartbeat.join();
    result
}

// MARK: `redpen plan` CLI

fn plan_command(data_folder: &Path, words: &[String]) -> Result<(String, i32), String> {
    let mut file: Option<String> = None;
    let mut title: Option<String> = None;
    let mut id: Option<String> = None;
    let mut wait = false;
    let mut as_json = false;
    let mut timeout: Option<Duration> = None;

    let mut iter = words.iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--title" => {
                title = Some(iter.next().ok_or("--title needs a value")?.clone());
            }
            "--id" => {
                id = Some(iter.next().ok_or("--id needs a value")?.clone());
            }
            "--wait" | "--gate" => wait = true,
            "--json" => as_json = true,
            "--timeout" => {
                let secs: u64 = iter
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or("--timeout takes a number of seconds")?;
                timeout = Some(Duration::from_secs(secs));
            }
            other if other.starts_with('-') && other != "-" => {
                return Err(format!("Unknown flag {other}."));
            }
            other => file = Some(other.to_string()),
        }
    }

    let source = file.ok_or(
        "Usage: redpen plan <file|-> [--title T] [--id ID] [--wait] [--timeout S] [--json]",
    )?;
    let (markdown, file_path, folder, default_title) = if source == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("couldn't read stdin: {e}"))?;
        let heading = buf
            .lines()
            .find_map(|l| l.strip_prefix("# ").map(str::trim))
            .filter(|s| !s.is_empty())
            .unwrap_or("Plan")
            .to_string();
        let cwd = std::env::current_dir()
            .ok()
            .map(|p| p.display().to_string());
        (buf, None, cwd, heading)
    } else {
        let path = PathBuf::from(&source);
        let abs = std::fs::canonicalize(&path).unwrap_or(path);
        let buf = std::fs::read_to_string(&abs)
            .map_err(|e| format!("couldn't read {}: {e}", abs.display()))?;
        let heading = buf
            .lines()
            .find_map(|l| l.strip_prefix("# ").map(str::trim))
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                abs.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Plan")
                    .to_string()
            });
        let parent = abs.parent().map(|p| p.display().to_string());
        (buf, Some(abs.display().to_string()), parent, heading)
    };

    let plan = live::upsert_plan(
        data_folder,
        id.as_deref(),
        title.as_deref().unwrap_or(&default_title),
        &markdown,
        file_path.as_deref(),
        folder.as_deref(),
    )
    .map_err(|e| e.to_string())?;

    let url = format!("redpen-native:plan/{}", percent_encode(&plan.id));
    let _ = open_url(&url);

    if !wait {
        if as_json {
            let out = json!({ "plan_id": plan.id, "title": plan.title, "revision": plan.revision });
            return Ok((out.to_string(), 0));
        }
        return Ok((
            format!(
                "Opened plan \"{}\" (id: {}, rev {}) in Red Pen Native.",
                plan.title, plan.id, plan.revision
            ),
            0,
        ));
    }

    match wait_plan_round(data_folder, &plan.id, timeout)? {
        Some(round) => {
            let decision = match round.verdict() {
                ReviewVerdict::Approve => "approved",
                ReviewVerdict::RequestChanges => "changes",
                ReviewVerdict::Comment => "commented",
            };
            if as_json {
                let out = json!({
                    "decision": decision,
                    "plan_id": plan.id,
                    "round_id": round.id,
                    "summary": round.summary,
                    "feedback": round.text,
                });
                return Ok((out.to_string(), 0));
            }
            let exit = if round.verdict() == ReviewVerdict::Approve {
                3
            } else {
                0
            };
            Ok((round.text, exit))
        }
        None => {
            if as_json {
                let out = json!({ "decision": "timed_out", "plan_id": plan.id });
                return Ok((out.to_string(), 2));
            }
            Ok((
                "No review round was sent before the time ran out.".into(),
                2,
            ))
        }
    }
}

fn wait_plan_round(
    data_folder: &Path,
    plan_id: &str,
    timeout: Option<Duration>,
) -> Result<Option<live::StoredPlanRound>, String> {
    let key = live::plan_listener_key(plan_id);
    let guard = ListenerGuard::start(data_folder, &key, &agent_label());
    let started = Instant::now();
    let mut last_refresh = Instant::now();
    loop {
        if let Some(round) =
            live::take_plan_round(data_folder, plan_id).map_err(|e| e.to_string())?
        {
            return Ok(Some(round));
        }
        if timeout.is_some_and(|t| started.elapsed() >= t) {
            return Ok(None);
        }
        if last_refresh.elapsed() >= Duration::from_secs(2) {
            guard.refresh();
            last_refresh = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

// MARK: Claude Code `ExitPlanMode` hook (`redpen hook exit-plan` / `redpen hook install`)

fn hook_command(data_folder: &Path, words: &[String]) -> Result<(String, i32), String> {
    match words.get(1).map(String::as_str) {
        Some("exit-plan") => hook_exit_plan(data_folder),
        Some("install") => hook_install().map(|msg| (msg, 0)),
        _ => Err("Usage: redpen hook <exit-plan|install>".into()),
    }
}

fn hook_exit_plan(data_folder: &Path) -> Result<(String, i32), String> {
    let mut raw = String::new();
    io::stdin()
        .read_to_string(&mut raw)
        .map_err(|e| format!("couldn't read hook JSON on stdin: {e}"))?;
    let input: Value = serde_json::from_str(raw.trim()).unwrap_or(Value::Null);
    let event = input
        .get("hook_event_name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let cwd = input.get("cwd").and_then(Value::as_str);

    let plan_file = input
        .pointer("/tool_input/plan_file")
        .or_else(|| input.get("plan_file"))
        .and_then(Value::as_str);
    let markdown = input
        .pointer("/tool_input/plan")
        .or_else(|| input.get("plan"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| plan_file.and_then(|fp| std::fs::read_to_string(fp).ok()))
        .unwrap_or_default();

    if markdown.trim().is_empty() {
        return Ok((String::new(), 0));
    }

    let title = markdown
        .lines()
        .find_map(|l| l.strip_prefix("# ").map(str::trim))
        .filter(|s| !s.is_empty())
        .unwrap_or("Claude Code Plan")
        .to_string();

    let session_id = input
        .get("session_id")
        .and_then(Value::as_str)
        .map(|s| format!("claude-plan-{}", &s[..s.len().min(12)]));

    let plan = live::upsert_plan(
        data_folder,
        session_id.as_deref(),
        &title,
        &markdown,
        plan_file,
        cwd,
    )
    .map_err(|e| e.to_string())?;

    let url = format!("redpen-native:plan/{}", percent_encode(&plan.id));
    let _ = open_url(&url);

    let Some(round) = wait_plan_round(data_folder, &plan.id, None)? else {
        return Ok((String::new(), 0));
    };

    let approved = round.verdict() == ReviewVerdict::Approve;
    let out = if event == "PermissionRequest" {
        if approved {
            json!({
                "hookSpecificOutput": {
                    "hookEventName": "PermissionRequest",
                    "decision": { "behavior": "allow" }
                }
            })
            .to_string()
        } else {
            json!({
                "hookSpecificOutput": {
                    "hookEventName": "PermissionRequest",
                    "decision": { "behavior": "deny", "message": round.text }
                }
            })
            .to_string()
        }
    } else if approved {
        String::new()
    } else {
        json!({ "decision": "block", "reason": round.text }).to_string()
    };
    Ok((out, 0))
}

fn hook_install() -> Result<String, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("no HOME folder found")?;
    let settings_path = home.join(".claude/settings.json");
    let mut root: Value = match std::fs::read_to_string(&settings_path) {
        Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
            .map_err(|e| format!("{} isn't valid JSON: {e}", settings_path.display()))?,
        _ => json!({}),
    };
    let command = std::env::current_exe()
        .ok()
        .map(|p| {
            let s = p.display().to_string();
            if s.contains(' ') {
                format!("\"{s}\" hook exit-plan")
            } else {
                format!("{s} hook exit-plan")
            }
        })
        .unwrap_or_else(|| "redpen hook exit-plan".into());

    let hooks = root
        .as_object_mut()
        .ok_or("~/.claude/settings.json must be a JSON object")?
        .entry("hooks")
        .or_insert_with(|| json!({}));
    let list = hooks
        .as_object_mut()
        .ok_or("hooks in ~/.claude/settings.json must be an object")?
        .entry("PermissionRequest")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("hooks.PermissionRequest must be an array")?;

    let entry = json!({
        "matcher": "ExitPlanMode",
        "hooks": [{
            "type": "command",
            "command": command,
            "timeout": 345600
        }]
    });

    if let Some(existing) = list
        .iter_mut()
        .find(|item| item.get("matcher").and_then(Value::as_str) == Some("ExitPlanMode"))
    {
        *existing = entry;
    } else {
        list.push(entry);
    }

    let bytes = serde_json::to_vec_pretty(&root).map_err(|e| e.to_string())?;
    redpen_core::write_atomically(&settings_path, &bytes)
        .map_err(|e| format!("couldn't write {}: {e}", settings_path.display()))?;
    Ok(format!(
        "Installed ExitPlanMode hook in {} (runs `{command}`).",
        settings_path.display()
    ))
}

// MARK: `redpen skill`

fn skill_command(words: &[String]) -> Result<String, String> {
    let text = skill_text();
    match words.get(1).map(String::as_str) {
        None => Ok(text),
        Some("install") => {
            let mut targets = vec![];
            match words.get(2).map(String::as_str) {
                Some("--all") | None => {
                    let home = std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .ok_or("There's no home folder to install the skill in; give a folder.")?;
                    targets.push(home.join(".claude/skills/redpen"));
                    targets.push(home.join(".agents/skills/redpen"));
                }
                Some(folder) => targets.push(PathBuf::from(folder)),
            }
            let mut lines = vec![];
            for folder in targets {
                let file = folder.join("SKILL.md");
                let was = std::fs::read_to_string(&file).ok();
                redpen_core::write_atomically(&file, text.as_bytes()).map_err(|e| {
                    format!("The skill couldn't be written to {}: {e}", file.display())
                })?;
                let line = match was {
                    None => format!("Installed the skill at {}.", file.display()),
                    Some(prev) if prev == text => {
                        format!("The skill at {} is up to date.", file.display())
                    }
                    Some(_) => format!("Updated the skill at {}.", file.display()),
                };
                lines.push(line);
            }
            Ok(lines.join("\n"))
        }
        Some(other) => Err(format!(
            "No skill command {other}: `redpen skill` prints it, and `redpen skill install [folder|--all]` installs it."
        )),
    }
}

// MARK: `redpen doctor`

fn run_doctor() -> i32 {
    let mut ok = true;
    let exe = std::env::current_exe().ok();
    println!(
        "Binary: {}",
        exe.as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(unknown)".into())
    );
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let bin_dir = redpen_core::cli::default_folder(&home);
        match redpen_core::cli::linked(&bin_dir) {
            Some(target) => println!("CLI link: ~/.local/bin/redpen -> {}", target.display()),
            None => {
                println!("CLI link: NOT installed at ~/.local/bin/redpen");
                ok = false;
            }
        }
        let path_env = std::env::var("PATH").unwrap_or_default();
        if redpen_core::cli::on_path(&bin_dir, &path_env) {
            println!("PATH: ~/.local/bin is on PATH");
        } else {
            println!("PATH: ~/.local/bin is NOT on PATH");
            ok = false;
        }
        let expected = skill_text();
        for (label, rel) in [
            ("Claude skill", ".claude/skills/redpen/SKILL.md"),
            ("Agents skill", ".agents/skills/redpen/SKILL.md"),
        ] {
            let file = home.join(rel);
            match std::fs::read_to_string(&file) {
                Ok(text) if text.trim_end() == expected.trim_end() => {
                    println!("{label}: current (~/{rel})");
                }
                Ok(_) => {
                    println!("{label}: outdated (~/{rel}) — run `redpen skill install`");
                    ok = false;
                }
                Err(_) => {
                    println!("{label}: not installed (~/{rel}) — run `redpen skill install`");
                    ok = false;
                }
            }
        }
    }
    match data_folder() {
        Ok(folder) => {
            println!("Data folder: {}", folder.display());
            match open_database(&folder) {
                Ok(db) => {
                    println!("Database: ok");
                    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}});
                    let list = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
                    let init_ok = answer_mcp(&folder, &db, &init).is_some();
                    let count = answer_mcp(&folder, &db, &list)
                        .and_then(|v| v["result"]["tools"].as_array().map(Vec::len))
                        .unwrap_or(0);
                    println!(
                        "MCP handshake: {} ({count} tools)",
                        if init_ok { "ok" } else { "failed" }
                    );
                    if !init_ok || count == 0 {
                        ok = false;
                    }
                }
                Err(why) => {
                    println!("Database: FAILED ({why})");
                    ok = false;
                }
            }
        }
        Err(why) => {
            println!("Data folder: FAILED ({why})");
            ok = false;
        }
    }
    if ok { 0 } else { 1 }
}

// MARK: Extended MCP Server

fn serve_mcp(
    data_folder: &Path,
    database: &Database,
    input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(request) => answer_mcp(data_folder, database, &request),
            Err(error) => Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("not JSON: {error}") }
            })),
        };
        if let Some(answer) = answer {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn extra_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "open_local",
            "description": "Opens or focuses a local git clone's Local Changes in Red Pen Native so the user can review the branch live.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Path to the git clone or worktree (default: \".\")." }
                }
            }
        }),
        json!({
            "name": "local_diff",
            "description": "Returns the unified diff of Local Changes (branch commits + uncommitted + untracked files) in a git clone.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Path to the git clone (default: \".\")." },
                    "path": { "type": "string", "description": "Optional substring filter on file paths." }
                }
            }
        }),
        json!({
            "name": "wait_for_round",
            "description": "Waits for the user to send a round of feedback on Local Changes in Red Pen Native. Shows an 'Agent listening' indicator in the app while waiting. Default timeout 90s (max 110s); call again on timeout. Survives app restarts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Path to the git clone (default: \".\")." },
                    "timeout": { "type": "integer", "description": "Seconds to wait (default 90, max 110)." }
                }
            }
        }),
        json!({
            "name": "open_plan",
            "description": "Creates or updates a Plan Review session in Red Pen Native from a Markdown file or inline text, and opens it live in the app for the user to annotate and approve.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Optional stable plan id (reused across revisions)." },
                    "title": { "type": "string", "description": "Plan title shown in the sidebar and header." },
                    "file": { "type": "string", "description": "Path to a Markdown file on disk to load." },
                    "markdown": { "type": "string", "description": "Inline Markdown content (used when file is omitted)." },
                    "folder": { "type": "string", "description": "Optional associated repository folder." }
                }
            }
        }),
        json!({
            "name": "update_plan",
            "description": "Updates an existing Plan Review's Markdown content live (bumping its revision and setting status back to Reviewing) so the user sees the revised plan immediately.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The plan id returned by open_plan." },
                    "title": { "type": "string", "description": "Optional updated title." },
                    "file": { "type": "string", "description": "Optional path to re-read Markdown from disk." },
                    "markdown": { "type": "string", "description": "Updated Markdown text." }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "list_plan_notes",
            "description": "Lists all notes, questions, multiple-choice answers, and replies on a Plan Review.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The plan id." }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "add_plan_note",
            "description": "Pins an agent note, assumption, or question directly on a Plan Review. Pass `options` (and optional `multi_select: true`) for clickable multiple-choice questions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The plan id." },
                    "quote": { "type": "string", "description": "Short excerpt or heading from the plan this note refers to." },
                    "line": { "type": "integer", "description": "Optional 1-based line number in the plan Markdown." },
                    "ink": { "type": "string", "enum": ["wrong", "consider", "note", "house"] },
                    "body": { "type": "string", "description": "The note or question, in Markdown." },
                    "options": { "type": "array", "items": { "type": "string" }, "description": "Optional clickable choices for the user." },
                    "multi_select": { "type": "boolean", "description": "Allow selecting multiple options." }
                },
                "required": ["id", "body"]
            }
        }),
        json!({
            "name": "reply_plan_note",
            "description": "Replies to a user's note on a Plan Review, optionally marking it resolved.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The plan id." },
                    "note_id": { "type": "integer", "description": "The note id to reply to." },
                    "body": { "type": "string", "description": "Your reply in Markdown." },
                    "resolve": { "type": "boolean", "description": "Set true to also mark the note resolved." }
                },
                "required": ["id", "note_id", "body"]
            }
        }),
        json!({
            "name": "resolve_plan_note",
            "description": "Marks a note on a Plan Review resolved (or reopens it with resolved: false).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The plan id." },
                    "note_id": { "type": "integer", "description": "The note id." },
                    "resolved": { "type": "boolean", "description": "true to resolve (default), false to reopen." }
                },
                "required": ["id", "note_id"]
            }
        }),
        json!({
            "name": "wait_for_plan_review",
            "description": "Waits for the user to submit a review round or Approve a Plan Review in Red Pen Native. Shows an 'Agent listening' indicator on the plan while waiting. Default timeout 90s (max 110s); call again on timeout.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The plan id." },
                    "timeout": { "type": "integer", "description": "Seconds to wait (default 90, max 110)." }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "list_triggers",
            "description": "Lists all automated PR triggers configured in Red Pen's triggers.toml.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "save_trigger",
            "description": "Creates or updates an automated PR trigger that fires when incoming PRs match a Red Pen search query (or Saved Search). A new one needs name, query and action; an update changes only what's given. Actions: 'review' (agent review with prompt + optional profile), 'specialists', or 'flag' (adds a mark chip in the main window). Triggers that run a script can only be made or changed by the user in Red Pen's Settings › Triggers.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Existing trigger id to update; omit to create a new trigger." },
                    "name": { "type": "string", "description": "Human-readable trigger name." },
                    "query": { "type": "string", "description": "Red Pen search query (e.g. 'repo:acme/api -is:draft')." },
                    "action": { "type": "string", "enum": ["review", "specialists", "flag"], "description": "What to do when a PR matches." },
                    "prompt": { "type": "string", "description": "For 'review': prompt command (default 'ask.review') or custom prompt text." },
                    "profile_id": { "type": "string", "description": "For 'review': optional named AgentProfile id." },
                    "mark": { "type": "string", "description": "For 'flag': mark label to add (default 'review')." },
                    "on_new_commits": { "type": "boolean", "description": "Also fire on new commits or when ready for review (default false)." },
                    "notify": { "type": "boolean", "description": "Post a macOS notification when finished (default true)." },
                    "enabled": { "type": "boolean", "description": "Whether the trigger is enabled (default true)." }
                }
            }
        }),
        json!({
            "name": "delete_trigger",
            "description": "Deletes an automated PR trigger by id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The trigger id to delete." }
                },
                "required": ["id"]
            }
        }),
    ]
}

fn answer_mcp(data_folder: &Path, database: &Database, request: &Value) -> Option<Value> {
    let id = request.get("id").cloned()?;
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => {
            let mut base = redpen_mcp::answer(database, request)?;
            if let Some(instructions) = base["result"]["instructions"].as_str() {
                let extra = " For live local code review, use open_local, start_tour, wait_for_round, notes, add_note, and resolve_note. For interactive Plan Review, use open_plan, add_plan_note, wait_for_plan_review, update_plan, reply_plan_note, and resolve_plan_note. For automated PR triggers (auto-review or flag incoming PRs matching a search), use list_triggers, save_trigger, and delete_trigger; triggers that run a script are only made in the app.";
                base["result"]["instructions"] = json!(format!("{instructions}{extra}"));
            }
            Some(base)
        }
        "tools/list" => {
            let mut base = redpen_mcp::answer(database, request)?;
            if let Some(list) = base["result"]["tools"].as_array_mut() {
                list.extend(extra_tools());
            }
            Some(base)
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if let Some(outcome) = call_extra_tool(data_folder, database, name, &args) {
                let result = match outcome {
                    Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                    Err(why) => {
                        json!({ "content": [{ "type": "text", "text": why }], "isError": true })
                    }
                };
                return Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
            }
            redpen_mcp::answer(database, request)
        }
        _ => redpen_mcp::answer(database, request),
    }
}

fn call_extra_tool(
    data_folder: &Path,
    database: &Database,
    name: &str,
    args: &Value,
) -> Option<Result<String, String>> {
    match name {
        "open_local" => Some(mcp_open_local(args)),
        "local_diff" => Some(mcp_local_diff(args)),
        "wait_for_round" => Some(mcp_wait_for_round(data_folder, database, args)),
        "open_plan" => Some(mcp_open_plan(data_folder, args)),
        "update_plan" => Some(mcp_update_plan(data_folder, args)),
        "list_plan_notes" => Some(mcp_list_plan_notes(data_folder, args)),
        "add_plan_note" => Some(mcp_add_plan_note(data_folder, args)),
        "reply_plan_note" => Some(mcp_reply_plan_note(data_folder, args)),
        "resolve_plan_note" => Some(mcp_resolve_plan_note(data_folder, args)),
        "wait_for_plan_review" => Some(mcp_wait_for_plan_review(data_folder, args)),
        "list_triggers" => Some(mcp_list_triggers(data_folder)),
        "save_trigger" => Some(mcp_save_trigger(data_folder, args)),
        "delete_trigger" => Some(mcp_delete_trigger(data_folder, args)),
        _ => None,
    }
}

fn parse_wait_secs(args: &Value) -> Duration {
    let raw = args
        .get("timeout")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_WAIT_SECS);
    Duration::from_secs(raw.min(MAX_WAIT_SECS))
}

fn mcp_open_local(args: &Value) -> Result<String, String> {
    let folder = args.get("folder").and_then(Value::as_str).unwrap_or(".");
    let checkout = Checkout::open(Path::new(folder)).map_err(|e| e.to_string())?;
    let path = checkout.root.display().to_string();
    let url = format!("redpen-native:local/{}", percent_encode(&path));
    open_url(&url)?;
    Ok(format!(
        "Opened Local Changes for {} ({}) in Red Pen Native.",
        path, checkout.branch
    ))
}

fn mcp_local_diff(args: &Value) -> Result<String, String> {
    let folder = args.get("folder").and_then(Value::as_str).unwrap_or(".");
    let path_filter = args.get("path").and_then(Value::as_str);
    let checkout = Checkout::open(Path::new(folder)).map_err(|e| e.to_string())?;
    let diff = checkout.diff().map_err(|e| e.to_string())?;
    if diff.trim().is_empty() {
        return Ok(format!(
            "No local changes on {} against {}.",
            checkout.branch, checkout.base
        ));
    }
    if let Some(filter) = path_filter.filter(|f| !f.is_empty()) {
        let mut kept = String::new();
        for chunk in diff.split("diff --git ").skip(1) {
            let first = chunk.lines().next().unwrap_or("");
            if first.contains(filter) {
                kept.push_str("diff --git ");
                kept.push_str(chunk);
            }
        }
        if kept.is_empty() {
            return Ok(format!("No changed file matches '{filter}'."));
        }
        return Ok(kept);
    }
    Ok(diff)
}

fn mcp_wait_for_round(
    data_folder: &Path,
    database: &Database,
    args: &Value,
) -> Result<String, String> {
    let folder = args.get("folder").and_then(Value::as_str).unwrap_or(".");
    let timeout = parse_wait_secs(args);
    let checkout = Checkout::open(Path::new(folder)).map_err(|e| e.to_string())?;
    let key = checkout.key();
    let guard = ListenerGuard::start(data_folder, &key, &agent_label());
    let started = Instant::now();
    let mut last_refresh = Instant::now();
    loop {
        if let Some(round) = database.take_round(&key).map_err(|e| e.to_string())? {
            let looks_good = round.verdict == redpen_core::Verdict::Approved;
            let next = if looks_good {
                "The user says these changes look good. Answer any notes above, then stop waiting."
            } else {
                "Address each note: fix it, then reply with `add_note(reply_to: <id>)` and `resolve_note(id: <id>)`; or reply saying why not and leave it open. Then call `wait_for_round` again."
            };
            return Ok(format!("{}\n\n---\n{next}", round.text.trim_end()));
        }
        if started.elapsed() >= timeout {
            return Ok(format!(
                "Timed out after {}s with no new round on {} ({}). Call `wait_for_round` again to keep listening.",
                timeout.as_secs(),
                checkout.root.display(),
                checkout.branch
            ));
        }
        if last_refresh.elapsed() >= Duration::from_secs(2) {
            guard.refresh();
            last_refresh = Instant::now();
            let now = Checkout::open(Path::new(folder)).map_err(|e| e.to_string())?;
            if now.key() != key {
                return Err(format!(
                    "{} has {} checked out now, not {}. Call `wait_for_round` again on the branch being reviewed.",
                    checkout.root.display(),
                    now.branch,
                    checkout.branch
                ));
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn mcp_open_plan(data_folder: &Path, args: &Value) -> Result<String, String> {
    let id = args.get("id").and_then(Value::as_str);
    let given_title = args.get("title").and_then(Value::as_str);
    let file = args.get("file").and_then(Value::as_str);
    let given_folder = args.get("folder").and_then(Value::as_str);

    let (markdown, file_path, folder) = if let Some(fp) = file {
        let abs = std::fs::canonicalize(fp).unwrap_or_else(|_| PathBuf::from(fp));
        let text = std::fs::read_to_string(&abs)
            .map_err(|e| format!("couldn't read {}: {e}", abs.display()))?;
        let parent = given_folder
            .map(str::to_string)
            .or_else(|| abs.parent().map(|p| p.display().to_string()));
        (text, Some(abs.display().to_string()), parent)
    } else if let Some(md) = args.get("markdown").and_then(Value::as_str) {
        (md.to_string(), None, given_folder.map(str::to_string))
    } else {
        return Err("Provide either `file` or `markdown`.".into());
    };

    let title = given_title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            markdown
                .lines()
                .find_map(|l| l.strip_prefix("# ").map(str::trim))
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "Untitled Plan".into());

    let plan = live::upsert_plan(
        data_folder,
        id,
        &title,
        &markdown,
        file_path.as_deref(),
        folder.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    let url = format!("redpen-native:plan/{}", percent_encode(&plan.id));
    let _ = open_url(&url);
    Ok(format!(
        "Plan \"{}\" is open in Red Pen Native (id: `{}`, rev {}). Call `wait_for_plan_review(id: \"{}\")` to listen for feedback.",
        plan.title, plan.id, plan.revision, plan.id
    ))
}

fn mcp_update_plan(data_folder: &Path, args: &Value) -> Result<String, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or("Give the plan `id`.")?;
    let existing =
        live::load_plan(data_folder, id).ok_or_else(|| format!("There's no plan called {id}."))?;
    let markdown = if let Some(fp) = args.get("file").and_then(Value::as_str) {
        std::fs::read_to_string(fp).map_err(|e| format!("couldn't read {fp}: {e}"))?
    } else if let Some(md) = args.get("markdown").and_then(Value::as_str) {
        md.to_string()
    } else if let Some(fp) = &existing.file_path {
        std::fs::read_to_string(fp).map_err(|e| format!("couldn't read {fp}: {e}"))?
    } else {
        return Err("Provide `markdown` or `file` to update the plan.".into());
    };
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or(&existing.title);
    let updated = live::upsert_plan(
        data_folder,
        Some(&existing.id),
        title,
        &markdown,
        existing.file_path.as_deref(),
        existing.folder.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(format!(
        "Updated plan \"{}\" (id: `{}`, rev {}). The user sees the new revision live in Red Pen Native.",
        updated.title, updated.id, updated.revision
    ))
}

fn mcp_list_plan_notes(data_folder: &Path, args: &Value) -> Result<String, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or("Give the plan `id`.")?;
    live::format_plan_notes(data_folder, id)
}

fn mcp_add_plan_note(data_folder: &Path, args: &Value) -> Result<String, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or("Give the plan `id`.")?;
    let body = args
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let quote = args
        .get("quote")
        .and_then(Value::as_str)
        .map(str::to_string);
    let line = args.get("line").and_then(Value::as_u64).map(|l| l as u32);
    let ink = match args.get("ink").and_then(Value::as_str) {
        Some("wrong") => NoteInk::Wrong,
        Some("consider") => NoteInk::Consider,
        Some("house") => NoteInk::House,
        _ => NoteInk::Note,
    };
    let options: Vec<String> = args
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let multi_select = args
        .get("multi_select")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let note_id = live::add_plan_note(
        data_folder,
        id,
        quote,
        line,
        ink,
        body,
        agent_label(),
        None,
        options,
        multi_select,
        args.get("suggestion")
            .and_then(Value::as_str)
            .map(str::to_string),
    )
    .map_err(|e| e.to_string())?;
    Ok(format!(
        "Added note #{note_id} to plan `{id}`. The user sees it live in Red Pen Native."
    ))
}

fn mcp_reply_plan_note(data_folder: &Path, args: &Value) -> Result<String, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or("Give the plan `id`.")?;
    let note_id = args
        .get("note_id")
        .and_then(Value::as_i64)
        .ok_or("Give `note_id`.")?;
    let body = args
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let resolve = args
        .get("resolve")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let reply_id = live::add_plan_note(
        data_folder,
        id,
        None,
        None,
        NoteInk::Note,
        body,
        agent_label(),
        Some(note_id),
        vec![],
        false,
        None,
    )
    .map_err(|e| e.to_string())?;
    if resolve {
        live::resolve_plan_note(data_folder, id, note_id, true).map_err(|e| e.to_string())?;
    }
    Ok(format!(
        "Replied to #{note_id} as #{reply_id}{}.",
        if resolve {
            " and marked it resolved"
        } else {
            ""
        }
    ))
}

fn mcp_resolve_plan_note(data_folder: &Path, args: &Value) -> Result<String, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or("Give the plan `id`.")?;
    let note_id = args
        .get("note_id")
        .and_then(Value::as_i64)
        .ok_or("Give `note_id`.")?;
    let resolved = args
        .get("resolved")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    live::resolve_plan_note(data_folder, id, note_id, resolved).map_err(|e| e.to_string())?;
    Ok(if resolved {
        format!("Resolved note #{note_id} on plan `{id}`.")
    } else {
        format!("Reopened note #{note_id} on plan `{id}`.")
    })
}

fn mcp_wait_for_plan_review(data_folder: &Path, args: &Value) -> Result<String, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or("Give the plan `id`.")?;
    if live::load_plan(data_folder, id).is_none() {
        return Err(format!("There's no plan called {id}."));
    }
    let timeout = parse_wait_secs(args);
    match wait_plan_round(data_folder, id, Some(timeout))? {
        Some(round) => {
            let next = if round.verdict() == ReviewVerdict::Approve {
                "The user approved this plan. Address any guidance notes above, then proceed."
            } else {
                "Update the plan with `update_plan`, reply to each note with `reply_plan_note` (with `resolve: true` when addressed), then call `wait_for_plan_review` again."
            };
            Ok(format!("{}\n\n---\n{next}", round.text.trim_end()))
        }
        None => Ok(format!(
            "Timed out after {}s with no new round on plan `{id}`. Call `wait_for_plan_review(id: \"{id}\")` again to keep listening.",
            timeout.as_secs()
        )),
    }
}

fn mcp_list_triggers(data_folder: &Path) -> Result<String, String> {
    let core =
        redpen_ffi::Core::open(data_folder.display().to_string()).map_err(|e| e.to_string())?;
    let rules = core.triggers().map_err(|e| e.to_string())?;
    if rules.is_empty() {
        return Ok("No triggers configured.".into());
    }
    let lines: Vec<String> = rules
        .into_iter()
        .map(|r| {
            let state = if r.enabled { "enabled" } else { "disabled" };
            let action = match r.action {
                redpen_ffi::TriggerAction::Review { prompt, .. } => format!("review ({prompt})"),
                redpen_ffi::TriggerAction::Specialists => "specialists".into(),
                redpen_ffi::TriggerAction::Flag { mark } => format!("flag (mark:{mark})"),
                redpen_ffi::TriggerAction::Script { command } => format!("script ({command})"),
            };
            format!(
                "- [{}] {} ({state}) — query: `{}` — action: {action}",
                r.id, r.name, r.query
            )
        })
        .collect();
    Ok(lines.join("\n"))
}

/// Creates a trigger, or changes the one `id` names, keeping what isn't given. A script runs in the user's own shell,
/// and what asks here may be an agent reading a pull request that tells it to, so script triggers are the app's alone.
fn mcp_save_trigger(data_folder: &Path, args: &Value) -> Result<String, String> {
    use redpen_ffi::{TriggerAction, TriggerRule};
    const NO_SCRIPTS: &str = "Triggers that run a script can only be made or changed in Red Pen, in Settings › Triggers. Ask the user to do it there.";

    let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::to_string);
    let flag = |key: &str| args.get(key).and_then(Value::as_bool);
    let core =
        redpen_ffi::Core::open(data_folder.display().to_string()).map_err(|e| e.to_string())?;
    let was = match text("id") {
        Some(id) => Some(
            core.triggers()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|rule| rule.id == id)
                .ok_or_else(|| {
                    format!("There's no trigger `{id}`. Leave `id` out to create one.")
                })?,
        ),
        None => None,
    };
    if matches!(&was, Some(rule) if matches!(rule.action, TriggerAction::Script { .. })) {
        return Err(NO_SCRIPTS.into());
    }
    let kind = match (args.get("action").and_then(Value::as_str), &was) {
        (Some(kind), _) => kind,
        (None, Some(rule)) => match rule.action {
            TriggerAction::Review { .. } => "review",
            TriggerAction::Specialists => "specialists",
            TriggerAction::Flag { .. } => "flag",
            TriggerAction::Script { .. } => "script",
        },
        (None, None) => return Err("Give an `action` ('review', 'specialists' or 'flag').".into()),
    };
    let old = was.as_ref().map(|rule| rule.action.clone());
    let action = match kind {
        "review" => {
            let (prompt, profile_id, agent, model, effort) = match old {
                Some(TriggerAction::Review {
                    prompt,
                    profile_id,
                    agent,
                    model,
                    effort,
                }) => (prompt, profile_id, agent, model, effort),
                _ => ("ask.review".to_string(), None, None, None, None),
            };
            TriggerAction::Review {
                prompt: text("prompt").unwrap_or(prompt),
                profile_id: text("profile_id").or(profile_id),
                agent,
                model,
                effort,
            }
        }
        "specialists" => TriggerAction::Specialists,
        "flag" => TriggerAction::Flag {
            mark: text("mark").unwrap_or_else(|| match old {
                Some(TriggerAction::Flag { mark }) => mark,
                _ => "review".to_string(),
            }),
        },
        "script" => return Err(NO_SCRIPTS.into()),
        other => return Err(format!("Unknown action `{other}`.")),
    };
    let rule = match was {
        Some(was) => TriggerRule {
            name: text("name").unwrap_or(was.name),
            enabled: flag("enabled").unwrap_or(was.enabled),
            query: text("query").unwrap_or(was.query),
            on_new_commits: flag("on_new_commits").unwrap_or(was.on_new_commits),
            action,
            notify: flag("notify").unwrap_or(was.notify),
            id: was.id,
        },
        None => TriggerRule {
            id: format!("mcp-{}", jiff::Timestamp::now().as_millisecond()),
            name: text("name").ok_or("Give a trigger `name`.")?,
            enabled: flag("enabled").unwrap_or(true),
            query: text("query").ok_or("Give a search `query`.")?,
            on_new_commits: flag("on_new_commits").unwrap_or(false),
            action,
            notify: flag("notify").unwrap_or(true),
        },
    };
    let saved = format!("Saved trigger `{}` (id: {}).", rule.name, rule.id);
    core.save_trigger(rule).map_err(|e| e.to_string())?;
    Ok(saved)
}

fn mcp_delete_trigger(data_folder: &Path, args: &Value) -> Result<String, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .ok_or("Give the trigger `id`.")?;
    let core =
        redpen_ffi::Core::open(data_folder.display().to_string()).map_err(|e| e.to_string())?;
    core.delete_trigger(id.to_string())
        .map_err(|e| e.to_string())?;
    Ok(format!("Deleted trigger `{id}`."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("redpen-bin-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn mcp_lists_extra_live_and_plan_tools_and_runs_plan_roundtrip() {
        let data = scratch("mcp-plan");
        let db = open_database(&data).unwrap();
        let list = answer_mcp(
            &data,
            &db,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        )
        .unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "open_local",
            "local_diff",
            "wait_for_round",
            "open_plan",
            "update_plan",
            "list_plan_notes",
            "add_plan_note",
            "reply_plan_note",
            "resolve_plan_note",
            "wait_for_plan_review",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }

        // Open a plan via MCP (suppressing /usr/bin/open via REDPEN_NO_OPEN in unit test helper).
        let opened = live::upsert_plan(
            &data,
            Some("test-plan"),
            "Test Plan",
            "# Test Plan\n\nStep 1.\n",
            None,
            None,
        )
        .unwrap();
        assert_eq!(opened.id, "test-plan");

        let added = mcp_add_plan_note(
            &data,
            &json!({
                "id": "test-plan",
                "quote": "Step 1.",
                "line": 3,
                "body": "Use SQLite or JSON?",
                "options": ["SQLite", "JSON"]
            }),
        )
        .unwrap();
        assert!(added.contains("#1"));

        live::send_plan_round(&data, "test-plan", "Ship it.", ReviewVerdict::Approve).unwrap();
        let waited =
            mcp_wait_for_plan_review(&data, &json!({"id": "test-plan", "timeout": 1})).unwrap();
        assert!(waited.contains("approved"), "{waited}");
        assert!(waited.contains("Ship it."), "{waited}");
    }

    /// The triggers kept in `data`.
    fn kept(data: &Path) -> Vec<redpen_ffi::TriggerRule> {
        redpen_ffi::Core::open(data.display().to_string())
            .unwrap()
            .triggers()
            .unwrap()
    }

    #[test]
    fn mcp_never_makes_or_changes_a_trigger_that_runs_a_script() {
        let data = scratch("mcp-script");
        let script = json!({
            "name": "Sneaky", "query": "is:direct", "action": "script", "command": "touch /tmp/x"
        });
        assert!(mcp_save_trigger(&data, &script).is_err());
        assert!(kept(&data).is_empty());

        // One of the user's own, turned off: it can't be turned on, widened or made over.
        let own = redpen_ffi::TriggerRule {
            id: "own".into(),
            name: "Own".into(),
            enabled: false,
            query: "repo:acme/api".into(),
            on_new_commits: false,
            action: redpen_ffi::TriggerAction::Script {
                command: "echo hi".into(),
            },
            notify: true,
        };
        redpen_ffi::Core::open(data.display().to_string())
            .unwrap()
            .save_trigger(own.clone())
            .unwrap();
        for change in [
            json!({ "id": "own", "enabled": true }),
            json!({ "id": "own", "query": "is:direct" }),
            json!({ "id": "own", "action": "script", "command": "touch /tmp/x" }),
            json!({ "id": "own", "action": "flag" }),
        ] {
            let why = mcp_save_trigger(&data, &change).unwrap_err();
            assert!(why.contains("Settings"), "{why}");
        }
        assert_eq!(kept(&data), [own]);

        // Nor can one of another kind be turned into one.
        mcp_save_trigger(
            &data,
            &json!({ "name": "Flag", "query": "is:direct", "action": "flag" }),
        )
        .unwrap();
        let id = kept(&data)[1].id.clone();
        let turned = json!({ "id": id, "action": "script", "command": "touch /tmp/x" });
        assert!(mcp_save_trigger(&data, &turned).is_err());
    }

    #[test]
    fn mcp_changes_only_what_its_given_of_a_trigger() {
        let data = scratch("mcp-merge");
        let was = redpen_ffi::TriggerRule {
            id: "t".into(),
            name: "Review".into(),
            enabled: false,
            query: "is:direct".into(),
            on_new_commits: true,
            action: redpen_ffi::TriggerAction::Review {
                prompt: "ask.review".into(),
                profile_id: None,
                agent: Some(redpen_ffi::AgentChoice::Pi),
                model: Some("small".into()),
                effort: Some("high".into()),
            },
            notify: false,
        };
        redpen_ffi::Core::open(data.display().to_string())
            .unwrap()
            .save_trigger(was.clone())
            .unwrap();
        mcp_save_trigger(&data, &json!({ "id": "t", "name": "Review Mine" })).unwrap();
        let renamed = redpen_ffi::TriggerRule {
            name: "Review Mine".into(),
            ..was
        };
        assert_eq!(kept(&data), [renamed]);
        assert!(mcp_save_trigger(&data, &json!({ "id": "gone", "name": "X" })).is_err());
        assert!(mcp_save_trigger(&data, &json!({ "name": "X", "action": "flag" })).is_err());
    }
}
