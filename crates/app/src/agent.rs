//! The Agent panel, beside the lists: conversations with a coding agent of your own about your pull requests, one for
//! each pull request, which follows the selection. The
//! agent is the program you already use (`redpen_core::AgentKind`), run headless and signed in as you are, in a
//! folder of its own with nothing in it but the `redpen` command, which is all it's allowed to run.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use futures::StreamExt as _;
use futures::channel::mpsc::unbounded;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::notes::linked;
use redpen_core::transcript::{self, Entry};
use redpen_core::{AgentKind, Briefing, Heard, Session};
use rust_i18n::t;

use crate::view::READING_LINE;
use crate::{restore, settings};

/// The narrowest the panel can be dragged to, and the least it leaves the lists.
const NARROWEST: f32 = 260.;
const LEAVES: f32 = 320.;

/// What dragging the panel's edge carries, and draws as nothing, since the edge itself follows the pointer.
#[derive(Clone)]
struct Resize;

impl Render for Resize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// What's been said in a conversation, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    You(String),
    Agent(String),
    Tool { name: String, input: String },
    Failed(String),
}

/// An agent's process, while it runs. Dropping it ends the agent.
struct Running {
    kind: AgentKind,
    /// Which start of the agent this is, so the end of one that's been replaced isn't taken for the new one's.
    start: u64,
    child: Child,
    stdin: ChildStdin,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The most agents left running at once. Past it, the one used longest ago that isn't answering is ended; its
/// conversation resumes when it's next spoken to, where the agent can resume one.
const MOST_RUNNING: usize = 3;

/// A conversation: one for each pull request, and one for when none is selected. Each has an agent of its own, so
/// one can answer while you read another.
#[derive(Default)]
struct Thread {
    said: Vec<Said>,
    running: Option<Running>,
    /// Waiting for the agent to finish answering.
    busy: bool,
    /// Messages sent while it was answering, such as your replies to its notes, said in turn once it's done.
    waiting: std::collections::VecDeque<String>,
    /// The agent's session for this conversation, and which agent it's with.
    session: Option<(AgentKind, Session)>,
    /// Lines the agent wrote on stderr lately, to say why it stopped if it does.
    complaints: Arc<Mutex<String>>,
    /// When it was last spoken to, by the panel's count of messages.
    used: u64,
    /// How much of `said` is in its file.
    saved: usize,
}

/// A thread's key: the pull request, as `owner/repo#number`, or none.
type Key = Option<String>;

/// Asks the window to send what's typed.
pub struct Send(pub String);

/// Asks the window to show a note in the diff: what a link the agent wrote to it does.
pub struct Reveal(pub i64);

pub struct AgentPanel {
    pub input: Entity<TextareaState>,
    threads: HashMap<Key, Thread>,
    /// The pull request selected in the window, whose thread shows.
    looking_at: Key,
    /// The thread shown last, to scroll to the end of a thread on moving to it.
    shown: Key,
    /// Counts messages sent and agents started, to order threads by use and tell starts apart.
    clock: u64,
    scroll: ScrollHandle,
    /// The width it's been dragged to, in points; none for its own, which grows with the text size.
    width: Option<f32>,
    _input: Subscription,
}

impl EventEmitter<Send> for AgentPanel {}
impl EventEmitter<Reveal> for AgentPanel {}

impl AgentPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 8)
                .submit_on_enter(true)
                .placeholder(t!("Ask about this pull request…").into_owned())
        });
        let typed = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                let text = input.read(cx).value().trim().to_string();
                if text.is_empty() || this.busy() {
                    return;
                }
                input.update(cx, |input, cx| input.set_value("", window, cx));
                cx.emit(Send(text));
            }
        });
        AgentPanel {
            input,
            threads: HashMap::new(),
            looking_at: None,
            shown: None,
            clock: 0,
            scroll: ScrollHandle::new(),
            width: restore::agent_width(cx),
            _input: typed,
        }
    }

    /// Shows the thread for `pull` (`owner/repo#number`), or the one for none selected. The window calls it as it
    /// draws, so it doesn't ask to be drawn again.
    pub fn look_at(&mut self, pull: Key) {
        // Read now, so what was said before shows.
        self.thread(&pull);
        self.looking_at = pull;
    }

    /// Starts a message with `text`, for you to finish.
    pub fn draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        self.input.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// Whether the thread showing is waiting on its agent.
    pub fn busy(&self) -> bool {
        self.threads
            .get(&self.looking_at)
            .is_some_and(|thread| thread.busy)
    }

    /// Sends `message` in the thread showing, naming its pull request for the agent. Starts the thread's agent first
    /// if it isn't running, or if another agent's been chosen in Settings since.
    pub fn send(&mut self, message: String, cx: &mut Context<Self>) {
        self.send_in(self.looking_at.clone(), message, cx);
    }

    /// Sends `message` in `key`'s thread, whether or not it's showing. While its agent is answering, it waits its turn.
    pub fn send_in(&mut self, key: Key, message: String, cx: &mut Context<Self>) {
        if key == self.looking_at {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
        let thread = self.thread(&key);
        thread.said.push(Said::You(message.clone()));
        if thread.busy {
            thread.waiting.push_back(message);
        } else {
            self.deliver(key.clone(), message, cx);
        }
        self.save(&key);
    }

    /// Writes `message` to `key`'s agent, starting it if it isn't running.
    fn deliver(&mut self, key: Key, message: String, cx: &mut Context<Self>) {
        let kind = settings::current(cx).agent;
        self.clock += 1;
        let clock = self.clock;
        let thread = self.thread(&key);
        thread.used = clock;
        if thread
            .running
            .as_ref()
            .is_some_and(|running| running.kind != kind)
        {
            thread.running = None;
        }
        let mut message = message;
        if self.threads[&key].running.is_none() {
            if let Err(error) = self.start(&key, kind, cx) {
                self.thread(&key)
                    .said
                    .push(Said::Failed(format!("{error:#}")));
                return;
            }
            self.end_spare(&key);
            // An agent that can't pick up its session is told what was said before, which it doesn't remember.
            let thread = self.thread(&key);
            let before = thread.said.len().saturating_sub(1);
            if !kind.resumes() && before > 0 {
                let earlier: Vec<Entry> = thread.said[..before].iter().map(entry).collect();
                message = format!(
                    "Earlier in this conversation, which you don't remember:\n\n{}\n\nNow: {message}",
                    transcript::recap(&earlier, RECAP)
                );
            }
        }
        let line = kind.say(&redpen_core::agent::about(&message, key.as_deref()));
        let thread = self.thread(&key);
        if let Err(error) = write(thread, &line) {
            thread.running = None;
            thread.said.push(Said::Failed(format!(
                "{}: {error}",
                t!("The agent stopped listening")
            )));
            return;
        }
        thread.busy = true;
    }

    /// `key`'s thread, read from its file the first time it's wanted.
    fn thread(&mut self, key: &Key) -> &mut Thread {
        self.threads.entry(key.clone()).or_insert_with(|| load(key))
    }

    /// Adds to `key`'s file what's been said since it was last saved, except an answer still arriving.
    fn save(&mut self, key: &Key) {
        let Some(thread) = self.threads.get_mut(key) else {
            return;
        };
        let end = match thread.said.last() {
            Some(Said::Agent(_)) if thread.busy => thread.said.len() - 1,
            _ => thread.said.len(),
        };
        if end <= thread.saved {
            return;
        }
        let entries: Vec<Entry> = thread.said[thread.saved..end].iter().map(entry).collect();
        if let Some(path) = conversation_file(key)
            && let Err(error) = transcript::append(&path, &entries)
        {
            tracing::warn!("conversation not kept in {}: {error}", path.display());
            return;
        }
        thread.saved = end;
    }

    /// Ends the agents past [`MOST_RUNNING`], those used longest ago first, leaving `keep`'s and any answering.
    fn end_spare(&mut self, keep: &Key) {
        let mut idle: Vec<(u64, Key)> = self
            .threads
            .iter()
            .filter(|(key, thread)| thread.running.is_some() && !thread.busy && *key != keep)
            .map(|(key, thread)| (thread.used, key.clone()))
            .collect();
        let running = self
            .threads
            .values()
            .filter(|thread| thread.running.is_some())
            .count();
        idle.sort();
        for (_, key) in idle.into_iter().take(running.saturating_sub(MOST_RUNNING)) {
            tracing::info!("ending the agent for {key:?}, the one used longest ago");
            self.thread(&key).running = None;
        }
    }

    /// Stops the agent answering in the thread showing. Claude Code has no way to be stopped short, so it's ended,
    /// and resumed at the next message.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let key = self.looking_at.clone();
        let thread = self.thread(&key);
        if !thread.busy {
            return;
        }
        match thread
            .running
            .as_ref()
            .and_then(|running| running.kind.stop())
        {
            Some(line) => {
                let _ = write(thread, &line);
            }
            None => {
                thread.running = None;
                thread.said.push(Said::Failed(t!("Stopped.").into_owned()));
            }
        }
        thread.busy = false;
        thread.waiting.clear();
        self.save(&key);
        cx.notify();
    }

    /// Forgets the thread showing, and ends its agent, so the next message starts a new conversation.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.threads.remove(&self.looking_at);
        // Its file is put aside, not deleted, so it can still be read.
        if let Some(path) = conversation_file(&self.looking_at)
            && let Err(error) = transcript::put_aside(&path, jiff::Timestamp::now())
        {
            tracing::warn!("conversation not put aside: {error}");
        }
        // Read again, it's empty, rather than read when it's next drawn.
        self.threads
            .insert(self.looking_at.clone(), Thread::default());
        cx.notify();
    }

    /// Starts `kind` for `key`'s thread in its folder, in the thread's session, and listens to it until it ends.
    fn start(&mut self, key: &Key, kind: AgentKind, cx: &mut Context<Self>) -> anyhow::Result<()> {
        use anyhow::Context as _;
        let folder = folder().context("there's no folder for the agent to work in")?;
        let server = std::env::current_exe().context("Red Pen can't find itself")?;
        install_command(&folder, &server)?;
        let briefing = Briefing {
            prompt: redpen_core::agent::prompt("redpen"),
            server: server.to_string_lossy().into_owned(),
        };
        let path = search_path(&folder.join("bin"));
        let program = find(kind.program(), &path).with_context(|| {
            t!(
                "%{program} isn't installed, or isn't on your shell's PATH",
                program = kind.program()
            )
            .into_owned()
        })?;
        self.clock += 1;
        let start = self.clock;
        let thread = self.thread(key);
        // A session is the agent's own, so a thread that changes agent starts a new one.
        if thread.session.as_ref().is_none_or(|(had, _)| *had != kind) {
            let session = Session::new();
            if let Some(file) = conversation_file(key)
                && let Err(error) = transcript::append(
                    &file,
                    &[Entry::Session {
                        agent: kind,
                        id: session.id.clone(),
                    }],
                )
            {
                tracing::warn!("session not kept in {}: {error}", file.display());
            }
            thread.session = Some((kind, session));
        }
        let Some((_, session)) = &mut thread.session else {
            unreachable!("made above");
        };
        tracing::info!(
            "starting {} for {key:?} in session {}",
            program.display(),
            session.id
        );
        let mut child = Command::new(&program)
            .args(kind.arguments(&briefing, session))
            .current_dir(&folder)
            .env("PATH", &path)
            // So the notes it writes through the `redpen` command say who wrote them.
            .env("REDPEN_AGENT", kind.label())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("{} didn't start", program.display()))?;
        session.begun = true;
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let mut stderr = child.stderr.take().context("no stderr")?;

        let complaints = thread.complaints.clone();
        complaints.lock().map(|mut text| text.clear()).ok();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(read) = stderr.read(&mut buffer)
                && read > 0
            {
                if let Ok(mut text) = complaints.lock() {
                    text.push_str(&String::from_utf8_lossy(&buffer[..read]));
                    // Only the end matters, for saying why it stopped.
                    if text.len() > 4000 {
                        let cut = text.ceil_char_boundary(text.len() - 2000);
                        text.replace_range(..cut, "");
                    }
                }
            }
        });
        thread.running = Some(Running {
            kind,
            start,
            child,
            stdin,
        });

        let (lines, mut heard) = unbounded::<String>();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if lines.unbounded_send(line).is_err() {
                    break;
                }
            }
        });
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            while let Some(line) = heard.next().await {
                let heard = this.update(cx, |this, cx| this.hear(&key, start, kind, &line, cx));
                if heard.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| this.ended(&key, start, cx));
        })
        .detach();
        Ok(())
    }

    fn hear(&mut self, key: &Key, start: u64, kind: AgentKind, line: &str, cx: &mut Context<Self>) {
        let showing = *key == self.looking_at;
        let Some(thread) = self.threads.get_mut(key) else {
            return;
        };
        // An agent that's been replaced, still finishing, has nowhere to say it.
        if thread
            .running
            .as_ref()
            .is_none_or(|running| running.start != start)
        {
            return;
        }
        for heard in kind.hear(line) {
            match heard {
                Heard::Text(text) => match thread.said.last_mut() {
                    Some(Said::Agent(reply)) => reply.push_str(&text),
                    _ => thread.said.push(Said::Agent(text)),
                },
                Heard::Tool { name, input } => thread.said.push(Said::Tool { name, input }),
                Heard::Done => thread.busy = false,
                Heard::Failed(why) => {
                    thread.busy = false;
                    thread.said.push(Said::Failed(why));
                }
                Heard::Answer(line) => {
                    let _ = write(thread, &line);
                }
            }
        }
        let next = (!thread.busy).then(|| thread.waiting.pop_front()).flatten();
        if let Some(message) = next {
            self.deliver(key.clone(), message, cx);
        }
        self.save(key);
        if showing {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    /// An agent's output has ended: it's stopped, whether asked to or not.
    fn ended(&mut self, key: &Key, start: u64, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.get_mut(key) else {
            return;
        };
        // One ended to make room, for another agent, or by Stop has been said goodbye to already.
        let Some(running) = thread.running.take_if(|running| running.start == start) else {
            return;
        };
        let complaint = thread
            .complaints
            .lock()
            .map(|text| text.trim().to_string())
            .unwrap_or_default();
        tracing::warn!("{} stopped: {complaint}", running.kind.program());
        let mut why = t!("%{agent} stopped.", agent = running.kind.label()).into_owned();
        if !complaint.is_empty() {
            why.push_str(&format!("\n\n```\n{complaint}\n```"));
        }
        thread.said.push(Said::Failed(why));
        thread.busy = false;
        // What was waiting is still shown, and can be said again.
        thread.waiting.clear();
        self.save(key);
        cx.notify();
    }

    /// Follows a drag of the panel's left edge, keeping it between its narrowest and what leaves the lists room.
    fn resize(&mut self, event: &DragMoveEvent<Resize>, window: &Window, cx: &mut Context<Self>) {
        let right = f32::from(event.bounds.right());
        let widest = (f32::from(window.viewport_size().width) - LEAVES).max(NARROWEST);
        let width = (right - f32::from(event.event.position.x)).clamp(NARROWEST, widest);
        self.width = Some(width);
        restore::set_agent_width(self.width, cx);
        cx.notify();
    }
}

/// Writes `line` to `thread`'s agent.
fn write(thread: &mut Thread, line: &str) -> std::io::Result<()> {
    let Some(running) = &mut thread.running else {
        return Err(std::io::ErrorKind::NotConnected.into());
    };
    writeln!(running.stdin, "{line}")?;
    running.stdin.flush()
}

impl Render for AgentPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shown != self.looking_at {
            self.shown = self.looking_at.clone();
            self.scroll.scroll_to_bottom();
        }
        // Links to notes are handed to the window, which shows them in the diff.
        let panel = cx.entity().downgrade();
        let theme = cx.theme();
        let kind = settings::current(cx).agent;
        let key = self.looking_at.clone();
        let thread = self.threads.get(&key);
        let busy = thread.is_some_and(|thread| thread.busy);
        let answering_elsewhere = self
            .threads
            .iter()
            .filter(|(other, thread)| **other != key && thread.busy)
            .count();
        let said: Vec<AnyElement> = thread
            .map(|thread| thread.said.as_slice())
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(index, said)| match said {
                Said::You(text) => h_flex()
                    .justify_end()
                    .child(
                        div()
                            .max_w(relative(0.85))
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(theme.secondary)
                            .line_height(relative(READING_LINE))
                            .child(text.clone()),
                    )
                    .into_any_element(),
                Said::Agent(text) => TextView::markdown(
                    SharedString::from(format!("agent {key:?} {index}")),
                    text.clone(),
                )
                .line_height(relative(READING_LINE))
                .selectable(true)
                .on_link_click({
                    let panel = panel.clone();
                    move |url, _, _, cx| match linked(url) {
                        Some(id) => {
                            let _ = panel.update(cx, |_, cx| cx.emit(Reveal(id)));
                        }
                        None => cx.open_url(url),
                    }
                })
                .into_any_element(),
                Said::Tool { name, input } => div()
                    .text_sm()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(if input.is_empty() {
                        format!("› {name}")
                    } else {
                        format!("› {name} {input}")
                    })
                    .into_any_element(),
                Said::Failed(why) => div()
                    .text_color(theme.danger)
                    .child(TextView::markdown(
                        SharedString::from(format!("failed {key:?} {index}")),
                        why.clone(),
                    ))
                    .into_any_element(),
            })
            .collect();
        let empty = said.is_empty().then(|| {
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(match &key {
                    Some(pull) => t!(
                        "Ask %{agent} about %{pull}. Each pull request has a conversation of its own. Choose another \
                         agent in Settings.",
                        agent = kind.label(),
                        pull = pull
                    )
                    .into_owned(),
                    None => t!(
                        "Ask %{agent} about any of your pull requests, or select one to talk about it alone.",
                        agent = kind.label()
                    )
                    .into_owned(),
                })
        });
        let title = match &key {
            Some(pull) => pull.clone(),
            None => t!("All pull requests").into_owned(),
        };
        let edge = resize_handle::<Resize, Resize>("agent-edge", Axis::Horizontal)
            .inside(HandleEdge::Leading)
            .on_drag(Resize, |drag, _, _, cx| cx.new(|_| drag.clone()))
            // A double click gives it back its own width.
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.width = None;
                    restore::set_agent_width(None, cx);
                    cx.notify();
                }
            }));
        v_flex()
            .id("agent")
            .key_context("AgentPanel")
            .relative()
            .h_full()
            .map(|panel| match self.width {
                Some(width) => panel.w(px(width)),
                None => panel.w(rems(26.)),
            })
            .flex_none()
            .border_l_1()
            .border_color(theme.border)
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<Resize>, window, cx| {
                    this.resize(event, window, cx);
                }),
            )
            .child(edge)
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .justify_between()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child(title),
                            )
                            .child(kind.label()),
                    )
                    .when(busy, |header| {
                        header.child(t!("Answering… ⌘. stops").into_owned())
                    })
                    .when(!busy && answering_elsewhere > 0, |header| {
                        header.child(
                            t!("%{count} answering elsewhere", count = answering_elsewhere)
                                .into_owned(),
                        )
                    }),
            )
            .child(
                v_flex()
                    .id("agent-said")
                    .flex_1()
                    .min_h_0()
                    .px_4()
                    .pb_3()
                    .gap_4()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(empty)
                    .children(said),
            )
            .child(
                div()
                    .p_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(Textarea::new(&self.input)),
            )
    }
}

