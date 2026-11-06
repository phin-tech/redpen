//! An Agent: a coding agent of your own, such as Claude Code or Pi, that Red Pen runs beside the lists to talk about
//! pull requests. Red Pen runs the program you already have, signed in as you are, so a conversation is paid for as
//! your own use of it is. It talks to each over the agent's own headless protocol, a line of JSON each way, which
//! comes in two kinds: Claude Code's stream-json, and the RPC that Pi, oh-my-pi and PiG share.
//!
//! The agent is given only Red Pen's own tools. Claude Code gets Red Pen's MCP server and none of its own tools. The
//! Pi family can't be given an MCP server without changing their own settings, so they get their shell, are told
//! to run only the `redpen` command, and work in an empty folder, which steers them but doesn't confine them.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Which program an Agent is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    #[default]
    Claude,
    Pi,
    Omp,
    Pig,
}

/// Everything an Agent needs to start: what to tell it about Red Pen, and how to reach Red Pen's MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Briefing {
    /// Appended to the agent's own system prompt.
    pub prompt: String,
    /// The program that serves Red Pen's MCP when given `mcp`: the app's own binary.
    pub server: String,
}

/// One conversation's session with an agent, so a conversation whose agent was ended goes on where it left off
/// when it starts again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// A UUID, which Claude Code requires and the others accept.
    pub id: String,
    /// Whether the agent has been started with it before, so it's resumed rather than begun.
    pub begun: bool,
}

impl Session {
    /// A session not yet begun, with an id of its own.
    pub fn new() -> Session {
        Session {
            id: uuid(),
            begun: false,
        }
    }
}

impl Default for Session {
    fn default() -> Session {
        Session::new()
    }
}

