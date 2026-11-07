//! Red Pen's lists for agents: a Model Context Protocol server on stdin and stdout, and the same tools as commands
//! ([`command`]), reading what Red Pen keeps in its database. It only reads. Its answers are as fresh as Red Pen's
//! last refresh, and it works with Red Pen closed, except for a pull request's diff, which isn't kept, so it asks
//! the Forge for that. `"Red Pen" mcp` runs the server.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use redpen_core::database::Database;
use redpen_core::house::HouseNote;
use redpen_core::local::Checkout;
use redpen_core::notes::{Ink, Lines, NewNote, Side, code_at, lines_of};
use redpen_core::{
    Change, Comment, CommentKind, Item, Lists, Narrow, Pull, Section, Verdict, mark_said,
};
use serde_json::{Value, json};

/// What names the changes notes are on.
const PULL_OR_FOLDER: &str = "owner/name#number, or its address; or a folder in a clone, such as `.`, for its Local \
Changes, the branch there reviewed before it's a pull request.";

/// The protocol versions this server speaks, newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const FILTER_HELP: &str = "Narrows the list as Red Pen's filter bar does: repo:owner/name, org:owner, author:login, \
label:name (or +name), topic:name, mark:waiting-for-author|blocked|needs-testing|reviewed, is:direct|return|team|mine|your-move|waiting|draft|following|changed|bot|\
stacked|failing|pending|passing|conflicts, and words to find in the title, repository, author or branch. -x, !x or \
NOT x leaves x out; \"a phrase\" stays together.";

/// Answers requests from `input` on `output`, a line of JSON each, until `input` ends.
pub fn serve(database: &Database, input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(request) => answer(database, &request),
            Err(error) => Some(failure(Value::Null, -32700, &format!("not JSON: {error}"))),
        };
        if let Some(answer) = answer {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn failure(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The answer to one request, or none for a notification.
pub fn answer(database: &Database, request: &Value) -> Option<Value> {
    let id = request.get("id").cloned()?;
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|asked| VERSIONS.contains(asked))
                .unwrap_or(VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "redpen", "version": redpen_core::VERSION },
                "instructions": "Red Pen tracks the pull requests waiting on the user's review and the ones they've \
                    opened, across GitHub, Forgejo and Gitea. Its answers come from Red Pen's last refresh.",
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            match call(database, name, &arguments) {
                Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                Err(why) => {
                    json!({ "content": [{ "type": "text", "text": why }], "isError": true })
                }
            }
        }
        _ => return Some(failure(id, -32601, &format!("no method {method}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn tools() -> Value {
    let filter = json!({ "type": "string", "description": FILTER_HELP });
    let list = |name: &str, description: &str| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": filter,
                    "include_held": {
                        "type": "boolean",
                        "description": "Include pull requests the user has snoozed or dismissed.",
                    },
                },
            },
        })
    };
    json!([
        list(
            "review_queue",
            "The pull requests waiting on the user's review: asked of them by name, new since their review, and \
             asked of a team they're on. Oldest first.",
        ),
        list(
            "your_pulls",
            "The user's own open pull requests: those waiting on them (checks failing, changes requested, \
             conflicts, ready to merge), those waiting on others, and drafts.",
        ),
        list(
            "following",
            "Open pull requests in repositories the user follows that ask nothing of them.",
        ),
        list(
            "changed",
            "Every pull request with something new since the user last looked at it in Red Pen, and what.",
        ),
        {
            "name": "pull_request",
            "description": "One pull request in full: who's reviewed it and how, its checks, labels, description, \
                and the conversation if Red Pen has fetched it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pull": {
                        "type": "string",
                        "description": "owner/name#number, or the pull request's address.",
                    },
                },
                "required": ["pull"],
            },
        },
        {
            "name": "notes",
            "description": "The notes on a pull request's changes, or on Local Changes (a branch in a clone, named by a folder in it), kept in Red Pen and private to the user: Findings \
                (wrong: the code is broken or breaks a rule; consider: it could be better), plain notes, and House \
                notes, which say what the team knows about the repository's code. Each with its id, the lines it's \
                on, who wrote it, and its replies.",
            "inputSchema": {
                "type": "object",
                "properties": { "pull": { "type": "string", "description": PULL_OR_FOLDER } },
                "required": ["pull"],
            },
        },
        {
            "name": "add_note",
            "description": "Writes a note on a pull request's changes, which the user sees on those lines in Red Pen's \
                diff. Use wrong for a real problem, consider for an improvement, note for an explanation, house for \
                lasting knowledge about the code that would help in any pull request touching it. Or reply to a note \
                by its id. Kept in Red Pen; the forge never sees it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pull": { "type": "string", "description": PULL_OR_FOLDER },
                    "path": { "type": "string", "description": "The file, as the diff names it." },
                    "start": { "type": "integer", "description": "The first line, by the diff's numbering." },
                    "end": { "type": "integer", "description": "The last line; the first if left out." },
                    "side": {
                        "type": "string",
                        "enum": ["new", "old"],
                        "description": "new for the lines as the pull request makes them (the default), old for removed lines.",
                    },
                    "ink": { "type": "string", "enum": ["wrong", "consider", "note", "house"] },
                    "body": { "type": "string", "description": "The note, in Markdown. Short and specific." },
                    "reply_to": { "type": "integer", "description": "A note's id, to answer it instead." },
                },
                "required": ["pull", "body"],
            },
        },
        {
            "name": "resolve_note",
            "description": "Marks a note resolved, as when the code it's about has been fixed, or open again.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer" },
                    "resolved": { "type": "boolean", "description": "false opens it again; true if left out." },
                },
                "required": ["id"],
            },
        },
        {
            "name": "diff",
            "description": "What a pull request changes, as a unified diff, asked of the forge now. A long one lists \
                its files with the lines each adds and takes away instead; ask again with `path` for those you want.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pull": {
                        "type": "string",
                        "description": "owner/name#number, or the pull request's address.",
                    },
                    "path": {
                        "type": "string",
                        "description": "Only the files whose path contains this.",
                    },
                },
                "required": ["pull"],
            },
        },
    ])
}

