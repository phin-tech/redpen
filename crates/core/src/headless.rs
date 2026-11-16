//! An Agent asked one thing with no window, for `redpen review`: the agent chosen in Settings, started as the Agent
//! panel starts it (Typecase's `typecase::agent`, over `typecase_agent`'s protocols), in the panel's folder, in the
//! conversation the panel keeps for the same topic, so what it said is there to read when the pull request is next
//! opened. It's given one message, and ended once it's answered.
//!
//! The panel's own running is GPUI's and private to Typecase, so this is the same steps over `typecase_agent`'s public
//! parts: [`Talk`] for the protocol, [`transcript`] for the conversation's file, and [`path`] for the agent's `PATH`.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use typecase_agent::transcript::{self, Entry};
use typecase_agent::{AcpAgent, AgentKind, Briefing, Chosen, Heard, Session, Talk, path};

/// Why an Agent couldn't answer.
#[derive(Debug, thiserror::Error)]
pub enum HeadlessError {
    #[error("{0} isn't installed, or isn't on your shell's PATH")]
    NotInstalled(String),
    #[error("Choose the ACP agent to run in Settings")]
    NoAcpAgent,
    #[error("{path}: {error}")]
    Disk {
        path: PathBuf,
        error: std::io::Error,
    },
    #[error("the agent couldn't answer: {0}")]
    Failed(String),
    #[error("the agent stopped before it answered{}", tail(.0))]
    Stopped(String),
    #[error("the agent took longer than {} minutes, and was stopped", .0.as_secs() / 60)]
    TimedOut(Duration),
    #[error("it was stopped")]
    Cancelled,
    #[error("the agent answered without using a tool, so it read nothing: {0}")]
    NoTools(String),
}

/// What the agent wrote on stderr last, after a colon, for saying why it stopped.
fn tail(complaints: &str) -> String {
    let complaints = complaints.trim();
    if complaints.is_empty() {
        String::new()
    } else {
        format!(": {complaints}")
    }
}

/// One message for an Agent, and everything about how it's run.
#[derive(Debug, Clone)]
pub struct Ask {
    pub kind: AgentKind,
    /// The ACP agent chosen in Settings, when `kind` is one.
    pub acp: Option<AcpAgent>,
    pub briefing: Briefing,
    pub chosen: Chosen,
    /// Where the agent works: the panel's folder, so a session begun here goes on there.
    pub folder: PathBuf,
    /// The app's command, linked into the folder's `bin` for an agent with a shell: its name and the binary.
    pub command: (String, PathBuf),
    /// The conversation's file, which what's said is added to; none keeps nothing.
    pub conversation: Option<PathBuf>,
    /// What's being asked about, as `owner/repo#12`, which the message names as the panel's do.
    pub topic: String,
    pub message: String,
    pub timeout: Duration,
    /// How many tool calls the agent may make before it's stopped and told to answer with what it has; none is no
    /// limit.
    pub max_tool_calls: Option<usize>,
    /// Said to the agent after the message, but not kept in the conversation as what the person asked: what's known
    /// about the thing asked about, such as a failing check's log.
    pub context: Option<String>,
    /// What this run of the agent is for, put after its name in what it writes (`oh-my-pi · concurrency`), so its
    /// notes say which it was when several are asked at once.
    pub role: Option<String>,
    /// The answer counts only if the agent used a tool first: one asked to review that reads nothing hasn't, whatever
    /// it says, as an agent that can't find its tools does.
    pub needs_tools: bool,
    /// Set from elsewhere to stop the agent before it answers, as the app does when its review is stopped or it quits.
    pub stop: Option<Arc<AtomicBool>>,
}

/// How often a running agent is checked for having been stopped: often enough to be ended within the moment an app
/// is given to quit in.
const STOP_CHECK: Duration = Duration::from_millis(100);

/// What's said to an agent that's used its tool calls, once it's stopped: it answers without them.
const WRAP_UP: &str = "You've used all the tool calls you're allowed. Don't read or search any more. If you found \
a real problem, record it now with the tool you were given for that (the notes tool, or report_finding), which you may \
still use for that and nothing else. Then answer with what you've already read: say what you found, and say plainly \
what you didn't get to check.";

/// What the agent said, as it says it: its answer, the lines to add to the conversation, the lines to send it back,
/// and whether it's finished. Kept apart from the process so it can be tested with what an agent might say.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Hearing {
    pub answer: String,
    pub entries: Vec<Entry>,
    pub replies: Vec<String>,
    pub ended: Option<Result<(), String>>,
    /// The session an ACP agent named, to go on with next time.
    pub session: Option<String>,
    /// How many tools it has used.
    pub tools: usize,
}

