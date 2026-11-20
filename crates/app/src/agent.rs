//! The Agent panel, beside the lists: Typecase's (`typecase::agent`), set up for Red Pen. Conversations are about
//! pull requests, one for each, named `owner/repo#number`, which follows the selection; the agent is the one chosen
//! in Settings, given Red Pen's MCP server (or the `redpen` command, for a Pi too old for MCP), and nothing else. An
//! ACP agent is the one chosen from the ACP registry in Settings; each agent's model and effort, chosen in the panel,
//! are kept in the settings.

use std::path::PathBuf;

use gpui_kit::App;
use rust_i18n::t;
use typecase::agent::{AgentSetup, Briefing, Place, Server, SlashCommand, Wording};

use crate::view::READING_LINE;
use crate::{restore, settings};

/// Where the agent works, the panel's and `redpen review`'s, so a conversation's session goes on in either.
pub fn folder(home: &std::path::Path) -> PathBuf {
    home.join("Library/Caches/tech.phin.redpen/agent")
}

/// What the panel needs from Red Pen. None without a home folder, which leaves the agent nowhere to work.
pub fn setup(cx: &App) -> Option<AgentSetup> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    // The binary that serves the MCP and runs as `redpen`: this one, wherever the app is.
    let binary = std::env::current_exe().ok()?;
    let briefing = Briefing::new(
        redpen_core::agent::prompt("redpen"),
        Server::new("redpen", binary.to_string_lossy())
            .args(["mcp"])
            // So the notes it writes say who wrote them.
            .agent_variable("REDPEN_AGENT"),
    );
    let wording = Wording::english(
        t!("Ask about this pull request…"),
        t!("All pull requests"),
        t!(
            "Ask %{agent} about %{topic}, or type / for one of the prompts, as /review. Each pull request has a \
             conversation of its own. Choose another agent in Settings."
        ),
        t!("Ask %{agent} about any of your pull requests, or select one to talk about it alone."),
        t!("Answering… ⌘. stops"),
    )
    .translated(|english| t!(english).into_owned());
    let mut setup = AgentSetup::new(
        briefing,
        folder(&home),
        |cx| settings::current(cx).agent,
        wording,
    )
    .command("redpen", binary)
    .acp(|cx| settings::current(cx).acp.map(|choice| choice.agent))
    .chosen(|cx, agent| settings::current(cx).chosen(agent))
    // Your own MCP servers beside Red Pen's, from Settings › Agent, and those of your other apps you've allowed in
    // Settings › Apps.
    .servers(crate::apps::servers)
    // Your other apps found on this Mac you haven't answered about, asked about at the top.
    .found(crate::apps::undecided)
    // The pull request's Repository Copy, read with the agent's own tools beside Red Pen's, once it's made.
    .reads(crate::copies::reads)
    // Red Pen's prompts and yours, as `/review` and the like, beside the panel's own and the agent's.
    .commands(|cx| {
        redpen_core::prompts::all(&settings::current(cx).prompts)
            .iter()
            .map(|prompt| {
                let name = if prompt.command.starts_with("ask.own-") {
                    prompt.name.clone()
                } else {
                    t!(prompt.name.as_str()).into_owned()
                };
                SlashCommand::new(redpen_core::prompts::slash(prompt), name)
            })
            // A review by several agents at once, stopping it, and conflict help, after the prompts.
            .chain(
                crate::specialists::SLASH
                    .iter()
                    .chain(crate::conflicts::SLASH.iter())
                    .map(|(slash, _, name)| SlashCommand::new(*slash, t!(*name).into_owned())),
            )
            .collect()
    })
    .line_height(READING_LINE)
    .width(restore::agent_width(cx))
    // Docked on the right unless floating is chosen, which the header's button switches and Settings keeps.
    .place(Place::new(
        typecase::agent::Side::Right,
        settings::current(cx).agent_floating,
    ))
    .on_place(|place, window, cx| settings::set_agent_floating(place.floating, window, cx));
    if let Some(folder) = settings::file("conversations") {
        setup = setup.conversations(folder);
    }
    Some(setup)
}
