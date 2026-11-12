//! Red Pen's other apps on this Mac, such as Corkboard and Microfiche, and theirs it: each announces its MCP server and
//! command line as it starts (`typecase_agent::discovery`), and the agent may use the tools of those you've allowed,
//! kept as `[apps]` in the settings file. You're asked about each one found at launch, and in the Agent panel, until
//! you've answered, and can change your mind in Settings › Agent.

use gpui_kit::*;
use redpen_core::AgentKind;
use rust_i18n::t;
use typecase_agent::Server;
use typecase_agent::discovery::{self, Announced, Answer};

use crate::{database, queue, settings};

/// What Red Pen is called to the other apps, and its server's name to their agents.
const ID: &str = "redpen";

/// The other apps found as Red Pen started.
struct Found(Vec<Announced>);

impl Global for Found {}

/// Says Red Pen is here, for the other apps to find, and finds them. Not while capturing frames, testing or showing
/// made-up pull requests, which leave nothing behind.
pub fn init(cx: &mut App) {
    if cfg!(feature = "screenshot") || cfg!(test) || queue::showing_sample() {
        return;
    }
    match std::env::current_exe() {
        Ok(program) => {
            let server = Server::new(ID, program.to_string_lossy()).args(["mcp"]);
            if let Err(error) = discovery::announce(&Announced::new(ID, "Red Pen", &server).cli(ID))
            {
                tracing::warn!("Red Pen couldn't say it's here to the other apps: {error}");
            }
        }
        Err(error) => tracing::warn!("Red Pen couldn't tell where it is: {error}"),
    }
    cx.set_global(Found(discovery::found(ID)));
}

/// The other apps found as Red Pen started.
pub fn found(cx: &App) -> Vec<Announced> {
    cx.try_global::<Found>()
        .map(|found| found.0.clone())
        .unwrap_or_default()
}

/// The ones found that you haven't answered about yet.
pub fn undecided(cx: &App) -> Vec<Announced> {
    let found = found(cx);
    let decisions = settings::current(cx).apps;
    decisions.undecided(&found).into_iter().cloned().collect()
}

/// Every MCP server the agent is given beside Red Pen's: yours from Settings, then the apps you've allowed.
pub fn servers(cx: &App) -> Vec<Server> {
    let settings = settings::current(cx);
    let mut servers: Vec<Server> = settings
        .mcp
        .iter()
        .map(redpen_core::McpServer::to_server)
        .collect();
    servers.extend(settings.apps.servers(&found(cx)));
    servers
}

/// Keeps `answer` about the app `id`. Not now keeps nothing, so it's asked about again next time.
pub fn answer(id: &str, answer: Answer, cx: &mut App) {
    if answer == Answer::NotNow {
        return;
    }
    let decisions = settings::current(cx).apps.answered(id, answer);
    settings::set_apps(decisions, cx);
}

/// Asks about the apps found that you haven't answered about, over `window`, as Red Pen starts. Not at a first
/// launch, which has Welcome to see to first.
pub fn ask_at_launch(window: AnyWindowHandle, cx: &mut App) {
    let undecided = undecided(cx);
    if undecided.is_empty() || database::accounts(cx).is_empty() {
        return;
    }
    let settings = settings::current(cx);
    let agent = match (&settings.agent, &settings.acp) {
        (AgentKind::Acp, Some(choice)) => choice.agent.label.clone(),
        (kind, _) => kind.label().to_string(),
    };
    let _ = window.update(cx, |_, window, cx| {
        typecase::found::ask(
            undecided,
            &agent,
            typecase::found::Wording::translated(|english| t!(english).into_owned()),
            window,
            cx,
            |id, said, _, cx| answer(id, said, cx),
        );
    });
}