impl Hearing {
    pub fn hear(&mut self, kind: AgentKind, heard: Heard) {
        match heard {
            Heard::Text(text) => {
                self.answer.push_str(&text);
                match self.entries.last_mut() {
                    Some(Entry::Agent(said)) => said.push_str(&text),
                    _ => self.entries.push(Entry::Agent(text)),
                }
            }
            Heard::Tool { name, input, .. } => {
                self.tools += 1;
                // The answer kept is what it said after its last tool, as the panel shows its last words last.
                self.answer.clear();
                self.entries.push(Entry::Tool { name, input });
            }
            Heard::Done => self.ended = Some(Ok(())),
            Heard::Failed(why) => {
                self.entries.push(Entry::Failed(why.clone()));
                self.ended = Some(Err(why));
            }
            Heard::Answer(line) => self.replies.push(line),
            Heard::Session(id) => {
                self.entries.push(Entry::Session {
                    agent: kind,
                    id: id.clone(),
                });
                self.session = Some(id);
            }
            Heard::Thought(_)
            | Heard::ToolEnded { .. }
            | Heard::Usage { .. }
            | Heard::Settings(_)
            | Heard::Commands(_) => {}
        }
    }
}

/// The session to start `kind` in: the conversation's last, if it was `kind`'s, or a new one.
pub fn session_for(kind: AgentKind, entries: &[Entry]) -> (Session, bool) {
    match transcript::session(entries) {
        Some((had, id)) if had == kind => (Session::begun(id), false),
        _ => (Session::new(), true),
    }
}

