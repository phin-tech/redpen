//! Settings › Agent and Settings › Apps: the agent's model and effort as it offers them, an ACP agent of your own by
//! its command line, your MCP servers pasted in as JSON, the specialists a review by several asks, and your other apps
//! on this Mac whose tools the agent may use. Each change is kept in the settings file, as the GPUI app's Typecase
//! settings keep it, so the GPUI app and `redpen review` read the same.

use std::path::PathBuf;

use redpen_core::Settings;
use typecase_agent::discovery::{self, Announced, Answer};
use typecase_agent::{AcpChoice, Chosen, Setting, SettingKind};

use crate::settings::{AgentChoice, choice, kind};
use crate::{Core, FfiError};

/// What a setting an agent offers is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OfferedKind {
    Model,
    Effort,
    Mode,
    Other,
}

/// One value an offered setting can be.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OfferedChoice {
    pub value: String,
    pub name: String,
    /// Whose model it is, when the agent says.
    pub provider: Option<String>,
}

/// Something the agent lets be chosen: its model, its effort.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OfferedSetting {
    pub id: String,
    pub name: String,
    pub kind: OfferedKind,
    pub choices: Vec<OfferedChoice>,
}

/// A model and effort chosen for an agent; none is the agent's own.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct ChosenModel {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// One of your MCP servers, as Settings lists it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct McpServerRow {
    pub name: String,
    /// The command it's run with, and its arguments.
    pub line: String,
}

/// Another app on this Mac that offers the agent its tools, and what you said about it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundApp {
    pub id: String,
    pub title: String,
    /// Yes, no, or none while you haven't said.
    pub allowed: Option<bool>,
}

/// A specialist a review by several asks, as Settings › Agent lists it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SpecialistRow {
    pub name: String,
    pub looks_for: String,
    /// `claude · haiku`, or the agent alone for its own model.
    pub asked_by: String,
    /// Asked when none are named.
    pub on: bool,
    /// Added or changed in the settings file.
    pub own: bool,
}

/// The specialists, or every way the settings file has them wrong.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SpecialistsPlan {
    pub specialists: Vec<SpecialistRow>,
    pub at_once: u32,
    pub problems: Vec<String>,
}

/// Everything Settings › Agent and Settings › Apps show, read at once.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentSetup {
    pub agent: AgentChoice,
    /// The agent chosen, by name: an ACP agent's own.
    pub agent_label: String,
    pub chosen: ChosenModel,
    /// The ACP agent's command line, if it's one of your own.
    pub acp_command: Option<String>,
    pub servers: Vec<McpServerRow>,
    pub apps: Vec<FoundApp>,
    pub specialists: SpecialistsPlan,
}

fn offered_kind(kind: SettingKind) -> OfferedKind {
    match kind {
        SettingKind::Model => OfferedKind::Model,
        SettingKind::Effort => OfferedKind::Effort,
        SettingKind::Mode => OfferedKind::Mode,
        _ => OfferedKind::Other,
    }
}

fn offered(setting: Setting) -> OfferedSetting {
    OfferedSetting {
        id: setting.id,
        name: setting.name,
        kind: offered_kind(setting.kind),
        choices: setting
            .choices
            .into_iter()
            .map(|one| OfferedChoice {
                value: one.value,
                name: one.name,
                provider: one.provider,
            })
            .collect(),
    }
}

/// Says Red Pen is here, for the other apps on this Mac (Corkboard, Microfiche) to find, as the GPUI app's `apps.rs`
/// does as it starts: its server is `program mcp`, Red Pen's own binary, and its command line `redpen`. It's
/// announced as `redpen`, the GPUI app's own name, since it's the same server over the same data either way; whichever
/// started last is the one written. A driven run announces into `REDPEN_APPS`, never the shared folder.
#[uniffi::export]
pub fn announce_app(program: String) -> Result<(), FfiError> {
    let folder = std::env::var_os("REDPEN_APPS").map(PathBuf::from);
    announce_into(folder.as_deref(), &program)
}