fn call(database: &Database, name: &str, arguments: &Value) -> Result<String, String> {
    match name {
        "notes" => return notes_said(database, &on(database, arguments)?),
        "add_note" => return add_note(database, arguments),
        "resolve_note" => {
            let id = arguments
                .get("id")
                .and_then(Value::as_i64)
                .ok_or("Which note? Give its id.")?;
            let resolved = arguments
                .get("resolved")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            database
                .note(id)
                .map_err(|error| error.to_string())?
                .ok_or(format!("There's no note #{id}."))?;
            database
                .resolve_note(id, resolved)
                .map_err(|error| error.to_string())?;
            return Ok(if resolved {
                format!("Resolved #{id}.")
            } else {
                format!("Opened #{id} again.")
            });
        }
        _ => {}
    }
    let lists = lists(
        database,
        arguments.get("include_held").and_then(Value::as_bool) == Some(true),
    )?;
    let narrow = Narrow::parse(
        arguments
            .get("filter")
            .and_then(Value::as_str)
            .unwrap_or(""),
    );
    let lists = lists.narrowed(&narrow);
    match name {
        "review_queue" => Ok(sections(&lists, &[Section::Review, Section::Team])),
        "your_pulls" => Ok(sections(
            &lists,
            &[Section::YourMove, Section::Waiting, Section::Drafts],
        )),
        "following" => Ok(sections(&lists, &[Section::Following])),
        "changed" => {
            let rows: Vec<String> = lists
                .rows()
                .filter(|item| !item.changes.is_empty())
                .map(row)
                .collect();
            Ok(if rows.is_empty() {
                "Nothing has changed since the user last looked.".to_string()
            } else {
                rows.join("\n")
            })
        }
        "pull_request" => {
            let wanted = arguments.get("pull").and_then(Value::as_str).unwrap_or("");
            let item = lists
                .rows()
                .find(|item| names(item, wanted))
                .ok_or_else(|| format!("Red Pen isn't tracking {wanted}."))?;
            Ok(detail(database, item))
        }
        "diff" => {
            let wanted = arguments.get("pull").and_then(Value::as_str).unwrap_or("");
            let item = lists
                .rows()
                .find(|item| names(item, wanted))
                .ok_or_else(|| format!("Red Pen isn't tracking {wanted}."))?;
            let accounts = database.accounts().map_err(|error| error.to_string())?;
            let account = accounts
                .iter()
                .find(|account| account.id == item.pull.account)
                .ok_or_else(|| format!("{wanted}'s account is no longer signed in."))?;
            let diff =
                redpen_forges::diff(account, &item.pull).map_err(|error| format!("{error:#}"))?;
            let path = arguments.get("path").and_then(Value::as_str);
            Ok(diff_said(&diff, path, DIFF_MOST))
        }
        _ => Err(format!("No tool called {name}.")),
    }
}

/// The longest diff given whole; past it, the files are listed instead, which keeps an agent's context for talking.
const DIFF_MOST: usize = 60_000;

/// `diff`, or only its files whose path contains `path`, whole if it's no longer than `most`, or else its files with
/// the lines each adds and takes away.
fn diff_said(diff: &str, path: Option<&str>, most: usize) -> String {
    let files: Vec<&str> = diff
        .split_inclusive('\n')
        .fold(Vec::<(usize, usize)>::new(), |mut files, line| {
            let at = files.last().map_or(0, |(_, end)| *end);
            if line.starts_with("diff --git ") || files.is_empty() {
                files.push((at, at + line.len()));
            } else if let Some(last) = files.last_mut() {
                last.1 += line.len();
            }
            files
        })
        .into_iter()
        .map(|(start, end)| &diff[start..end])
        .filter(|file| path.is_none_or(|path| header(file).contains(path)))
        .collect();
    if files.is_empty() {
        return match path {
            Some(path) => format!("No file in the diff has a path containing {path}."),
            None => "The pull request changes nothing.".to_string(),
        };
    }
    let whole: String = files.concat();
    if whole.len() <= most {
        return whole;
    }
    let mut text = format!(
        "The diff is too long to give whole ({} files, {} characters). Ask for files by `path`:\n",
        files.len(),
        whole.len()
    );
    for file in files {
        let added = file
            .lines()
            .filter(|line| line.starts_with('+') && !line.starts_with("+++"))
            .count();
        let taken = file
            .lines()
            .filter(|line| line.starts_with('-') && !line.starts_with("---"))
            .count();
        text.push_str(&format!("- {} (+{added} -{taken})\n", header(file)));
    }
    text.trim_end().to_string()
}

/// A file's path from its part of a diff: what follows ` b/` in its `diff --git` line.
fn header(file: &str) -> &str {
    let first = file.lines().next().unwrap_or("");
    first.rsplit_once(" b/").map_or(first, |(_, path)| path)
}