/// Asks the agent `ask.message` and waits for its answer, keeping what's said in the conversation's file. The answer
/// is what it said last, after its last tool.
pub fn ask(ask: &Ask) -> Result<String, HeadlessError> {
    let disk = |path: &Path| {
        let path = path.to_path_buf();
        move |error| HeadlessError::Disk { path, error }
    };
    let folder = &ask.folder;
    path::link_command(folder, &ask.command.0, &ask.command.1).map_err(disk(folder))?;
    let search = path::search_path(&folder.join("bin"));
    let (name, label) = match (&ask.acp, ask.kind) {
        (Some(acp), AgentKind::Acp) => (acp.command.clone(), acp.label.clone()),
        (None, AgentKind::Acp) => return Err(HeadlessError::NoAcpAgent),
        (_, kind) => (kind.program().to_string(), kind.label().to_string()),
    };
    let program =
        path::find(&name, &search).ok_or_else(|| HeadlessError::NotInstalled(name.clone()))?;
    // ACP asks for where the agent works as an absolute path.
    let cwd = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.clone());
    let mcp = matches!(ask.kind, AgentKind::Pi | AgentKind::Pig)
        && path::has_builtin_mcp(&program, &search);
    if mcp && let Some((file, config)) = ask.kind.project_mcp(&ask.briefing, &label) {
        let file = folder.join(file);
        file.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, config))
            .map_err(disk(&file))?;
    }

    let earlier = match &ask.conversation {
        Some(file) => transcript::read(file).map_err(disk(file))?,
        None => vec![],
    };
    let (session, new) = session_for(ask.kind, &earlier);
    let mut kept = vec![];
    if new && ask.kind.takes_session_id() {
        kept.push(Entry::Session {
            agent: ask.kind,
            id: session.id.clone(),
        });
    }
    kept.push(Entry::You(ask.message.clone()));
    keep(ask, &kept)?;

    let arguments = match &ask.acp {
        Some(acp) if ask.kind == AgentKind::Acp => acp.args.clone(),
        _ => ask
            .kind
            .arguments(&ask.briefing, &session, mcp, &ask.chosen),
    };
    let (mut talk, opening) = Talk::new(
        ask.kind,
        &ask.briefing,
        &label,
        &session,
        &cwd.to_string_lossy(),
        &ask.chosen,
    );
    let mut command = Command::new(&program);
    command
        .args(arguments)
        .current_dir(folder)
        .env("PATH", &search)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(acp) = &ask.acp {
        command.envs(&acp.env);
    }
    // So what it writes through the app's command says who wrote it, as the MCP server's does.
    if let Some(variable) = &ask.briefing.server.agent_variable {
        match &ask.role {
            Some(role) => command.env(variable, format!("{label} · {role}")),
            None => command.env(variable, &label),
        };
    }
    let mut child = Ended(command.spawn().map_err(disk(&program))?);
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) = (
        child.0.stdin.take(),
        child.0.stdout.take(),
        child.0.stderr.take(),
    ) else {
        return Err(HeadlessError::Stopped(String::new()));
    };
    let complaints = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        // Only the end matters, for saying why it stopped.
        let cut = text.floor_char_boundary(text.len().saturating_sub(2000));
        text[cut..].to_string()
    });
    let (lines, heard) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if lines.send(line).is_err() {
                break;
            }
        }
    });

    let mut write = |line: &str| writeln!(stdin, "{line}").and_then(|()| stdin.flush());
    let mut message = typecase_agent::about(&ask.message, Some(&ask.topic));
    if let Some(context) = &ask.context {
        message.push_str("\n\n");
        message.push_str(context);
    }
    let stopped = |error: std::io::Error| HeadlessError::Stopped(error.to_string());
    for line in opening.iter().chain(&talk.say(&message)) {
        write(line).map_err(stopped)?;
    }
    let deadline = Instant::now() + ask.timeout;
    let mut hearing = Hearing::default();
    let mut limit = Limit::Under;
    let ended = loop {
        if ask
            .stop
            .as_ref()
            .is_some_and(|stop| stop.load(Ordering::Relaxed))
        {
            break Err(HeadlessError::Cancelled);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let line = match heard.recv_timeout(left.min(STOP_CHECK)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) if left > STOP_CHECK => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                break Err(HeadlessError::TimedOut(ask.timeout));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                drop(child);
                let said = complaints.join().unwrap_or_default();
                break Err(HeadlessError::Stopped(said));
            }
        };
        for heard in talk.hear(&line) {
            hearing.hear(ask.kind, heard);
        }
        // An ACP agent sets up its session through these, and is only asked once it has.
        let replied = std::mem::take(&mut hearing.replies)
            .iter()
            .try_for_each(|reply| write(reply));
        if let Err(error) = replied {
            break Err(stopped(error));
        }
        match (hearing.ended.take(), limit) {
            // The turn it was stopped in is over, or it failed in being stopped: it's asked to answer.
            (Some(_), Limit::Stopping) => {
                limit = Limit::Answering;
                hearing.answer.clear();
                let said = talk.say(WRAP_UP).iter().try_for_each(|line| write(line));
                if let Err(error) = said {
                    break Err(stopped(error));
                }
            }
            (Some(Ok(())), _) if ask.needs_tools && hearing.tools == 0 => {
                break Err(HeadlessError::NoTools(hearing.answer.trim().to_string()));
            }
            (Some(Ok(())), _) => break Ok(()),
            (Some(Err(why)), _) => break Err(HeadlessError::Failed(why)),
            // Used its tool calls and still going: stopped, and then asked to answer without them.
            (None, Limit::Under)
                if ask.max_tool_calls.is_some_and(|most| hearing.tools >= most) =>
            {
                match talk.stop() {
                    Some(stop) => {
                        limit = Limit::Stopping;
                        if let Err(error) = write(&stop) {
                            break Err(stopped(error));
                        }
                    }
                    // Nothing to stop it with: it's told over what it's doing.
                    None => {
                        limit = Limit::Answering;
                        hearing.answer.clear();
                        let said = talk.say(WRAP_UP).iter().try_for_each(|line| write(line));
                        if let Err(error) = said {
                            break Err(stopped(error));
                        }
                    }
                }
            }
            (None, _) => {}
        }
    };
    // A failure the agent said is kept already; one it didn't say is kept too, so the conversation shows why the
    // message has no answer.
    if let Err(error) = &ended
        && !matches!(error, HeadlessError::Failed(_))
    {
        hearing.entries.push(Entry::Failed(error.to_string()));
    }
    keep(ask, &hearing.entries)?;
    ended.map(|()| {
        let answer = hearing.answer.trim().to_string();
        match (limit, ask.max_tool_calls) {
            (Limit::Under, _) | (_, None) => answer,
            (_, Some(most)) => format!(
                "{answer}\n\n_Stopped after {most} tool calls, as set: this is what it had by then._"
            ),
        }
    })
}

/// Where the agent is with its tool calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Limit {
    /// It hasn't used them all.
    Under,
    /// It has, and has been told to stop: its turn is over once it says so.
    Stopping,
    /// It's been asked to answer without them.
    Answering,
}

