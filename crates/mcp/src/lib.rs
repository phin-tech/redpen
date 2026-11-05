//! Red Pen's lists for agents: a Model Context Protocol server on stdin and stdout, reading what Red Pen keeps in
//! its database. It reads only; it never asks a Forge itself, so its answers are as fresh as Red Pen's last
//! refresh, and it works with Red Pen closed. `"Red Pen" mcp` runs it.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use jiff::Timestamp;
use redpen_core::database::Database;
use redpen_core::{Change, CommentKind, Item, Lists, Narrow, Section, Verdict, mark_said};
use serde_json::{Value, json};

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
    ])
}

fn call(database: &Database, name: &str, arguments: &Value) -> Result<String, String> {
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
        _ => Err(format!("No tool called {name}.")),
    }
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
    match database.conversation(&pull.key(), pull.activity) {
        Ok(Some(comments)) => {
            text.push_str(&format!("\n\n## Conversation ({})\n", comments.len()));
            for comment in comments {
                let what = match &comment.kind {
                    CommentKind::Reply => String::new(),
                    CommentKind::Review(verdict_given) => format!(" ({})", verdict(*verdict_given)),
                    CommentKind::Inline { path, line } => match line {
                        Some(line) => format!(" (on {path}:{line})"),
                        None => format!(" (on {path})"),
                    },
                };
                let bot = if comment.bot { " [bot]" } else { "" };
                text.push_str(&format!("\n**{}{bot}**{what}, {}:\n{}\n", comment.author, comment.at, comment.body.trim()));
            }
        }
        _ => text.push_str(
            "\n\n(Red Pen hasn't fetched the conversation since the last activity; preview it in Red Pen to.)",
        ),
    }
    text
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

    use super::{answer, serve};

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
        let id = database
            .add_account(Forge::GitHub, "github.com", "me", TokenSource::Gh)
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
                "pull_request"
            ]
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
}