/// A random (version 4) UUID, from the standard library's randomly seeded hasher, which is random enough to keep
/// sessions apart.
fn uuid() -> String {
    use std::hash::{BuildHasher as _, RandomState};
    let state = RandomState::new();
    let high = state.hash_one(1u8);
    let low = state.hash_one(2u8);
    let bits = (u128::from(high) << 64 | u128::from(low)) & !(0xf000 << 64) & !(0xc000_u128 << 48);
    let bits = bits | 0x4000 << 64 | 0x8000_u128 << 48;
    let hex = format!("{bits:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

impl AgentKind {
    /// Every kind, in the order the Settings window lists them.
    pub const ALL: [AgentKind; 4] = [
        AgentKind::Claude,
        AgentKind::Pi,
        AgentKind::Omp,
        AgentKind::Pig,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AgentKind::Claude => "Claude Code",
            AgentKind::Pi => "Pi",
            AgentKind::Omp => "oh-my-pi",
            AgentKind::Pig => "PiG",
        }
    }

    /// The command that runs it, found on the `PATH`.
    pub fn program(self) -> &'static str {
        match self {
            AgentKind::Claude => "claude",
            AgentKind::Pi => "pi",
            AgentKind::Omp => "omp",
            AgentKind::Pig => "pig",
        }
    }

    /// Whether it can go on with a session after it's been ended. oh-my-pi can't, so it's told what was said instead.
    pub fn resumes(self) -> bool {
        self != AgentKind::Omp
    }

    /// The arguments that start it headless, speaking JSON on stdin and stdout, kept to Red Pen's tools, in `session`.
    pub fn arguments(self, briefing: &Briefing, session: &Session) -> Vec<String> {
        let mut arguments = self.headless(briefing);
        match self {
            AgentKind::Claude if session.begun => {
                arguments.extend(["--resume".to_string(), session.id.clone()]);
            }
            AgentKind::Claude => arguments.extend(["--session-id".to_string(), session.id.clone()]),
            // These make the session if it's missing, and go on with it if it's there.
            AgentKind::Pi | AgentKind::Pig => {
                arguments.extend(["--session-id".to_string(), session.id.clone()]);
            }
            // oh-my-pi resumes only by an id of its own choosing, so each start is a new conversation.
            AgentKind::Omp => arguments.push("--no-session".to_string()),
        }
        arguments
    }

    fn headless(self, briefing: &Briefing) -> Vec<String> {
        match self {
            AgentKind::Claude => {
                // Written out, not built with `json!`, so the keys keep this order however serde_json is built.
                // Its name goes to the server, so the notes it writes say who wrote them.
                let servers = format!(
                    r#"{{"mcpServers":{{"redpen":{{"command":{},"args":["mcp"],"env":{{"REDPEN_AGENT":{}}}}}}}}}"#,
                    Value::from(briefing.server.as_str()),
                    Value::from(self.label())
                );
                [
                    "-p",
                    "--verbose",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--include-partial-messages",
                    // Only Red Pen's server, not every one the person has set up, so it starts quickly.
                    "--strict-mcp-config",
                    "--mcp-config",
                    &servers,
                    // None of its own tools, only Red Pen's server's. Allowing Bash for `redpen` alone isn't enough:
                    // Claude Code runs commands it judges read-only, such as `ls` or `cat`, without asking.
                    "--tools",
                    "",
                    "--allowedTools",
                    "mcp__redpen",
                    "--append-system-prompt",
                    &briefing.prompt,
                ]
                .map(str::to_string)
                .to_vec()
            }
            // oh-my-pi reads `--flag=value`; the others read either, so each takes the form it documents.
            AgentKind::Omp => [
                "--mode=rpc",
                "--tools=bash",
                &format!("--append-system-prompt={}", briefing.prompt),
            ]
            .map(str::to_string)
            .to_vec(),
            AgentKind::Pi | AgentKind::Pig => [
                "--mode",
                "rpc",
                "--tools",
                "bash",
                "--append-system-prompt",
                &briefing.prompt,
            ]
            .map(str::to_string)
            .to_vec(),
        }
    }

    /// The line that sends the agent `message` from the person.
    pub fn say(self, message: &str) -> String {
        match self {
            AgentKind::Claude => json!({
                "type": "user",
                "message": { "role": "user", "content": [{ "type": "text", "text": message }] },
            }),
            AgentKind::Pi | AgentKind::Omp | AgentKind::Pig => {
                json!({ "type": "prompt", "message": message })
            }
        }
        .to_string()
    }

    /// The line that stops what the agent is doing, if its protocol has one. Claude Code's has none; it's stopped by
    /// ending it.
    pub fn stop(self) -> Option<String> {
        match self {
            AgentKind::Claude => None,
            AgentKind::Pi | AgentKind::Omp | AgentKind::Pig => {
                Some(json!({ "type": "abort" }).to_string())
            }
        }
    }

    /// What `line`, from the agent's stdout, says. A line it doesn't know says nothing.
    pub fn hear(self, line: &str) -> Vec<Heard> {
        let Ok(line) = serde_json::from_str::<Value>(line) else {
            return vec![];
        };
        match self {
            AgentKind::Claude => hear_claude(&line),
            AgentKind::Pi | AgentKind::Omp | AgentKind::Pig => hear_pi(&line),
        }
    }
}