/// Adds `entries` to the conversation's file, if one's kept.
fn keep(ask: &Ask, entries: &[Entry]) -> Result<(), HeadlessError> {
    let Some(file) = &ask.conversation else {
        return Ok(());
    };
    transcript::append(file, entries).map_err(|error| HeadlessError::Disk {
        path: file.clone(),
        error,
    })
}

/// The agent's process, ended when it's dropped, however the asking ends.
struct Ended(Child);

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::{Ask, HeadlessError, Hearing, session_for};
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    use typecase_agent::transcript::{self, Entry};
    use typecase_agent::{AgentKind, Briefing, Chosen, Heard, Server};

    #[test]
    fn the_answer_is_what_the_agent_said_after_its_last_tool() {
        let mut hearing = Hearing::default();
        for heard in [
            Heard::Text("Looking. ".into()),
            Heard::Tool {
                id: "1".into(),
                name: "diff".into(),
                input: "acme/api#1".into(),
            },
            Heard::Text("It's ".into()),
            Heard::Text("ready.".into()),
            Heard::Done,
        ] {
            hearing.hear(AgentKind::Claude, heard);
        }
        assert_eq!(hearing.answer, "It's ready.");
        assert_eq!(hearing.ended, Some(Ok(())));
        assert_eq!(
            hearing.entries,
            vec![
                Entry::Agent("Looking. ".into()),
                Entry::Tool {
                    name: "diff".into(),
                    input: "acme/api#1".into()
                },
                Entry::Agent("It's ready.".into()),
            ]
        );
    }

    #[test]
    fn a_failure_ends_the_asking_and_is_kept_in_the_conversation() {
        let mut hearing = Hearing::default();
        hearing.hear(AgentKind::Pi, Heard::Failed("No credit".into()));
        assert_eq!(hearing.ended, Some(Err("No credit".into())));
        assert_eq!(hearing.entries, vec![Entry::Failed("No credit".into())]);
    }

    #[test]
    fn lines_to_send_back_and_a_named_session_are_kept_for_the_runner() {
        let mut hearing = Hearing::default();
        hearing.hear(AgentKind::Acp, Heard::Answer("{\"id\":1}".into()));
        hearing.hear(AgentKind::Acp, Heard::Session("s-1".into()));
        assert_eq!(hearing.replies, vec!["{\"id\":1}".to_string()]);
        assert_eq!(hearing.session.as_deref(), Some("s-1"));
        assert_eq!(
            hearing.entries,
            vec![Entry::Session {
                agent: AgentKind::Acp,
                id: "s-1".into()
            }]
        );
    }

    /// An agent folder whose `bin` has a `claude` that runs `script`, which the runner finds before the real one.
    fn fake_claude(name: &str, script: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("headless-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("bin")).unwrap();
        let claude = folder.join("bin/claude");
        fs::write(&claude, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
        folder
    }

    fn asking(folder: &Path, timeout: Duration) -> Ask {
        Ask {
            kind: AgentKind::Claude,
            acp: None,
            briefing: Briefing::new("Be brief.", Server::new("redpen", "/bin/echo")),
            chosen: Chosen::default(),
            folder: folder.to_path_buf(),
            command: ("redpen".into(), PathBuf::from("/bin/echo")),
            conversation: Some(folder.join("conversations/acme/api#1.jsonl")),
            topic: "acme/api#1".into(),
            message: "Review this pull request.".into(),
            timeout,
            max_tool_calls: None,
            context: None,
            role: None,
            needs_tools: false,
            stop: None,
        }
    }

    fn kept(ask: &Ask) -> Vec<Entry> {
        transcript::read(ask.conversation.as_ref().unwrap()).unwrap()
    }

    #[test]
    fn an_agent_is_asked_once_and_its_answer_is_kept_in_the_conversation() {
        // It reads the message, then answers as Claude Code's stream-json does.
        let folder = fake_claude(
            "answered",
            r#"read message
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__redpen__diff","input":{"pull":"acme/api#1"}}]}}'
echo '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Ready to merge."}}}'
echo '{"type":"result","is_error":false}'
sleep 30"#,
        );
        let ask = asking(&folder, Duration::from_secs(20));
        assert_eq!(super::ask(&ask).unwrap(), "Ready to merge.");
        let kept = kept(&ask);
        assert!(matches!(
            &kept[0],
            Entry::Session {
                agent: AgentKind::Claude,
                ..
            }
        ));
        assert_eq!(kept[1], Entry::You("Review this pull request.".into()));
        assert!(matches!(&kept[2], Entry::Tool { name, .. } if name == "diff"));
        assert_eq!(kept[3], Entry::Agent("Ready to merge.".into()));
    }

    #[test]
    fn an_agent_that_uses_all_its_tool_calls_is_told_to_answer_with_what_it_has() {
        // Three tools at once, then it waits for what it's said next, and answers by what that was.
        let folder = fake_claude(
            "limited",
            r#"read message
for id in t1 t2 t3; do
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"'$id'","name":"mcp__redpen__diff","input":{}}]}}'
done
read wrapup
case "$wrapup" in
*"used all the tool calls"*) text="Wrapped up." ;;
*) text="Not told." ;;
esac
echo '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"'"$text"'"}}}'
echo '{"type":"result","is_error":false}'
sleep 30"#,
        );
        let mut ask = asking(&folder, Duration::from_secs(20));
        ask.max_tool_calls = Some(2);
        let answer = super::ask(&ask).unwrap();
        assert!(answer.starts_with("Wrapped up."), "{answer}");
        assert!(answer.contains("Stopped after 2 tool calls"), "{answer}");
    }

    #[test]
    fn an_agent_under_its_tool_calls_is_not_told_anything_and_its_answer_is_as_it_said() {
        let folder = fake_claude(
            "under",
            r#"read message
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__redpen__diff","input":{}}]}}'
echo '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Fine."}}}'
echo '{"type":"result","is_error":false}'
sleep 30"#,
        );
        let mut ask = asking(&folder, Duration::from_secs(20));
        ask.max_tool_calls = Some(5);
        assert_eq!(super::ask(&ask).unwrap(), "Fine.");
    }

    #[test]
    fn an_agent_that_stops_without_answering_says_why_and_the_conversation_keeps_it() {
        let folder = fake_claude("stopped", "read message\necho 'Not logged in' >&2\nexit 1");
        let ask = asking(&folder, Duration::from_secs(20));
        let error = super::ask(&ask).unwrap_err();
        assert!(matches!(&error, HeadlessError::Stopped(said) if said.contains("Not logged in")));
        assert!(
            matches!(kept(&ask).last(), Some(Entry::Failed(why)) if why.contains("Not logged in"))
        );
    }

    #[test]
    fn an_agent_that_takes_too_long_is_stopped() {
        let folder = fake_claude("slow", "read message\nsleep 30");
        let ask = asking(&folder, Duration::from_millis(300));
        assert!(matches!(super::ask(&ask), Err(HeadlessError::TimedOut(_))));
    }

    #[test]
    fn an_agent_that_must_read_and_answers_without_a_tool_has_not_answered() {
        let folder = fake_claude(
            "toolless",
            r#"read message
echo '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"I have no tools."}}}'
echo '{"type":"result","is_error":false}'
sleep 30"#,
        );
        let mut ask = asking(&folder, Duration::from_secs(20));
        ask.needs_tools = true;
        let error = super::ask(&ask).unwrap_err();
        assert!(matches!(&error, HeadlessError::NoTools(said) if said == "I have no tools."));
        assert!(
            matches!(kept(&ask).last(), Some(Entry::Failed(why)) if why.contains("without using a tool"))
        );
    }

    #[test]
    fn an_agent_is_stopped_when_asked_to_and_the_conversation_says_so() {
        let folder = fake_claude("stopping", "read message\nsleep 30");
        let mut ask = asking(&folder, Duration::from_secs(20));
        let stop = Arc::new(AtomicBool::new(false));
        ask.stop = Some(stop.clone());
        let started = Instant::now();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            stop.store(true, Ordering::Relaxed);
        });
        assert!(matches!(super::ask(&ask), Err(HeadlessError::Cancelled)));
        stopper.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(matches!(kept(&ask).last(), Some(Entry::Failed(why)) if why.contains("stopped")));
    }

    #[test]
    fn a_conversation_goes_on_in_its_session_when_the_agent_is_the_same() {
        let entries = [
            Entry::Session {
                agent: AgentKind::Claude,
                id: "abc".into(),
            },
            Entry::You("Hi".into()),
        ];
        let (session, new) = session_for(AgentKind::Claude, &entries);
        assert_eq!(
            (session.id.as_str(), session.begun, new),
            ("abc", true, false)
        );
        let (session, new) = session_for(AgentKind::Pi, &entries);
        assert!(!session.begun && new);
    }
}