fn announce_into(folder: Option<&std::path::Path>, program: &str) -> Result<(), FfiError> {
    let server = typecase_agent::Server::new("redpen", program).args(["mcp"]);
    let app = Announced::new("redpen", "Red Pen", &server).cli("redpen");
    match folder {
        Some(folder) => discovery::announce_in(folder, &app),
        None => discovery::announce(&app),
    }
    .map_err(|error| {
        FfiError::Other(format!(
            "Red Pen couldn't say it's here to the other apps: {error}"
        ))
    })
}

/// The other apps announced on this Mac. A driven run is given a folder of made-up ones (`REDPEN_APPS`), so it never
/// depends on what's installed here.
pub(crate) fn found_apps() -> Vec<Announced> {
    match std::env::var_os("REDPEN_APPS") {
        Some(folder) => discovery::found_in(&PathBuf::from(folder), "redpen"),
        None => discovery::found("redpen"),
    }
}

/// The agent's name, as the panel and the validator say it.
pub(crate) fn label(settings: &Settings, agent: redpen_core::AgentKind) -> String {
    match (agent, &settings.acp) {
        (redpen_core::AgentKind::Acp, Some(acp)) => acp.agent.label.clone(),
        _ => agent.label().to_string(),
    }
}

/// The specialists as `plan` makes them of `settings`.
pub(crate) fn specialists_plan(settings: &Settings) -> SpecialistsPlan {
    match redpen_core::specialists::plan(settings) {
        Ok(plan) => SpecialistsPlan {
            at_once: u32::try_from(plan.at_once).unwrap_or(1),
            specialists: plan
                .specialists
                .iter()
                .map(|one| SpecialistRow {
                    name: one.name.clone(),
                    looks_for: one.looks_for.clone(),
                    asked_by: one.asked_by(),
                    on: one.on,
                    own: one.own,
                })
                .collect(),
            problems: vec![],
        },
        Err(problems) => SpecialistsPlan {
            specialists: vec![],
            at_once: 0,
            problems,
        },
    }
}

/// Where agents work: this app's own folder, as the panel's.
pub(crate) fn agent_folder() -> Result<PathBuf, FfiError> {
    let home = std::env::var_os("HOME").ok_or_else(|| FfiError::Other("No home folder.".into()))?;
    Ok(PathBuf::from(home).join("Library/Caches/tech.phin.redpen.native/agent"))
}

impl Core {
    fn setup_with(&self, found: &[Announced]) -> AgentSetup {
        let settings = Settings::load(&self.settings_file());
        let chosen = settings.chosen(settings.agent);
        AgentSetup {
            agent: choice(settings.agent),
            agent_label: label(&settings, settings.agent),
            chosen: ChosenModel {
                model: chosen.model,
                effort: chosen.effort,
            },
            acp_command: settings.acp.as_ref().and_then(AcpChoice::own_command),
            servers: settings
                .mcp
                .iter()
                .map(|server| McpServerRow {
                    name: server.name.clone(),
                    line: std::iter::once(server.command.as_str())
                        .chain(server.args.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" "),
                })
                .collect(),
            apps: found
                .iter()
                .map(|app| FoundApp {
                    id: app.id.clone(),
                    title: app.title.clone(),
                    allowed: if settings.apps.allowed.contains(&app.id) {
                        Some(true)
                    } else if settings.apps.declined.contains(&app.id) {
                        Some(false)
                    } else {
                        None
                    },
                })
                .collect(),
            specialists: specialists_plan(&settings),
        }
    }
}

#[uniffi::export]
impl Core {
    /// What Settings › Agent and Settings › Apps show.
    pub fn agent_setup(&self) -> AgentSetup {
        self.setup_with(&found_apps())
    }

    /// What `agent` offers to choose: its models and efforts. Pi and oh-my-pi are run to list them, and an ACP agent
    /// is started to say, so this takes a moment; Claude Code's are known.
    pub fn agent_offers(&self, agent: AgentChoice) -> Result<Vec<OfferedSetting>, FfiError> {
        let settings = Settings::load(&self.settings_file());
        let agent = kind(agent);
        let folder = agent_folder()?;
        let search = typecase_agent::path::search_path(&folder.join("bin"));
        let acp = settings.acp.as_ref().map(|choice| choice.agent.clone());
        typecase_agent::offered(
            agent,
            acp.as_ref(),
            &folder,
            &search,
            &settings.chosen(agent),
        )
        .map(|settings| {
            settings
                .into_iter()
                .filter(|setting| matches!(setting.kind, SettingKind::Model | SettingKind::Effort))
                .map(offered)
                .collect()
        })
        .map_err(FfiError::Other)
    }