/// What an Agent says, as Red Pen shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// More of its reply.
    Text(String),
    /// It's using a tool: which, and with what.
    Tool { name: String, input: String },
    /// It's finished answering, and waits for the next message.
    Done,
    /// It couldn't answer.
    Failed(String),
    /// A line to send straight back: the answer to a question it can't wait on the person for.
    Answer(String),
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn hear_claude(line: &Value) -> Vec<Heard> {
    match line["type"].as_str() {
        // The reply comes as it's written; the tools once their input is whole, in the message that follows.
        Some("stream_event") => {
            let event = &line["event"];
            match (event["type"].as_str(), event["delta"]["type"].as_str()) {
                (Some("content_block_delta"), Some("text_delta")) => text(&event["delta"]["text"])
                    .map(|text| Heard::Text(text.to_string()))
                    .into_iter()
                    .collect(),
                _ => vec![],
            }
        }
        Some("assistant") => line["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "tool_use")
            .map(|block| tool(&block["name"], &block["input"]))
            .collect(),
        Some("result") => {
            if line["is_error"] == true {
                let why = text(&line["result"]).unwrap_or("The agent stopped with an error.");
                vec![Heard::Failed(why.to_string())]
            } else {
                vec![Heard::Done]
            }
        }
        _ => vec![],
    }
}

fn hear_pi(line: &Value) -> Vec<Heard> {
    match line["type"].as_str() {
        Some("message_update") => {
            let event = &line["assistantMessageEvent"];
            match event["type"].as_str() {
                Some("text_delta") => text(&event["delta"])
                    .map(|text| Heard::Text(text.to_string()))
                    .into_iter()
                    .collect(),
                _ => vec![],
            }
        }
        Some("tool_execution_start") => vec![tool(&line["toolName"], &line["args"])],
        // Settled, not ended: a run can end and still go on to retry or a queued message.
        Some("agent_settled") => vec![Heard::Done],
        // An extension's dialog blocks the agent until it's answered. The panel has no way to ask, and the only one
        // allowed is Red Pen's own, so each is turned down: a guard asking to allow a command refuses it.
        Some("extension_ui_request")
            if matches!(
                line["method"].as_str(),
                Some("select" | "confirm" | "input" | "editor")
            ) =>
        {
            let id = line["id"].clone();
            vec![Heard::Answer(
                json!({ "type": "extension_ui_response", "id": id, "cancelled": true }).to_string(),
            )]
        }
        Some("response") if line["success"] == false => {
            let why = text(&line["error"]).unwrap_or("The agent refused the message.");
            vec![Heard::Failed(why.to_string())]
        }
        _ => vec![],
    }
}

/// A tool's use, said briefly: a shell command as it was typed, an MCP tool by its own name and its input.
fn tool(name: &Value, input: &Value) -> Heard {
    let name = name.as_str().unwrap_or("tool");
    let name = name.strip_prefix("mcp__redpen__").unwrap_or(name);
    let input = match input["command"].as_str() {
        Some(command) => command.to_string(),
        None if input.as_object().is_some_and(|input| input.is_empty()) => String::new(),
        None if input.is_null() => String::new(),
        None => input.to_string(),
    };
    Heard::Tool {
        name: name.to_string(),
        input,
    }
}

/// What every Agent is told about Red Pen, and about the pull request being looked at, if one is.
pub fn prompt(command: &str) -> String {
    format!(
        "You're talking with the user inside Red Pen, a Mac app that keeps track of the pull requests waiting on \
         their review and the ones they've opened, across GitHub, Forgejo and Gitea. Answer about those pull \
         requests: what they change, what's been said on them, and what the user might do next. Keep answers short \
         and in Markdown.\n\n\
         Use only Red Pen's tools, and change no file. If you have Red Pen's MCP tools (review_queue, your_pulls, \
         following, changed, pull_request, diff, notes, add_note, resolve_note), use them. Otherwise run Red Pen's \
         command, the only one you may run. Both answer from what Red Pen last fetched, except diff, which asks the \
         forge:\n\
         - `{command} queue [filter]`: the pull requests waiting on the user's review.\n\
         - `{command} mine [filter]`: the user's own open pull requests.\n\
         - `{command} following [filter]`: others in repositories they follow.\n\
         - `{command} changed`: everything new since the user last looked.\n\
         - `{command} show owner/repo#123`: one pull request in full, with its conversation.\n\
         - `{command} diff owner/repo#123 [path]`: its changes, or only the files whose path contains `path`. A \
         long diff lists its files instead; ask for them one at a time.\n\
         - `{command} notes owner/repo#123`: the notes on its changes, with their ids and replies.\n\
         - `{command} note owner/repo#123 path:start-end wrong|consider|note|house text`: writes a note on those \
         lines, numbered as the diff numbers the new side.\n\
         - `{command} reply owner/repo#123 id text` answers a note, and `{command} resolve id` resolves one.\n\
         A filter reads as Red Pen's filter bar does: repo:owner/name, author:login, label:name, is:failing, and \
         words. When the user says \"this one\", they mean the pull request they're looking at, which each message \
         names.\n\n\
         Notes are how you mark up a pull request: the user sees them on the lines in Red Pen's diff, in ink. Use \
         wrong (red) only for a real problem, consider for an improvement, note (pencil) for an explanation, and \
         house (blue) for lasting knowledge about the code that would matter in any pull request touching it. A \
         house note you write is a draft until the user proposes it as a file in docs/house-notes; the notes tool \
         gives the team's files too, and they're to be followed. Read \
         the notes before reviewing, answer the user's notes when asked, and resolve a Finding once the code fixes \
         it. Keep each note short and about its lines; say the rest in the conversation. Review comments from the forge show in the diff too, and `show` gives them with the file \
         and line each is on; you can't answer on the forge, only talk them over. When the user replies to a \
         note in the diff, their message names it: answer in the conversation, and reply to the note, resolve it or \
         write new ones as that calls for. When you mention a \
         note, link to it as `[path:line](redpen:note/id)`, with its id: the user clicks that to see it in the diff."
    )
}

/// `message` with the pull request being looked at, by `owner/repo#number`, named before it.
pub fn about(message: &str, looking_at: Option<&str>) -> String {
    match looking_at {
        Some(pull) => format!("(I'm looking at {pull}.)\n\n{message}"),
        None => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{AgentKind, Briefing, Heard, Session, about};

    fn heard(kind: AgentKind, lines: &str) -> Vec<Heard> {
        lines.lines().flat_map(|line| kind.hear(line)).collect()
    }

    /// Lines from a real Claude Code run, cut down to what's read: a tool, then a reply.
    const CLAUDE: &str = r#"{"type":"system","subtype":"init","session_id":"cbec8e43"}
{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"Bash","input":{}}}}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"command\": \"redpen"}}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"redpen show a/b#1","description":"Show it"}}]}}
{"type":"user","message":{"content":[{"tool_use_id":"t1","type":"tool_result","content":"hi","is_error":false}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"mcp__redpen__pull_request","input":{"pull":"a/b#1"}}]}}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"It "}}}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"adds tests."}}}
{"type":"assistant","message":{"content":[{"type":"text","text":"It adds tests."}]}}
{"type":"rate_limit_event"}
{"type":"result","subtype":"success","is_error":false,"result":"It adds tests.","session_id":"cbec8e43"}"#;

    /// Lines from Pi's RPC documentation, cut down the same way.
    const PI: &str = r#"{"id":"1","type":"response","command":"prompt","success":true}
{"type":"agent_start"}
{"type":"message_update","assistantMessageEvent":{"type":"toolcall_start","contentIndex":1,"id":"c1","toolName":"bash"}}
{"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"redpen diff a/b#1"}}
{"type":"tool_execution_end","toolCallId":"c1","toolName":"bash","result":{}}
{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"It "}}
{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"adds tests."}}
{"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"It adds tests."}}
{"type":"agent_end","messages":[],"willRetry":false}
{"type":"agent_settled"}"#;

    #[test]
    fn claude_code_is_heard_replying_and_using_tools_then_finishing() {
        assert_eq!(
            heard(AgentKind::Claude, CLAUDE),
            vec![
                Heard::Tool {
                    name: "Bash".into(),
                    input: "redpen show a/b#1".into()
                },
                Heard::Tool {
                    name: "pull_request".into(),
                    input: r#"{"pull":"a/b#1"}"#.into()
                },
                Heard::Text("It ".into()),
                Heard::Text("adds tests.".into()),
                Heard::Done,
            ]
        );
    }

    #[test]
    fn pi_and_its_kin_are_heard_the_same_way() {
        let expected = vec![
            Heard::Tool {
                name: "bash".into(),
                input: "redpen diff a/b#1".into(),
            },
            Heard::Text("It ".into()),
            Heard::Text("adds tests.".into()),
            Heard::Done,
        ];
        for kind in [AgentKind::Pi, AgentKind::Omp, AgentKind::Pig] {
            assert_eq!(heard(kind, PI), expected, "{kind:?}");
        }
    }

    #[test]
    fn an_agent_that_fails_says_why() {
        let claude = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"Out of credit"}"#;
        assert_eq!(
            heard(AgentKind::Claude, claude),
            vec![Heard::Failed("Out of credit".into())]
        );
        let pi = r#"{"type":"response","command":"prompt","success":false,"error":"No model"}"#;
        assert_eq!(
            heard(AgentKind::Pi, pi),
            vec![Heard::Failed("No model".into())]
        );
    }

    #[test]
    fn an_extensions_question_is_turned_down_and_its_news_ignored() {
        let lines = r#"{"type":"extension_ui_request","id":"u1","method":"confirm","title":"Allow rm?"}
{"type":"extension_ui_request","id":"u2","method":"setStatus","statusKey":"plannotator"}"#;
        let [Heard::Answer(answer)] = &heard(AgentKind::Pi, lines)[..] else {
            panic!("one answer");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(answer).unwrap(),
            serde_json::json!({ "type": "extension_ui_response", "id": "u1", "cancelled": true })
        );
    }

    #[test]
    fn lines_that_are_not_json_say_nothing() {
        assert_eq!(heard(AgentKind::Claude, "Loading…\n\n{"), vec![]);
    }

    #[test]
    fn each_agent_is_sent_a_message_in_its_own_protocol() {
        let sent =
            |kind: AgentKind| serde_json::from_str::<serde_json::Value>(&kind.say("Hi")).unwrap();
        assert_eq!(
            sent(AgentKind::Claude),
            serde_json::json!({
                "type": "user",
                "message": { "role": "user", "content": [{ "type": "text", "text": "Hi" }] },
            })
        );
        for kind in [AgentKind::Pi, AgentKind::Omp, AgentKind::Pig] {
            assert_eq!(
                sent(kind),
                serde_json::json!({ "type": "prompt", "message": "Hi" })
            );
        }
    }

    #[test]
    fn each_agent_starts_headless_with_only_red_pens_tools() {
        let briefing = Briefing {
            prompt: "Be brief.".into(),
            server: "/Applications/Red Pen.app/Contents/MacOS/redpen".into(),
        };
        let session = Session {
            id: "S".into(),
            begun: false,
        };
        insta::assert_snapshot!(
            AgentKind::ALL
                .map(|kind| format!("{} {}", kind.program(), kind.arguments(&briefing, &session).join(" ")))
                .join("\n"),
            @r#"
        claude -p --verbose --input-format stream-json --output-format stream-json --include-partial-messages --strict-mcp-config --mcp-config {"mcpServers":{"redpen":{"command":"/Applications/Red Pen.app/Contents/MacOS/redpen","args":["mcp"],"env":{"REDPEN_AGENT":"Claude Code"}}}} --tools  --allowedTools mcp__redpen --append-system-prompt Be brief. --session-id S
        pi --mode rpc --tools bash --append-system-prompt Be brief. --session-id S
        omp --mode=rpc --tools=bash --append-system-prompt=Be brief. --no-session
        pig --mode rpc --tools bash --append-system-prompt Be brief. --session-id S
        "#
        );
    }

    #[test]
    fn a_conversation_started_before_is_resumed_where_the_agent_can() {
        let briefing = Briefing {
            prompt: String::new(),
            server: String::new(),
        };
        let session = Session {
            id: "S".into(),
            begun: true,
        };
        let tail = |kind: AgentKind| {
            let arguments = kind.arguments(&briefing, &session);
            arguments[arguments.len() - 2..].join(" ")
        };
        assert_eq!(tail(AgentKind::Claude), "--resume S");
        assert_eq!(tail(AgentKind::Pi), "--session-id S");
        assert_eq!(tail(AgentKind::Pig), "--session-id S");
        assert!(tail(AgentKind::Omp).ends_with("--no-session"));
    }

    #[test]
    fn each_session_has_a_uuid_of_its_own() {
        let (one, two) = (Session::new().id, Session::new().id);
        assert_ne!(one, two);
        let shape: Vec<usize> = one.split('-').map(str::len).collect();
        assert_eq!(shape, [8, 4, 4, 4, 12]);
        assert_eq!(&one[14..15], "4", "version 4");
        assert!("89ab".contains(&one[19..20]), "the variant");
    }

    #[test]
    fn a_message_names_the_pull_request_being_looked_at() {
        assert_eq!(
            about("Is it safe?", Some("a/b#1")),
            "(I'm looking at a/b#1.)\n\nIs it safe?"
        );
        assert_eq!(about("Is it safe?", None), "Is it safe?");
    }
}
