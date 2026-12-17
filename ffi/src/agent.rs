//! The Agent panel's conversation: the agent chosen in Settings, started as the GPUI app's panel starts it (over
//! `typecase_agent`), given Red Pen's MCP server on the data this app was opened on, and kept running between
//! messages. What it says reaches Swift as it says it, through [`AgentListener`], and is kept in the conversation's
//! file as the panel keeps it.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use redpen_core::Settings;
use redpen_core::headless::{Hearing, session_for};
use typecase_agent::transcript::{self, Entry};
use typecase_agent::{AgentKind, Briefing, Heard, Server, Talk, path};

use crate::{Core, FfiError};

/// Something the agent did, as it does it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AgentEvent {
    /// More of its reply.
    Text {
        text: String,
    },
    /// More of its thinking.
    Thought {
        text: String,
    },
    /// It's using a tool.
    Tool {
        id: String,
        name: String,
        label: String,
    },
    ToolEnded {
        id: String,
        failed: bool,
    },
    /// It's finished answering, and waits for the next message.
    Done,
    /// It couldn't answer.
    Failed {
        why: String,
    },
    /// Its process ended, with the end of what it complained of.
    Ended {
        why: String,
    },
}

/// Hears an agent's events, on a thread of the engine's.
#[uniffi::export(with_foreign)]
pub trait AgentListener: Send + Sync {
    fn heard(&self, event: AgentEvent);
}

/// One line of a kept conversation, to show it again.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AgentLine {
    You { text: String },
    Agent { text: String },
    Tool { label: String },
    Failed { why: String },
}

fn event(heard: &Heard) -> Option<AgentEvent> {
    Some(match heard {
        Heard::Text(text) => AgentEvent::Text { text: text.clone() },
        Heard::Thought(text) => AgentEvent::Thought { text: text.clone() },
        Heard::Tool { id, name, input } => AgentEvent::Tool {
            id: id.clone(),
            name: name.clone(),
            label: typecase_agent::tool_label(input),
        },
        Heard::ToolEnded { id, failed } => AgentEvent::ToolEnded {
            id: id.clone(),
            failed: *failed,
        },
        Heard::Done => AgentEvent::Done,
        Heard::Failed(why) => AgentEvent::Failed { why: why.clone() },
        Heard::Answer(_)
        | Heard::Session(_)
        | Heard::Usage { .. }
        | Heard::Settings(_)
        | Heard::Commands(_) => return None,
    })
}

fn disk(path: &Path) -> impl FnOnce(std::io::Error) -> FfiError + '_ {
    move |error| FfiError::Other(format!("{}: {error}", path.display()))
}

/// A running agent, talked to about one topic. Ended when it's dropped.
#[derive(uniffi::Object)]
pub struct AgentSession {
    talk: Arc<Mutex<Talk>>,
    stdin: Arc<Mutex<ChildStdin>>,
    child: Mutex<Child>,
    conversation: PathBuf,
    topic: Option<String>,
}