/// The tools as commands, for an agent that can run a program but not reach an MCP server: `queue`, `mine`,
/// `following` and `changed`, each with a filter of the words that follow, `show` and `diff` with a pull request,
/// and `diff` with a path after it. The answer is what the tool says, or why it couldn't, for stderr.
pub fn command(database: &Database, words: &[String]) -> Result<String, String> {
    let rest = words.get(1..).unwrap_or_default().join(" ");
    let (tool, arguments) = match words.first().map(String::as_str) {
        Some("queue") => ("review_queue", json!({ "filter": rest })),
        Some("mine") => ("your_pulls", json!({ "filter": rest })),
        Some("following") => ("following", json!({ "filter": rest })),
        Some("changed") => ("changed", json!({ "filter": rest })),
        Some("show") => ("pull_request", json!({ "pull": words.get(1) })),
        Some("diff") => (
            "diff",
            json!({ "pull": words.get(1), "path": words.get(2) }),
        ),
        Some("notes") => ("notes", json!({ "pull": words.get(1) })),
        // `note owner/repo#1 path:12-14 wrong The words`, or `path` alone for the whole file.
        Some("note") => {
            let (path, lines) = words
                .get(2)
                .map(|at| {
                    at.split_once(':')
                        .map_or((at.as_str(), None), |(path, lines)| (path, Some(lines)))
                })
                .unwrap_or_default();
            let (start, end) = lines
                .map(|lines| {
                    lines
                        .split_once('-')
                        .map_or((lines, lines), |(start, end)| (start, end))
                })
                .map(|(start, end)| (start.parse::<u64>().ok(), end.parse::<u64>().ok()))
                .unwrap_or_default();
            (
                "add_note",
                json!({
                    "pull": words.get(1), "path": path, "start": start, "end": end,
                    "ink": words.get(3), "body": words.get(4..).unwrap_or_default().join(" "),
                }),
            )
        }
        // `reply owner/repo#1 12 The words`.
        Some("reply") => (
            "add_note",
            json!({
                "pull": words.get(1),
                "reply_to": words.get(2).and_then(|id| id.trim_start_matches('#').parse::<i64>().ok()),
                "body": words.get(3..).unwrap_or_default().join(" "),
            }),
        ),
        Some("resolve") => (
            "resolve_note",
            json!({ "id": words.get(1).and_then(|id| id.trim_start_matches('#').parse::<i64>().ok()) }),
        ),
        _ => return Err(USAGE.to_string()),
    };
    call(database, tool, &arguments)
}

/// The first words [`command`] knows, and [`poll_command`] and [`skill_command`]'s.
pub const COMMANDS: [&str; 14] = [
    "queue",
    "mine",
    "following",
    "changed",
    "show",
    "diff",
    "notes",
    "note",
    "reply",
    "resolve",
    "poll",
    "skill",
    "help",
    "--help",
];

/// What the commands are, for a word [`command`] doesn't know.
pub const USAGE: &str = "Usage: redpen <command>
  queue [filter]           the pull requests waiting on your review
  mine [filter]            your own open pull requests
  following [filter]       others in repositories you follow
  changed [filter]         everything new since you last looked
  show owner/repo#123      one pull request in full, with its conversation
  diff owner/repo#123 [path]  what it changes, or only the files whose path contains path
  notes owner/repo#123     the notes on its changes, and the repository's House notes
                           (here and in note and reply, a folder such as . names its clone's Local Changes)
  note owner/repo#123 path[:start[-end]] wrong|consider|note|house text
                           writes a note on those lines of the diff, as it numbers them
  reply owner/repo#123 id text   answers a note
  resolve id               marks a note resolved
  poll [folder] [--timeout seconds]
                           waits for a round of feedback on the Local Changes there, prints it and exits:
                           0 to act on, 3 if they look good, 2 if the time ran out
  skill [install [folder]]  the skill that tells an agent how to poll, printed or installed
                           (in ~/.claude/skills/redpen unless a folder is given)
  mcp                      the same, as an MCP server on stdin and stdout";

/// How `redpen poll` ended, which its exit status says.
#[derive(Debug, PartialEq, Eq)]
pub enum Polled {
    /// A round to act on, as the agent reads it.
    Round(String),
    /// A round saying the changes look good.
    LooksGood(String),
    TimedOut,
}

/// How often [`poll`] looks for a round.
pub const POLL_EVERY: Duration = Duration::from_secs(1);

/// How many looks go between making sure the branch is still the one being waited on.
const BRANCH_EVERY: u32 = 5;

/// What to do with a round, after it.
const NEXT: &str = "Answer each note: fix it, then `redpen reply . <id> <what you changed>` and `redpen resolve <id>`; \
or reply saying why not and leave it open. Then run `redpen poll .` in the background again.";

const LOOKS_GOOD: &str =
    "The user says these changes look good. Answer any notes above, then stop polling.";

/// Waits for the next round of feedback on the Local Changes in the clone `folder` is in, looking `every` so often,
/// and hands it over, or with `timeout`, gives up after that long. Stops with an error if another branch is checked
/// out there meanwhile, since the round it would wait for is another's.
pub fn poll(
    database: &Database,
    folder: &Path,
    timeout: Option<Duration>,
    every: Duration,
) -> Result<Polled, String> {
    let checkout = Checkout::open(folder).map_err(|error| error.to_string())?;
    let key = checkout.key();
    let started = Instant::now();
    let mut looks = 0u32;
    loop {
        if let Some(round) = database
            .take_round(&key)
            .map_err(|error| error.to_string())?
        {
            let looks_good = round.verdict == Verdict::Approved;
            let next = if looks_good { LOOKS_GOOD } else { NEXT };
            let text = format!("{}\n\n---\n{next}", round.text.trim_end());
            return Ok(if looks_good {
                Polled::LooksGood(text)
            } else {
                Polled::Round(text)
            });
        }
        if timeout.is_some_and(|timeout| started.elapsed() >= timeout) {
            return Ok(Polled::TimedOut);
        }
        looks += 1;
        if looks.is_multiple_of(BRANCH_EVERY) {
            let now = Checkout::open(folder).map_err(|error| error.to_string())?;
            if now.key() != key {
                return Err(format!(
                    "{} has {} checked out now, not {}. Poll again to wait for feedback on the branch being reviewed.",
                    checkout.root.display(),
                    now.branch,
                    checkout.branch
                ));
            }
        }
        std::thread::sleep(every);
    }
}

/// `poll [folder] [--timeout seconds]`: what to print, and the exit status, or why it couldn't wait, for stderr.
pub fn poll_command(database: &Database, words: &[String]) -> Result<(String, i32), String> {
    let mut folder = PathBuf::from(".");
    let mut timeout = None;
    let mut rest = words.iter().skip(1);
    while let Some(word) = rest.next() {
        if word == "--timeout" {
            let seconds: u64 = rest
                .next()
                .and_then(|seconds| seconds.parse().ok())
                .ok_or("--timeout takes a number of seconds.")?;
            timeout = Some(Duration::from_secs(seconds));
        } else {
            folder = PathBuf::from(word);
        }
    }
    Ok(match poll(database, &folder, timeout, POLL_EVERY)? {
        Polled::Round(text) => (text, 0),
        Polled::LooksGood(text) => (text, 3),
        Polled::TimedOut => ("No round was sent before the time ran out.".to_string(), 2),
    })
}

/// The skill that tells an agent how to take rounds of feedback, for this version.
pub fn skill() -> String {
    include_str!("skill.md").replace("{version}", redpen_core::VERSION)
}

/// `skill`, which prints the skill, or `skill install [folder]`, which writes it there, in `~/.claude/skills/redpen`
/// by default, and says whether `redpen` can be found to run it.
pub fn skill_command(words: &[String]) -> Result<String, String> {
    let text = skill();
    match words.get(1).map(String::as_str) {
        None => Ok(text),
        Some("install") => {
            let folder = match words.get(2) {
                Some(folder) => PathBuf::from(folder),
                None => skill_folder()
                    .ok_or("There's no home folder to install the skill in; give a folder.")?,
            };
            let mut said = install_skill(&folder)?;
            if !on_path("redpen") {
                let binary = std::env::current_exe()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|_| {
                        "/Applications/Red Pen.app/Contents/MacOS/redpen".to_string()
                    });
                said.push_str(&format!(
                    "\n\nThe skill runs `redpen`, which isn't on your PATH. Link it there, for example:\n  ln -s '{binary}' ~/.local/bin/redpen"
                ));
            }
            Ok(said)
        }
        Some(other) => Err(format!(
            "No skill command {other}: `redpen skill` prints it, and `redpen skill install [folder]` installs it."
        )),
    }
}

