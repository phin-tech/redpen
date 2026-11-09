//! The Agent panel, beside the lists: Typecase's (`typecase::agent`), set up for Red Pen. Conversations are about
//! pull requests, one for each, named `owner/repo#number`, which follows the selection; the agent is the one chosen
//! in Settings, given Red Pen's MCP server (or the `redpen` command, for a Pi too old for MCP), and nothing else. An
//! ACP agent is the one chosen from the ACP registry in Settings; each agent's model and effort, chosen in the panel,
//! are kept in the settings.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::App;
use rust_i18n::t;
use typecase::agent::{AgentSetup, Briefing, Place, Server, Wording};

use crate::view::READING_LINE;
use crate::{restore, settings};

/// What the panel needs from Red Pen. None without a home folder, which leaves the agent nowhere to work.
pub fn setup(cx: &App) -> Option<AgentSetup> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    // The binary that serves the MCP and runs as `redpen`: this one, wherever the app is.
    let binary = std::env::current_exe().ok()?;
    Some(AgentSetup {
        briefing: Briefing {
            prompt: redpen_core::agent::prompt("redpen"),
            server: Server {
                name: "redpen".to_string(),
                command: binary.to_string_lossy().into_owned(),
                args: vec!["mcp".to_string()],
                // So the notes it writes say who wrote them.
                agent_variable: Some("REDPEN_AGENT".to_string()),
            },
        },
        command: Some(("redpen".to_string(), binary)),
        folder: home.join("Library/Caches/tech.phin.redpen/agent"),
        conversations: settings::file("conversations"),
        agent: Rc::new(|cx| settings::current(cx).agent),
        acp: Some(Rc::new(|cx| {
            settings::current(cx).acp.map(|choice| choice.agent)
        })),
        chosen: Some(Rc::new(|cx, agent| settings::current(cx).chosen(agent))),
        wording: Wording {
            placeholder: t!("Ask about this pull request…").into_owned(),
            general: t!("All pull requests").into_owned(),
            empty_topic: t!(
                "Ask %{agent} about %{topic}, or send one of the prompts under Ask in the changes or Pull Request › \
                 Ask the Agent (Space q). Each pull request has a conversation of its own. Choose another agent in \
                 Settings."
            )
            .into_owned(),
            empty_general: t!(
                "Ask %{agent} about any of your pull requests, or select one to talk about it alone."
            )
            .into_owned(),
            answering: t!("Answering… ⌘. stops").into_owned(),
            translate: Rc::new(|english| t!(english).into_owned()),
        },
        line_height: READING_LINE,
        width: restore::agent_width(cx),
        // Docked on the right, as it's always been.
        place: Place::default(),
    })
}