/// Where the agent works: an empty folder of Red Pen's, with the `redpen` command in its `bin`.
/// The most of an earlier conversation told to an agent that doesn't remember it.
const RECAP: usize = 20;

/// Where `key`'s conversation is kept: `conversations` beside the settings, or nowhere for a capture, which keeps
/// nothing.
fn conversation_file(key: &Key) -> Option<PathBuf> {
    let folder = settings::file("conversations")?;
    Some(transcript::file(&folder, key.as_deref()))
}

/// `key`'s thread as its file has it, with its agent's session to go on with; empty if there's none, or it can't be
/// read.
fn load(key: &Key) -> Thread {
    let Some(path) = conversation_file(key) else {
        return Thread::default();
    };
    let entries = transcript::read(&path).unwrap_or_else(|error| {
        tracing::warn!("conversation not read from {}: {error}", path.display());
        vec![]
    });
    let said: Vec<Said> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Session { .. } => None,
            Entry::You(text) => Some(Said::You(text.clone())),
            Entry::Agent(text) => Some(Said::Agent(text.clone())),
            Entry::Tool { name, input } => Some(Said::Tool {
                name: name.clone(),
                input: input.clone(),
            }),
            Entry::Failed(why) => Some(Said::Failed(why.clone())),
        })
        .collect();
    Thread {
        saved: said.len(),
        said,
        // Begun, so it's resumed, not started again.
        session: transcript::session(&entries)
            .map(|(agent, id)| (agent, Session { id, begun: true })),
        ..Thread::default()
    }
}