/// Where the skill is installed when no folder is given: Claude Code's, for every project.
pub fn skill_folder() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude/skills/redpen"))
}

/// Whether the skill in `folder` is this version's; none if there's none there.
pub fn skill_is_current(folder: &Path) -> Option<bool> {
    let installed = std::fs::read_to_string(folder.join("SKILL.md")).ok()?;
    Some(installed == skill())
}

/// Writes this version's skill into `folder`, and says whether it was new, updated or already there.
pub fn install_skill(folder: &Path) -> Result<String, String> {
    let text = skill();
    let file = folder.join("SKILL.md");
    let was = std::fs::read_to_string(&file).ok();
    redpen_core::write_atomically(&file, text.as_bytes()).map_err(|error| {
        format!(
            "The skill couldn't be written to {}: {error}",
            file.display()
        )
    })?;
    Ok(match was {
        None => format!("Installed the skill at {}.", file.display()),
        Some(was) if was == text => format!("The skill at {} is up to date.", file.display()),
        Some(_) => format!("Updated the skill at {}.", file.display()),
    })
}

/// Whether a program called `name` is in a folder on the PATH.
fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|folder| folder.join(name).is_file()))
}

/// The pull request `arguments` names in `pull`, snoozed or not.
/// What notes are on: a pull request Red Pen tracks, or Local Changes, named by a folder in their clone.
enum On {
    Pull(Box<Item>),
    Local(Checkout),
}

impl On {
    fn key(&self) -> String {
        match self {
            On::Pull(item) => item.pull.key(),
            On::Local(checkout) => checkout.key(),
        }
    }

    fn repo(&self) -> &str {
        match self {
            On::Pull(item) => &item.pull.repo,
            On::Local(checkout) => &checkout.repo,
        }
    }

    fn head(&self) -> &str {
        match self {
            On::Pull(item) => &item.pull.head,
            On::Local(checkout) => &checkout.head,
        }
    }

    /// The diff, asked of the Forge for a pull request and read from the clone for Local Changes; none if it can't be.
    fn diff(&self, database: &Database) -> Option<String> {
        match self {
            On::Pull(item) => {
                let accounts = database.accounts().ok()?;
                let account = accounts
                    .iter()
                    .find(|account| account.id == item.pull.account)?;
                redpen_forges::diff(account, &item.pull).ok()
            }
            On::Local(checkout) => checkout.diff().ok(),
        }
    }

    fn house(&self, database: &Database) -> Vec<HouseNote> {
        match self {
            On::Pull(item) => house_files(database, &item.pull),
            On::Local(checkout) => checkout.house_notes(),
        }
    }
}

/// What `arguments` names in `pull`: a folder in a clone, such as `.`, for its Local Changes, or else a pull request.
fn on(database: &Database, arguments: &Value) -> Result<On, String> {
    let wanted = arguments.get("pull").and_then(Value::as_str).unwrap_or("");
    match folder(wanted) {
        Some(folder) => Checkout::open(&folder)
            .map(On::Local)
            .map_err(|error| error.to_string()),
        None => find(database, arguments).map(|item| On::Pull(Box::new(item))),
    }
}

/// The folder `wanted` names, if it's one: `.`, or a path, which a pull request's name or address never is.
fn folder(wanted: &str) -> Option<PathBuf> {
    if wanted.is_empty() || wanted.contains('#') || wanted.contains("://") {
        return None;
    }
    let path = Path::new(wanted);
    path.is_dir().then(|| path.to_path_buf())
}