impl Drop for AgentSession {
    fn drop(&mut self) {
        let child = self
            .child
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn write(stdin: &Mutex<ChildStdin>, lines: &[String]) -> std::io::Result<()> {
    let mut stdin = stdin
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for line in lines {
        writeln!(stdin, "{line}")?;
    }
    stdin.flush()
}

#[uniffi::export]
impl AgentSession {
    /// Sends the agent `message`, kept in the conversation as what you asked.
    pub fn send(&self, message: String) -> Result<(), FfiError> {
        transcript::append(&self.conversation, &[Entry::You(message.clone())])
            .map_err(disk(&self.conversation))?;
        let lines = self
            .talk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .say(&typecase_agent::about(&message, self.topic.as_deref()));
        write(&self.stdin, &lines).map_err(|error| FfiError::Other(error.to_string()))
    }

    /// Stops the agent answering, if it can be stopped without ending it, and says whether it could. Claude Code
    /// can't, so the app ends it instead, and its conversation is resumed at the next message.
    pub fn stop(&self) -> bool {
        let line = self
            .talk
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stop();
        line.is_some_and(|line| write(&self.stdin, &[line]).is_ok())
    }
}

use crate::agent_settings::agent_folder;

impl Core {
    fn conversation_file(&self, topic: Option<&str>) -> PathBuf {
        transcript::file(&self.folder.join("conversations"), topic)
    }
}

/// An optional agent/model/effort override for a named profile (e.g. Explain or a slash command).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentProfileOverride {
    pub agent: crate::settings::AgentChoice,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[uniffi::export]
impl Core {
    /// What's been said about `topic` (`owner/repo#12`; none for all pull requests), to show it again.
    pub fn agent_transcript(&self, topic: Option<String>) -> Result<Vec<AgentLine>, FfiError> {
        let file = self.conversation_file(topic.as_deref());
        Ok(transcript::read(&file)
            .map_err(disk(&file))?
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::You(text) => Some(AgentLine::You { text }),
                Entry::Agent(text) => Some(AgentLine::Agent { text }),
                Entry::Tool { input, .. } => Some(AgentLine::Tool {
                    label: typecase_agent::tool_label(&input),
                }),
                Entry::Failed(why) => Some(AgentLine::Failed { why }),
                _ => None,
            })
            .collect())
    }