    /// The model and effort chosen for `agent`.
    pub fn chosen_for(&self, agent: AgentChoice) -> ChosenModel {
        let chosen = Settings::load(&self.settings_file()).chosen(kind(agent));
        ChosenModel {
            model: chosen.model,
            effort: chosen.effort,
        }
    }

    /// Keeps `chosen` for `agent`, for its next conversation.
    pub fn choose_model(&self, agent: AgentChoice, chosen: ChosenModel) -> Result<(), FfiError> {
        let mut settings = Settings::load(&self.settings_file());
        settings.set_chosen(kind(agent), Chosen::new(chosen.model, chosen.effort));
        self.write_settings(&settings)
    }

    /// Makes the ACP agent `line` runs the agent (`gemini --acp`, or a path from / or ~), and says what it's called.
    pub fn set_acp_command(&self, line: String) -> Result<String, FfiError> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let acp = AcpChoice::command(&line, home.as_deref()).map_err(FfiError::Other)?;
        let label = acp.agent.label.clone();
        let mut settings = Settings::load(&self.settings_file());
        settings.acp = Some(acp);
        settings.agent = redpen_core::AgentKind::Acp;
        self.write_settings(&settings)?;
        Ok(label)
    }

    /// Adds the MCP servers `json` declares, as written for Claude Desktop or Cursor, over any of the same name, and
    /// says their names.
    pub fn paste_mcp_servers(&self, json: String) -> Result<Vec<String>, FfiError> {
        let pasted = typecase_agent::servers_from_json(&json, None).map_err(FfiError::Other)?;
        let names: Vec<String> = pasted.iter().map(|server| server.name.clone()).collect();
        let mut settings = Settings::load(&self.settings_file());
        settings.mcp.retain(|kept| !names.contains(&kept.name));
        settings
            .mcp
            .extend(pasted.iter().map(redpen_core::McpServer::from_server));
        self.write_settings(&settings)?;
        Ok(names)
    }

    /// Takes the MCP server `name` away.
    pub fn remove_mcp_server(&self, name: String) -> Result<(), FfiError> {
        let mut settings = Settings::load(&self.settings_file());
        settings.mcp.retain(|kept| kept.name != name);
        self.write_settings(&settings)
    }

    /// Keeps whether the agent may use the tools of the app `id`.
    pub fn allow_app(&self, id: String, allowed: bool) -> Result<(), FfiError> {
        let mut settings = Settings::load(&self.settings_file());
        let answer = if allowed {
            Answer::Allow
        } else {
            Answer::Never
        };
        settings.apps = settings.apps.answered(&id, answer);
        self.write_settings(&settings)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use redpen_core::database::Database;

    use super::*;

    fn core_with(settings: &str) -> Core {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let folder = std::env::temp_dir().join(format!(
            "redpen-ffi-agent-settings-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("settings.toml"), settings).unwrap();
        Core::over(Database::in_memory().unwrap(), folder)
    }

    #[test]
    fn a_model_and_effort_chosen_for_an_agent_are_kept_for_it_alone() {
        let core = core_with("agent = \"claude\"\n");
        core.choose_model(
            AgentChoice::Claude,
            ChosenModel {
                model: Some("opus".into()),
                effort: Some("high".into()),
            },
        )
        .unwrap();
        assert_eq!(
            core.agent_setup().chosen,
            ChosenModel {
                model: Some("opus".into()),
                effort: Some("high".into())
            }
        );
        assert_eq!(core.chosen_for(AgentChoice::Pi), ChosenModel::default());
        core.choose_model(AgentChoice::Claude, ChosenModel::default())
            .unwrap();
        assert!(
            !std::fs::read_to_string(core.settings_file())
                .unwrap()
                .contains("opus")
        );
    }

    #[test]
    fn claude_codes_models_and_efforts_are_offered_without_starting_it() {
        let offers = core_with("").agent_offers(AgentChoice::Claude).unwrap();
        let kinds: Vec<OfferedKind> = offers.iter().map(|one| one.kind).collect();
        assert!(kinds.contains(&OfferedKind::Model), "{offers:?}");
        assert!(offers.iter().all(|one| !one.choices.is_empty()));
    }

    #[test]
    fn an_acp_command_of_your_own_becomes_the_agent() {
        let core = core_with("");
        let label = core.set_acp_command("gemini --acp".into()).unwrap();
        assert_eq!(label, "gemini");
        let setup = core.agent_setup();
        assert_eq!(setup.agent, AgentChoice::Acp);
        assert_eq!(setup.agent_label, "gemini");
        assert_eq!(setup.acp_command.as_deref(), Some("gemini --acp"));
        assert!(core.set_acp_command("bin/agent".into()).is_err());
    }

    #[test]
    fn mcp_servers_pasted_as_json_are_kept_and_one_can_be_taken_away() {
        let core = core_with("refresh_minutes = 5\n");
        let names = core
            .paste_mcp_servers(
                r#"{"mcpServers": {"corkboard": {"command": "corkboard", "args": ["mcp"]},
                    "notes": {"command": "/bin/notes"}}}"#
                    .into(),
            )
            .unwrap();
        assert_eq!(names, ["corkboard", "notes"]);
        let servers = core.agent_setup().servers;
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].line, "corkboard mcp");
        core.remove_mcp_server("corkboard".into()).unwrap();
        assert_eq!(core.agent_setup().servers.len(), 1);
        assert!(core.paste_mcp_servers("not json".into()).is_err());
        // The rest of the file is as it was.
        assert_eq!(core.load_settings().refresh_minutes, 5);
    }

    #[test]
    fn an_app_allowed_or_declined_is_kept_in_the_settings_file() {
        let core = core_with("");
        core.allow_app("corkboard".into(), true).unwrap();
        core.allow_app("microfiche".into(), false).unwrap();
        let settings = Settings::load(&core.settings_file());
        assert_eq!(settings.apps.allowed, ["corkboard"]);
        assert_eq!(settings.apps.declined, ["microfiche"]);
        core.allow_app("corkboard".into(), false).unwrap();
        let settings = Settings::load(&core.settings_file());
        assert!(settings.apps.allowed.is_empty());
    }

    #[test]
    fn red_pens_specialists_are_listed_and_a_mistake_in_the_file_is_said() {
        let plan = core_with("").agent_setup().specialists;
        assert!(plan.problems.is_empty());
        assert!(plan.specialists.len() > 3);
        assert!(plan.at_once >= 1);
        let wrong = core_with("[specialists]\nat_once = 99\n")
            .agent_setup()
            .specialists;
        assert!(wrong.specialists.is_empty());
        assert!(
            wrong.problems[0].contains("at_once"),
            "{:?}",
            wrong.problems
        );
    }

    #[test]
    fn red_pen_announces_its_own_binary_as_the_redpen_server_for_the_other_apps() {
        let folder =
            std::env::temp_dir().join(format!("redpen-ffi-announce-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let program = std::env::current_exe().unwrap();
        announce_into(Some(&folder), &program.to_string_lossy()).unwrap();
        let found = discovery::found_in(&folder, "corkboard");
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].id.as_str(), found[0].title.as_str()),
            ("redpen", "Red Pen")
        );
        assert_eq!(found[0].command, program.to_string_lossy());
        assert_eq!(found[0].args, ["mcp"]);
        assert_eq!(found[0].cli.as_deref(), Some("redpen"));
        assert!(discovery::found_in(&folder, "redpen").is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn apps_announced_in_a_folder_are_found_with_what_you_said_about_them() {
        let folder = std::env::temp_dir().join(format!("redpen-ffi-apps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let server = typecase_agent::Server::new("corkboard", "corkboard").args(["mcp"]);
        discovery::announce_in(&folder, &Announced::new("corkboard", "Corkboard", &server))
            .unwrap();
        let found = discovery::found_in(&folder, "redpen");
        let core = core_with("[apps]\nallowed = [\"corkboard\"]\n");
        let apps = core.setup_with(&found).apps;
        assert_eq!(
            apps,
            [FoundApp {
                id: "corkboard".into(),
                title: "Corkboard".into(),
                allowed: Some(true)
            }]
        );
        assert_eq!(core_with("").setup_with(&found).apps[0].allowed, None);
    }
}