fn find(database: &Database, arguments: &Value) -> Result<Item, String> {
    let wanted = arguments.get("pull").and_then(Value::as_str).unwrap_or("");
    lists(database, true)?
        .rows()
        .find(|item| names(item, wanted))
        .cloned()
        .ok_or_else(|| format!("Red Pen isn't tracking {wanted}."))
}

/// Who's writing: the agent the Agent panel started, by the name it gave, or any other agent.
fn writer() -> String {
    std::env::var("REDPEN_AGENT")
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "an agent".to_string())
}

fn add_note(database: &Database, arguments: &Value) -> Result<String, String> {
    let body = arguments
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if body.is_empty() {
        return Err("A note needs a body.".to_string());
    }
    let on = on(database, arguments)?;
    let reply_to = arguments.get("reply_to").and_then(Value::as_i64);
    let ink = match arguments.get("ink").and_then(Value::as_str) {
        Some(key) => Ink::from_key(key).ok_or(format!(
            "No ink called {key}: wrong, consider, note or house."
        ))?,
        None => Ink::Note,
    };
    let path = arguments
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if reply_to.is_none() && path.is_empty() {
        return Err("Say which file the note is on, with path, or reply to a note.".to_string());
    }
    let side = match arguments.get("side").and_then(Value::as_str) {
        Some("old") => Side::Old,
        _ => Side::New,
    };
    let start = arguments
        .get("start")
        .and_then(Value::as_u64)
        .map(|line| line as u32);
    let end = arguments
        .get("end")
        .and_then(Value::as_u64)
        .map(|line| line as u32);
    let lines = start.map(|start| Lines {
        side,
        start,
        end: end.unwrap_or(start).max(start),
    });
    // The code on those lines, which finds the note again after new commits.
    let code = match (&lines, reply_to) {
        (Some(lines), None) => on
            .diff(database)
            .map(|diff| code_at(&lines_of(&diff, &path, lines.side), lines.start, lines.end))
            .unwrap_or_default(),
        _ => String::new(),
    };
    // What the link to it says, as the diff names the lines.
    let place = match lines {
        Some(lines) if lines.start == lines.end => format!("{path}:{}", lines.start),
        Some(lines) => format!("{path}:{}-{}", lines.start, lines.end),
        None if path.is_empty() => "the note".to_string(),
        None => path.clone(),
    };
    let id = database
        .add_note(&NewNote {
            repo: on.repo().to_string(),
            pull: (ink != Ink::House).then(|| on.key()),
            head: on.head().to_string(),
            path,
            lines,
            code,
            ink,
            body: body.to_string(),
            by: writer(),
            reply_to,
        })
        .map_err(|error| error.to_string())?;
    Ok(format!(
        "Kept as #{id}. The user sees it in Red Pen's diff; link to it as [{place}]({link}).",
        place = place,
        link = redpen_core::notes::link(id),
    ))
}

/// The notes on `on` and its repository's House notes, each with its replies under it.
fn notes_said(database: &Database, on: &On) -> Result<String, String> {
    let notes = database
        .notes(&on.key(), on.repo())
        .map_err(|error| error.to_string())?;
    let files = on.house(database);
    if notes.is_empty() && files.is_empty() {
        return Ok("No notes yet.".to_string());
    }
    let mut text = String::new();
    if !files.is_empty() {
        text.push_str(&format!(
            "House notes in {} (the team's, reviewed like code):\n",
            redpen_core::house::FOLDER
        ));
        for note in &files {
            let by = if note.by.is_empty() {
                String::new()
            } else {
                format!(" · by {}", note.by)
            };
            text.push_str(&format!("- {} · on {}{by}\n", note.file, note.path));
            if let Some(first) = note.code.lines().next() {
                text.push_str(&format!("  on: {}\n", first.trim()));
            }
            for line in note.body.lines() {
                text.push_str(&format!("  {line}\n"));
            }
        }
        text.push('\n');
    }
    for note in notes.iter().filter(|note| note.reply_to.is_none()) {
        let at = match note.lines {
            Some(lines) if lines.start == lines.end => {
                format!("{}:{} ({})", note.path, lines.start, lines.side.key())
            }
            Some(lines) => format!(
                "{}:{}-{} ({})",
                note.path,
                lines.start,
                lines.end,
                lines.side.key()
            ),
            None => note.path.clone(),
        };
        let resolved = if note.resolved.is_some() {
            " · resolved"
        } else {
            ""
        };
        text.push_str(&format!(
            "#{} {} · {at} · by {}{resolved}\n",
            note.id,
            note.ink.key(),
            note.by
        ));
        if let Some(first) = note
            .code
            .lines()
            .next()
            .filter(|line| !line.trim().is_empty())
        {
            text.push_str(&format!("  on: {}\n", first.trim()));
        }
        for line in note.body.lines() {
            text.push_str(&format!("  {line}\n"));
        }
        for reply in notes.iter().filter(|reply| reply.reply_to == Some(note.id)) {
            text.push_str(&format!(
                "  ↳ #{} {}: {}\n",
                reply.id,
                reply.by,
                reply.body.replace('\n', " ")
            ));
        }
        text.push('\n');
    }
    Ok(text.trim_end().to_string())
}

/// Every Account's pull requests as Red Pen last fetched them, in their lists, with what's changed on each.
fn lists(database: &Database, include_held: bool) -> Result<Lists, String> {
    let pulls = database.cached_pulls().map_err(|error| error.to_string())?;
    if pulls.is_empty() {
        return Err("Red Pen has nothing yet: open it and sign in to an account.".to_string());
    }
    let holds = if include_held {
        HashMap::new()
    } else {
        database.holds().map_err(|error| error.to_string())?
    };
    let seen = database.seen().map_err(|error| error.to_string())?;
    let marks = database.marks().map_err(|error| error.to_string())?;
    Ok(Lists::make_seen(
        pulls,
        &holds,
        &seen,
        &marks,
        Timestamp::now(),
    ))
}