    /// When the conversation about `topic` was last written, in milliseconds since 1970; zero for none. `redpen review`,
    /// a review by specialists and a validator add to it from outside the panel, so the panel reads it again when
    /// this changes.
    pub fn agent_transcript_stamp(&self, topic: Option<String>) -> i64 {
        std::fs::metadata(self.conversation_file(topic.as_deref()))
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            })
    }

    /// Adds what was asked and answered to the conversation about `topic`, as `redpen review` keeps a review it ran
    /// without the panel. The driver's stand-ins for the specialists answer through this.
    pub fn record_in_conversation(
        &self,
        topic: Option<String>,
        asked: String,
        answered: String,
    ) -> Result<(), FfiError> {
        let file = self.conversation_file(topic.as_deref());
        transcript::append(&file, &[Entry::You(asked), Entry::Agent(answered)]).map_err(disk(&file))
    }

    /// The agent chosen in Settings, by name.
    pub fn agent_name(&self) -> String {
        let settings = Settings::load(&self.folder.join("settings.toml"));
        match (&settings.acp, settings.agent) {
            (Some(acp), AgentKind::Acp) => acp.agent.label.clone(),
            (_, kind) => kind.label().to_string(),
        }
    }

    /// Starts the agent chosen in Settings on `topic`, going on with the conversation kept about it. `binary` is
    /// Red Pen's, which serves the agent its tools as `redpen mcp` and is its `redpen` command.
    pub fn start_agent(
        &self,
        topic: Option<String>,
        binary: String,
        listener: Arc<dyn AgentListener>,
    ) -> Result<Arc<AgentSession>, FfiError> {
        self.start_agent_with_profile(topic, binary, None, listener)
    }

    /// Starts the agent with an optional profile override (`agent`, `model`, `effort`).
    pub fn start_agent_with_profile(
        &self,
        topic: Option<String>,
        binary: String,
        profile: Option<AgentProfileOverride>,
        listener: Arc<dyn AgentListener>,
    ) -> Result<Arc<AgentSession>, FfiError> {
        let settings_file = self.folder.join("settings.toml");
        let settings = Settings::load(&settings_file);
        let (kind, chosen) = match profile {
            Some(p) => {
                let mut chosen = typecase_agent::Chosen::default();
                chosen.model = p.model;
                chosen.effort = p.effort;
                (crate::settings::kind(p.agent), chosen)
            }
            None => (settings.agent, settings.chosen(settings.agent)),
        };
        let acp = settings.acp.as_ref().map(|choice| choice.agent.clone());
        let binary = PathBuf::from(binary);
        let folder = agent_folder()?;
        std::fs::create_dir_all(&folder).map_err(disk(&folder))?;

        // Red Pen's server reads the data beside the settings file it's pointed at, which is this app's copy.
        let redpen = Server::new("redpen", binary.to_string_lossy())
            .args(["mcp"])
            .agent_variable("REDPEN_AGENT")
            .env("REDPEN_SETTINGS", settings_file.to_string_lossy());
        // Your MCP servers, then the other apps you've allowed in Settings › Apps, as the GPUI panel gives them.
        let mut servers: Vec<Server> = settings
            .mcp
            .iter()
            .map(|server| server.to_server())
            .collect();
        servers.extend(settings.apps.servers(&crate::agent_settings::found_apps()));
        let briefing =
            Briefing::new(redpen_core::agent::prompt("redpen"), redpen).with_servers(servers);

        path::link_command(&folder, "redpen", &binary).map_err(disk(&folder))?;
        let search = path::search_path(&folder.join("bin"));
        let (name, label) = match (&acp, kind) {
            (Some(acp), AgentKind::Acp) => (acp.command.clone(), acp.label.clone()),
            (None, AgentKind::Acp) => {
                return Err(FfiError::Other(
                    "Choose the ACP agent to run in Settings.".into(),
                ));
            }
            (_, kind) => (kind.program().to_string(), kind.label().to_string()),
        };
        let program = path::find(&name, &search).ok_or_else(|| {
            FfiError::Other(format!(
                "{} isn't installed, or isn't on your shell's PATH.",
                name.as_str()
            ))
        })?;
        let cwd = std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
        let mcp = matches!(kind, AgentKind::Pi | AgentKind::Pig)
            && path::has_builtin_mcp(&program, &search);
        if mcp && let Some((file, config)) = kind.project_mcp(&briefing, &label) {
            let file = folder.join(file);
            file.parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&file, config))
                .map_err(disk(&file))?;
        }

        let conversation = self.conversation_file(topic.as_deref());
        let earlier = transcript::read(&conversation).map_err(disk(&conversation))?;
        let (session, new) = session_for(kind, &earlier);
        if new && kind.takes_session_id() {
            transcript::append(
                &conversation,
                &[Entry::Session {
                    agent: kind,
                    id: session.id.clone(),
                }],
            )
            .map_err(disk(&conversation))?;
        }
        let arguments = match &acp {
            Some(acp) if kind == AgentKind::Acp => acp.args.clone(),
            _ => kind.arguments(&briefing, &session, mcp, &chosen),
        };
        let (talk, opening) = Talk::new(
            kind,
            &briefing,
            &label,
            &session,
            &cwd.to_string_lossy(),
            &chosen,
        );
        let mut command = Command::new(&program);
        command
            .args(arguments)
            .current_dir(&folder)
            .env("PATH", &search)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(acp) = &acp {
            command.envs(&acp.env);
        }
        if let Some(variable) = &briefing.server.agent_variable {
            command.env(variable, &label);
        }
        let mut child = command.spawn().map_err(disk(&program))?;
        let (Some(stdin), Some(stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(FfiError::Other(
                "The agent started without its pipes.".into(),
            ));
        };
        let talk = Arc::new(Mutex::new(talk));
        let stdin = Arc::new(Mutex::new(stdin));
        write(&stdin, &opening).map_err(|error| FfiError::Other(error.to_string()))?;

        let complaints = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            let cut = text.floor_char_boundary(text.len().saturating_sub(2000));
            text[cut..].trim().to_string()
        });
        std::thread::spawn({
            let (talk, stdin, conversation) = (talk.clone(), stdin.clone(), conversation.clone());
            move || {
                let mut hearing = Hearing::default();
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    let heard = talk
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .hear(&line);
                    for heard in heard {
                        if let Some(event) = event(&heard) {
                            listener.heard(event);
                        }
                        hearing.hear(kind, heard);
                    }
                    // An ACP agent sets up its session through these.
                    let replies = std::mem::take(&mut hearing.replies);
                    if write(&stdin, &replies).is_err() {
                        break;
                    }
                    // What a turn said is kept once it's over, as the panel keeps it.
                    if hearing.ended.take().is_some() {
                        let _ = transcript::append(
                            &conversation,
                            &std::mem::take(&mut hearing.entries),
                        );
                        hearing = Hearing::default();
                    }
                }
                let _ = transcript::append(&conversation, &hearing.entries);
                listener.heard(AgentEvent::Ended {
                    why: complaints.join().unwrap_or_default(),
                });
            }
        });
        Ok(Arc::new(AgentSession {
            talk,
            stdin,
            child: Mutex::new(child),
            conversation,
            topic,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_agent_says_reaches_the_app_and_what_only_sets_it_up_does_not() {
        assert_eq!(
            event(&Heard::Text("Hi".into())),
            Some(AgentEvent::Text { text: "Hi".into() })
        );
        assert_eq!(event(&Heard::Session("abc".into())), None);
        assert_eq!(event(&Heard::Answer("{}".into())), None);
    }

    #[test]
    fn what_redpen_review_adds_to_a_conversation_is_read_and_its_stamp_moves() {
        let folder = std::env::temp_dir().join(format!("redpen-ffi-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let core = Core::over(
            redpen_core::database::Database::in_memory().unwrap(),
            folder.clone(),
        );
        let topic = Some("acme/api#7".to_string());
        assert_eq!(core.agent_transcript_stamp(topic.clone()), 0);
        // As `redpen review` keeps its answer: in the conversations beside the settings it was pointed at.
        let file = transcript::file(&folder.join("conversations"), topic.as_deref());
        transcript::append(
            &file,
            &[
                Entry::You("/review".into()),
                Entry::Agent("Looks fine.".into()),
            ],
        )
        .unwrap();
        assert!(core.agent_transcript_stamp(topic.clone()) > 0);
        assert_eq!(
            core.agent_transcript(topic).unwrap(),
            [
                AgentLine::You {
                    text: "/review".into()
                },
                AgentLine::Agent {
                    text: "Looks fine.".into()
                }
            ]
        );
    }

    /// Asks the agent chosen in the settings at `REDPEN_TRY_AGENT` (a data folder) one thing, with the binary at
    /// `REDPEN_BINARY`. It runs a real agent as you, so it's run by hand: `cargo test -- --ignored one_message`.
    #[test]
    #[ignore = "runs a real agent"]
    fn one_message_is_answered_and_kept() {
        let folder = std::env::var("REDPEN_TRY_AGENT").expect("REDPEN_TRY_AGENT");
        let binary = std::env::var("REDPEN_BINARY").expect("REDPEN_BINARY");
        let core = Core::open(folder).unwrap();
        struct Heard(std::sync::mpsc::Sender<AgentEvent>);
        impl AgentListener for Heard {
            fn heard(&self, event: AgentEvent) {
                let _ = self.0.send(event);
            }
        }
        let (send, hear) = std::sync::mpsc::channel();
        let topic = Some("native-trial".to_string());
        let session = core
            .start_agent(topic.clone(), binary, Arc::new(Heard(send)))
            .unwrap();
        session
            .send("Reply with just the word ready, and use no tools.".into())
            .unwrap();
        let mut said = String::new();
        loop {
            match hear
                .recv_timeout(std::time::Duration::from_secs(120))
                .unwrap()
            {
                AgentEvent::Text { text } => said.push_str(&text),
                AgentEvent::Done => break,
                AgentEvent::Failed { why } | AgentEvent::Ended { why } => panic!("{why}"),
                _ => {}
            }
        }
        eprintln!("said: {said}");
        assert!(said.to_lowercase().contains("ready"));
        drop(session);
        let kept = core.agent_transcript(topic).unwrap();
        assert!(
            kept.iter()
                .any(|line| matches!(line, AgentLine::Agent { .. }))
        );
    }
}