/// How `said` is kept.
fn entry(said: &Said) -> Entry {
    match said {
        Said::You(text) => Entry::You(text.clone()),
        Said::Agent(text) => Entry::Agent(text.clone()),
        Said::Tool { name, input } => Entry::Tool {
            name: name.clone(),
            input: input.clone(),
        },
        Said::Failed(why) => Entry::Failed(why.clone()),
    }
}

fn folder() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(home.join("Library/Caches/tech.phin.redpen/agent"))
}

/// Puts `redpen` in `folder/bin`, a link to this app's binary, so the agent's shell finds it by that name.
fn install_command(folder: &Path, binary: &Path) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let bin = folder.join("bin");
    std::fs::create_dir_all(&bin).with_context(|| format!("can't make {}", bin.display()))?;
    let link = bin.join("redpen");
    if std::fs::read_link(&link).ok().as_deref() != Some(binary) {
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(binary, &link)
            .with_context(|| format!("can't link {}", link.display()))?;
    }
    Ok(())
}

/// The `PATH` the agent gets: `bin` first, then the one your login shell sets, since an app opened from the Finder
/// gets only the system's, which has none of the places agents are installed.
fn search_path(bin: &Path) -> String {
    static SHELL: OnceLock<String> = OnceLock::new();
    let shell = SHELL.get_or_init(|| {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
        let found = Command::new(&shell)
            .args(["-l", "-c", "printenv PATH"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|path| !path.is_empty());
        let home = std::env::var("HOME").unwrap_or_default();
        // Where the agents install themselves, for a shell that can't be asked.
        let usual = [
            format!("{home}/.local/bin"),
            format!("{home}/.bun/bin"),
            "/opt/homebrew/bin".to_string(),
            "/usr/local/bin".to_string(),
            std::env::var("PATH").unwrap_or_default(),
        ]
        .join(":");
        match found {
            Some(path) => format!("{path}:{usual}"),
            None => usual,
        }
    });
    format!("{}:{shell}", bin.display())
}

/// `program` in one of `path`'s folders.
fn find(program: &str, path: &str) -> Option<PathBuf> {
    path.split(':')
        .map(|folder| Path::new(folder).join(program))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::{find, install_command};

    #[test]
    fn the_redpen_command_is_a_link_to_the_app_made_again_if_the_app_moves() {
        let folder = std::env::temp_dir().join(format!("redpen-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        install_command(
            &folder,
            "/Applications/Red Pen.app/Contents/MacOS/redpen".as_ref(),
        )
        .unwrap();
        let here = std::env::current_exe().unwrap();
        install_command(&folder, &here).unwrap();
        assert_eq!(std::fs::read_link(folder.join("bin/redpen")).unwrap(), here);
        let path = format!("/nowhere:{}", folder.join("bin").display());
        assert_eq!(find("redpen", &path), Some(folder.join("bin/redpen")));
        assert_eq!(find("absent", &path), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