/// Whether `wanted` (`owner/name#number`, or an address) names `item`.
fn names(item: &Item, wanted: &str) -> bool {
    let wanted = wanted.trim().trim_end_matches('/');
    let pull = &item.pull;
    wanted.eq_ignore_ascii_case(&format!("{}#{}", pull.repo, pull.number))
        || wanted.eq_ignore_ascii_case(pull.url.trim_end_matches('/'))
}

fn sections(lists: &Lists, which: &[Section]) -> String {
    let mut text = String::new();
    for section in which {
        let items = lists.section(*section);
        text.push_str(&format!("## {} ({})\n", section.title(), items.len()));
        for item in items {
            text.push_str(&row(item));
            text.push('\n');
        }
        text.push('\n');
    }
    if lists.held > 0 {
        text.push_str(&format!(
            "{} more are snoozed or dismissed (include_held shows them).\n",
            lists.held
        ));
    }
    text.trim_end().to_string()
}

fn changes(item: &Item) -> String {
    item.changes
        .iter()
        .map(Change::describe)
        .collect::<Vec<_>>()
        .join(", ")
}

/// One line for a pull request: where it is, what it's called, where it stands, and what's new.
fn row(item: &Item) -> String {
    let pull = &item.pull;
    let mut line = format!(
        "- {}#{} {} — {} ({})",
        pull.repo,
        pull.number,
        pull.title,
        item.status(),
        pull.url
    );
    if !pull.labels.is_empty() {
        let labels: Vec<&str> = pull
            .labels
            .iter()
            .map(|label| label.name.as_str())
            .collect();
        line.push_str(&format!(" [{}]", labels.join(", ")));
    }
    if !item.marks.is_empty() {
        let said: Vec<String> = item.marks.iter().map(|mark| mark_said(mark)).collect();
        line.push_str(&format!(" — marked {}", said.join(", ")));
    }
    if !item.changes.is_empty() {
        line.push_str(&format!(" — since last looked: {}", changes(item)));
    }
    line
}

fn detail(database: &Database, item: &Item) -> String {
    let pull = &item.pull;
    let mut text = format!(
        "# {}\n{}#{} · {} · by {} · opened {}\n{}\n\nStatus: {}\nChecks: {:?}\n",
        pull.title,
        pull.repo,
        pull.number,
        pull.branch,
        pull.author,
        pull.opened,
        pull.url,
        item.status(),
        pull.checks
    );
    if !item.changes.is_empty() {
        text.push_str(&format!("Since last looked: {}\n", changes(item)));
    }
    if !pull.reviews.is_empty() {
        let reviews: Vec<String> = pull
            .reviews
            .iter()
            .map(|review| format!("{} {}", review.author, verdict(review.verdict)))
            .collect();
        text.push_str(&format!("Reviews: {}\n", reviews.join(", ")));
    }
    if !pull.labels.is_empty() {
        let labels: Vec<&str> = pull
            .labels
            .iter()
            .map(|label| label.name.as_str())
            .collect();
        text.push_str(&format!("Labels: {}\n", labels.join(", ")));
    }
    text.push_str("\n## Description\n\n");
    text.push_str(if pull.body.trim().is_empty() {
        "(none)"
    } else {
        pull.body.trim()
    });
    match said_on(database, pull) {
        Some(comments) => {
            text.push_str(&format!("\n\n## Conversation ({})\n", comments.len()));
            for comment in comments {
                let what = match &comment.kind {
                    CommentKind::Reply => String::new(),
                    CommentKind::Review(verdict_given) => format!(" ({})", verdict(*verdict_given)),
                    CommentKind::Inline { path, line, .. } => match line {
                        Some(line) => format!(" (on {path}:{line})"),
                        None => format!(" (on {path})"),
                    },
                };
                let bot = if comment.bot { " [bot]" } else { "" };
                text.push_str(&format!(
                    "\n**{}{bot}**{what}, {}:\n{}\n",
                    comment.author,
                    comment.at,
                    comment.body.trim()
                ));
            }
        }
        None => text.push_str("\n\n(The conversation couldn't be fetched from the forge.)"),
    }
    text
}

/// The House note files in `pull`'s repository at its head commit; none if they can't be read.
fn house_files(database: &Database, pull: &Pull) -> Vec<redpen_core::house::HouseNote> {
    let Ok(accounts) = database.accounts() else {
        return vec![];
    };
    accounts
        .iter()
        .find(|account| account.id == pull.account)
        .and_then(|account| redpen_forges::house_notes(account, pull).ok())
        .unwrap_or_default()
}

/// What's been said on `pull`: as Red Pen last fetched it, if nothing's happened since, or else from the Forge, kept
/// for Red Pen too.
fn said_on(database: &Database, pull: &Pull) -> Option<Vec<Comment>> {
    if let Ok(Some(comments)) = database.conversation(&pull.key(), pull.activity) {
        return Some(comments);
    }
    let accounts = database.accounts().ok()?;
    let account = accounts.iter().find(|account| account.id == pull.account)?;
    let comments = redpen_forges::conversation(account, pull).ok()?;
    let _ = database.cache_conversation(&pull.key(), pull.activity, &comments);
    Some(comments)
}

fn verdict(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Approved => "approved",
        Verdict::ChangesRequested => "requested changes",
        Verdict::Commented => "commented",
    }
}

#[cfg(test)]
mod tests {
    use redpen_core::database::Database;
    use redpen_core::{Checks, Forge, Pull, Reviewer, TokenSource};
    use serde_json::{Value, json};

    use super::{
        Polled, USAGE, answer, command, diff_said, poll, poll_command, serve, skill, skill_command,
    };
    use redpen_core::Verdict;
    use redpen_core::local::Checkout;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// A clone of its own in the temporary folder, `main` committed and the branch `lease` off it changing
    /// `pool.rs`, kept from the owner's own git settings.
    fn clone(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("redpen-mcp-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(root.join("pool.rs"), "fn run() {\n    work();\n}\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "--quiet", "-m", "Start"]);
        git(&root, &["switch", "--quiet", "-c", "lease"]);
        std::fs::write(
            root.join("pool.rs"),
            "fn run() {\n    lease();\n    work();\n}\n",
        )
        .unwrap();
        root
    }

    fn git(root: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_string).collect()
    }

    fn pull(number: u64, author: &str) -> Pull {
        let at = "2026-11-04T09:00:00Z".parse().unwrap();
        Pull {
            account: 1,
            viewer: "me".to_string(),
            repo: "acme/api".to_string(),
            number,
            title: format!("Pull {number}"),
            body: "Why it matters.".to_string(),
            branch: format!("b{number}"),
            base: "main".to_string(),
            url: format!("https://github.com/acme/api/pull/{number}"),
            author: author.to_string(),
            draft: false,
            opened: at,
            activity: at,
            head: "h".to_string(),
            last_commit_at: None,
            last_reply: None,
            requested: if author == "me" {
                vec![]
            } else {
                vec![Reviewer::User("me".to_string())]
            },
            reviews: vec![],
            checks: if author == "me" {
                Checks::Failing
            } else {
                Checks::Passing
            },
            conflicts: false,
            followed: false,
            labels: vec![],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
        }
    }

    fn database() -> Database {
        let database = Database::in_memory().unwrap();
        // A host that can't exist, with no token kept for it, so what would ask the Forge fails at once, offline.
        let id = database
            .add_account(Forge::GitHub, "forge.invalid", "me", TokenSource::Keychain)
            .unwrap();
        assert_eq!(id, 1);
        database
            .cache_pulls(1, &[pull(1, "ana"), pull(2, "me")])
            .unwrap();
        database
    }

    fn call(database: &Database, name: &str, arguments: Value) -> String {
        let request = json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        });
        let answer = answer(database, &request).unwrap();
        answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn it_introduces_itself_and_lists_its_tools() {
        let database = database();
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
        );
        let mut output = vec![];
        serve(&database, input.as_bytes(), &mut output).unwrap();
        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "a notification has no answer");
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-03-26");
        let names: Vec<&str> = lines[1]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "review_queue",
                "your_pulls",
                "following",
                "changed",
                "pull_request",
                "notes",
                "add_note",
                "resolve_note",
                "diff"
            ]
        );
    }

    const DIFF: &str = "diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,2 @@
-fn old() {}
+fn new() {}
diff --git a/README.md b/README.md
--- a/README.md
+++ b/README.md
@@ -1 +1,2 @@
 # Red Pen
+More.
";

    #[test]
    fn a_short_diff_is_given_whole_or_one_files_part_of_it() {
        assert_eq!(diff_said(DIFF, None, 10_000), DIFF);
        insta::assert_snapshot!(diff_said(DIFF, Some("README"), 10_000), @"
        diff --git a/README.md b/README.md
        --- a/README.md
        +++ b/README.md
        @@ -1 +1,2 @@
         # Red Pen
        +More.
        ");
        assert_eq!(
            diff_said(DIFF, Some("nowhere"), 10_000),
            "No file in the diff has a path containing nowhere."
        );
    }

    #[test]
    fn a_long_diff_lists_its_files_and_what_each_changes() {
        insta::assert_snapshot!(diff_said(DIFF, None, 100), @"
        The diff is too long to give whole (2 files, 212 characters). Ask for files by `path`:
        - src/lib.rs (+1 -1)
        - README.md (+1 -0)
        ");
    }

    #[test]
    fn an_agent_writes_notes_and_replies_and_reads_them_back_with_the_house_notes() {
        let database = database();
        let words = |line: &str| line.split(' ').map(str::to_string).collect::<Vec<_>>();
        // On a whole file, which needs no diff.
        assert_eq!(
            command(
                &database,
                &words("note acme/api#1 src/pool.rs wrong The lease is never given back.")
            ),
            Ok(
                "Kept as #1. The user sees it in Red Pen's diff; link to it as [src/pool.rs](redpen:note/1)."
                    .to_string()
            )
        );
        command(
            &database,
            &words("note acme/api#2 README.md house Every lease goes through the pool."),
        )
        .unwrap();
        command(
            &database,
            &words("reply acme/api#1 #1 Fixed in the next commit."),
        )
        .unwrap();
        command(&database, &words("resolve 1")).unwrap();
        insta::assert_snapshot!(command(&database, &words("notes acme/api#1")).unwrap(), @"
        #1 wrong · src/pool.rs · by an agent · resolved
          The lease is never given back.
          ↳ #3 an agent: Fixed in the next commit.

        #2 house · README.md · by an agent
          Every lease goes through the pool.
        ");
        assert_eq!(
            command(&database, &words("note acme/api#1 src/pool.rs purple Hmm")),
            Err("No ink called purple: wrong, consider, note or house.".to_string())
        );
    }

    #[test]
    fn every_command_the_usage_names_is_one_the_app_runs() {
        // A command's line is indented two spaces; the lines that carry on its description, more.
        for line in USAGE
            .lines()
            .skip(1)
            .filter(|line| !line.starts_with("   "))
        {
            let word = line.split_whitespace().next().unwrap();
            // `mcp` the app runs before it looks at these.
            if word == "mcp" {
                continue;
            }
            assert!(
                super::COMMANDS.contains(&word),
                "{word} would open the app instead"
            );
        }
    }

    #[test]
    fn the_commands_answer_as_the_tools_do() {
        let database = database();
        let words = |line: &str| line.split(' ').map(str::to_string).collect::<Vec<_>>();
        assert_eq!(
            command(&database, &words("queue")),
            Ok(call(&database, "review_queue", json!({})))
        );
        assert_eq!(
            command(&database, &words("show acme/api#1")),
            Ok(call(
                &database,
                "pull_request",
                json!({ "pull": "acme/api#1" })
            ))
        );
        assert_eq!(
            command(&database, &words("unknown")),
            Err(USAGE.to_string())
        );
    }

    #[test]
    fn the_review_queue_and_your_pulls_come_from_the_cache() {
        let database = database();
        let queue = call(&database, "review_queue", json!({}));
        assert!(queue.contains("## Review Queue (1)"), "{queue}");
        assert!(queue.contains("acme/api#1 Pull 1 — from ana"), "{queue}");
        let yours = call(&database, "your_pulls", json!({ "filter": "is:failing" }));
        assert!(
            yours.contains("## Your Move (1)") && yours.contains("checks failing"),
            "{yours}"
        );
        let none = call(&database, "your_pulls", json!({ "filter": "-is:failing" }));
        assert!(none.contains("## Your Move (0)"), "{none}");
    }

    #[test]
    fn one_pull_request_in_full_by_its_name_or_address() {
        let database = database();
        let by_name = call(&database, "pull_request", json!({ "pull": "acme/api#1" }));
        assert!(
            by_name.starts_with("# Pull 1") && by_name.contains("Why it matters."),
            "{by_name}"
        );
        let by_address = call(
            &database,
            "pull_request",
            json!({ "pull": "https://github.com/acme/api/pull/1/" }),
        );
        assert_eq!(by_name, by_address);
        let missing = call(&database, "pull_request", json!({ "pull": "acme/api#9" }));
        assert!(missing.contains("isn't tracking"), "{missing}");
    }

    #[test]
    fn an_agent_notes_local_changes_by_their_folder_on_the_code_as_it_is_now() {
        let database = database();
        let root = clone("notes");
        let folder = root.display().to_string();
        let kept = command(
            &database,
            &words(&format!(
                "note {folder} pool.rs:2 wrong Leases are never given back."
            )),
        )
        .unwrap();
        assert!(kept.starts_with("Kept as #1."), "{kept}");
        command(
            &database,
            &words(&format!("reply {folder} 1 Released after the job now.")),
        )
        .unwrap();
        insta::assert_snapshot!(command(&database, &words(&format!("notes {folder}"))).unwrap(), @r"
        #1 wrong · pool.rs:2 (new) · by an agent
          on: lease();
          Leases are never given back.
          ↳ #2 an agent: Released after the job now.
        ");
        // Kept on the branch, apart from every pull request's.
        let key = Checkout::open(&root).unwrap().key();
        let notes = database.notes(&key, "anything").unwrap();
        assert_eq!(notes.len(), 2);
    }

    #[test]
    fn poll_hands_over_each_round_once_and_says_when_the_changes_look_good() {
        let database = database();
        let root = clone("poll");
        let key = Checkout::open(&root).unwrap().key();
        let quick = Some(Duration::ZERO);
        assert_eq!(
            poll(&database, &root, quick, Duration::ZERO),
            Ok(Polled::TimedOut)
        );
        database
            .send_round(
                &key,
                Verdict::ChangesRequested,
                "Review of the changes on lease: it needs changes.\n",
            )
            .unwrap();
        database
            .send_round(
                &key,
                Verdict::Approved,
                "Review of the changes on lease: it looks good.\n",
            )
            .unwrap();
        let Ok(Polled::Round(first)) = poll(&database, &root, quick, Duration::ZERO) else {
            panic!("the first round");
        };
        insta::assert_snapshot!(first, @r"
        Review of the changes on lease: it needs changes.

        ---
        Answer each note: fix it, then `redpen reply . <id> <what you changed>` and `redpen resolve <id>`; or reply saying why not and leave it open. Then run `redpen poll .` in the background again.
        ");
        let folder = root.display().to_string();
        let (text, status) =
            poll_command(&database, &words(&format!("poll {folder} --timeout 0"))).unwrap();
        assert_eq!(status, 3, "{text}");
        assert!(text.ends_with("then stop polling."), "{text}");
        assert_eq!(
            poll_command(&database, &words(&format!("poll {folder} --timeout 0"))),
            Ok(("No round was sent before the time ran out.".to_string(), 2))
        );
    }

    #[test]
    fn poll_stops_when_another_branch_is_checked_out_under_it() {
        let database = database();
        let root = clone("switch");
        git(&root, &["switch", "--quiet", "main"]);
        git(&root, &["switch", "--quiet", "lease"]);
        let switching = root.clone();
        let switched = std::thread::spawn(move || {
            // Long enough for poll to have read which branch it's watching, even with every test running at once.
            std::thread::sleep(Duration::from_millis(500));
            git(&switching, &["switch", "--quiet", "--force", "main"]);
        });
        let said = poll(
            &database,
            &root,
            Some(Duration::from_secs(10)),
            Duration::from_millis(5),
        );
        switched.join().unwrap();
        let said = said.unwrap_err();
        assert!(
            said.contains("has main checked out now, not lease"),
            "{said}"
        );
    }

    #[test]
    fn the_skill_is_printed_for_this_version_and_installed_where_asked() {
        let text = skill();
        assert!(text.starts_with("---\nname: redpen\n"));
        assert!(text.contains(redpen_core::VERSION));
        assert!(!text.contains("{version}"));
        assert_eq!(skill_command(&words("skill")), Ok(text.clone()));
        let folder = std::env::temp_dir().join(format!("redpen-skill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let install = format!("skill install {}", folder.display());
        let said = skill_command(&words(&install)).unwrap();
        assert!(said.starts_with("Installed the skill at"), "{said}");
        assert_eq!(
            std::fs::read_to_string(folder.join("SKILL.md")).unwrap(),
            text
        );
        let again = skill_command(&words(&install)).unwrap();
        assert!(again.contains("is up to date"), "{again}");
    }
}
