//! The Settings window's settings: those the native app acts on, read from and written to `settings.toml` in the
//! data folder. Each save reads the file again and changes only these, so whatever else it holds (the agent's MCP
//! servers, your apps, prompts) stays as it was, and so does anything a newer Red Pen wrote.

use std::path::PathBuf;

use redpen_core::agent::AgentKind;
use redpen_core::{Settings, write_atomically};

use crate::{Core, FfiError};

/// The agents Settings offers, as `AgentKind` has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AgentChoice {
    Claude,
    Pi,
    Omp,
    Pig,
    Acp,
}

/// An agent as the Agent pane lists it.
#[derive(Debug, uniffi::Record)]
pub struct AgentOption {
    pub choice: AgentChoice,
    pub label: String,
    /// Whether it can be started from what the settings file says: an ACP agent needs one chosen in Red Pen first.
    pub ready: bool,
}

/// A repository kept out of the lists.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExcludedRepo {
    pub repo: String,
    /// When it comes back, in seconds since 1970; none for good.
    pub until: Option<i64>,
}

/// The settings the native window shows, flat.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingsRecord {
    /// How often every Account is asked again, in minutes.
    pub refresh_minutes: u32,
    pub agent: AgentChoice,
    /// The folders your clones are in; none for the usual ones.
    pub clones: Vec<String>,
    /// The folders looked in when `clones` is empty, to show in its place.
    pub usual_clones: Vec<String>,
    /// Shown, not saved from here: Include Again changes it.
    pub excluded: Vec<ExcludedRepo>,
    /// Shown, not saved from here.
    pub limited_to: Vec<String>,
}

/// How often a refresh may be asked for, in minutes, as the GPUI app offers.
pub const REFRESH_MINUTES: [u32; 5] = [1, 3, 5, 10, 15];

pub(crate) fn choice(kind: AgentKind) -> AgentChoice {
    match kind {
        AgentKind::Claude => AgentChoice::Claude,
        AgentKind::Pi => AgentChoice::Pi,
        AgentKind::Omp => AgentChoice::Omp,
        AgentKind::Pig => AgentChoice::Pig,
        AgentKind::Acp => AgentChoice::Acp,
    }
}

pub(crate) fn kind(choice: AgentChoice) -> AgentKind {
    match choice {
        AgentChoice::Claude => AgentKind::Claude,
        AgentChoice::Pi => AgentKind::Pi,
        AgentChoice::Omp => AgentKind::Omp,
        AgentChoice::Pig => AgentKind::Pig,
        AgentChoice::Acp => AgentKind::Acp,
    }
}

impl Core {
    pub(crate) fn settings_file(&self) -> PathBuf {
        self.folder.join("settings.toml")
    }

    /// Writes `settings`, keeping what the file has that they don't. A list left out of the file when empty, as the
    /// clone folders are, would come back from the old file in that merge, so it's taken out by name.
    pub(crate) fn write_settings(&self, settings: &Settings) -> Result<(), FfiError> {
        let path = self.settings_file();
        settings.save(&path).map_err(saving)?;
        // The same for what the Agent settings may empty: the models chosen, your MCP servers, the apps answered.
        let ours =
            toml::Table::try_from(settings).map_err(|error| FfiError::Other(format!("{error}")))?;
        let emptied: Vec<&str> = ["clones", "chosen", "mcp", "apps", "acp"]
            .into_iter()
            .filter(|key| !ours.contains_key(*key))
            .collect();
        if !emptied.is_empty() {
            let text = std::fs::read_to_string(&path).map_err(saving)?;
            let mut table: toml::Table = text
                .parse()
                .map_err(|error| FfiError::Other(format!("{error}")))?;
            let before = table.len();
            table.retain(|key, _| !emptied.contains(&key));
            if table.len() != before {
                let text =
                    toml::to_string(&table).map_err(|error| FfiError::Other(format!("{error}")))?;
                write_atomically(&path, text.as_bytes()).map_err(saving)?;
            }
        }
        Ok(())
    }
}

fn saving(error: std::io::Error) -> FfiError {
    FfiError::Other(format!("The settings couldn’t be saved: {error}"))
}

#[uniffi::export]
impl Core {
    /// The settings as the file has them now, or the defaults.
    pub fn load_settings(&self) -> SettingsRecord {
        let settings = Settings::load(&self.settings_file());
        SettingsRecord {
            refresh_minutes: settings.refresh_minutes,
            agent: choice(settings.agent),
            clones: settings.clones,
            usual_clones: redpen_core::clones::USUAL
                .iter()
                .map(|folder| (*folder).to_string())
                .collect(),
            excluded: settings
                .excluded
                .into_iter()
                .map(|excluded| ExcludedRepo {
                    repo: excluded.repo,
                    until: excluded.until.map(jiff::Timestamp::as_second),
                })
                .collect(),
            limited_to: settings.limited_to,
        }
    }

    /// Keeps what the window can change from `record`; the rest of the file stays as it is.
    pub fn save_settings(&self, record: SettingsRecord) -> Result<(), FfiError> {
        let mut settings = Settings::load(&self.settings_file());
        settings.refresh_minutes = record.refresh_minutes.max(1);
        settings.agent = kind(record.agent);
        settings.clones = record
            .clones
            .iter()
            .map(|folder| folder.trim().to_string())
            .filter(|folder| !folder.is_empty())
            .collect();
        self.write_settings(&settings)
    }

    /// Shows `repo`'s pull requests again.
    pub fn include_repository(&self, repo: String) -> Result<(), FfiError> {
        let mut settings = Settings::load(&self.settings_file());
        settings.include(&repo);
        self.write_settings(&settings)
    }

    /// Every agent Settings can choose, in the order it lists them.
    pub fn agent_options(&self) -> Vec<AgentOption> {
        let settings = Settings::load(&self.settings_file());
        AgentKind::ALL
            .into_iter()
            .map(|agent| AgentOption {
                choice: choice(agent),
                label: agent.label().to_string(),
                ready: agent != AgentKind::Acp || settings.acp.is_some(),
            })
            .collect()
    }

    /// The intervals a refresh can be set to, in minutes.
    pub fn refresh_intervals(&self) -> Vec<u32> {
        REFRESH_MINUTES.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use redpen_core::database::Database;

    use super::*;

    /// A Core over a folder of its own, since tests run at once and each writes its settings file.
    fn core_with(settings: &str) -> Core {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let folder = std::env::temp_dir().join(format!(
            "redpen-ffi-settings-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("settings.toml"), settings).unwrap();
        Core::over(Database::in_memory().unwrap(), folder)
    }

    fn file(core: &Core) -> String {
        std::fs::read_to_string(core.settings_file()).unwrap()
    }

    #[test]
    fn settings_are_read_from_the_data_folder() {
        let core = core_with(
            "refresh_minutes = 10\nagent = \"pi\"\nclones = [\"~/work\"]\n\
             [[excluded]]\nrepo = \"o/noisy\"\n",
        );
        let record = core.load_settings();
        assert_eq!(record.refresh_minutes, 10);
        assert_eq!(record.agent, AgentChoice::Pi);
        assert_eq!(record.clones, vec!["~/work".to_string()]);
        assert_eq!(
            record.excluded,
            vec![ExcludedRepo {
                repo: "o/noisy".into(),
                until: None
            }]
        );
        assert!(record.usual_clones.contains(&"~/src".to_string()));
    }

    #[test]
    fn a_missing_settings_file_reads_as_the_defaults() {
        let core = core_with("");
        std::fs::remove_file(core.settings_file()).unwrap();
        assert_eq!(core.load_settings().refresh_minutes, 3);
    }

    #[test]
    fn saving_changes_what_the_window_shows_and_keeps_the_rest_of_the_file() {
        let core = core_with("hotkey = \"ctrl+Space\"\n[apps]\nallowed = [\"corkboard\"]\n");
        let mut record = core.load_settings();
        record.refresh_minutes = 15;
        record.agent = AgentChoice::Omp;
        core.save_settings(record.clone()).unwrap();
        let again = core.load_settings();
        assert_eq!(again.refresh_minutes, 15);
        assert_eq!(again.agent, AgentChoice::Omp);
        let text = file(&core);
        assert!(text.contains("hotkey = \"ctrl+Space\""), "{text}");
        assert!(text.contains("corkboard"), "{text}");
    }

    #[test]
    fn clearing_the_clone_folders_leaves_none_in_the_file() {
        let core = core_with("clones = [\"~/work\", \"~/play\"]\n");
        let mut record = core.load_settings();
        record.clones = vec![" ".into()];
        core.save_settings(record).unwrap();
        assert!(core.load_settings().clones.is_empty());
        assert!(!file(&core).contains("clones"));
    }

    #[test]
    fn including_a_repository_again_takes_it_off_the_excluded() {
        let core = core_with("[[excluded]]\nrepo = \"o/noisy\"\n[[excluded]]\nrepo = \"o/loud\"\n");
        core.include_repository("O/Noisy".into()).unwrap();
        let excluded: Vec<String> = core
            .load_settings()
            .excluded
            .into_iter()
            .map(|excluded| excluded.repo)
            .collect();
        assert_eq!(excluded, vec!["o/loud".to_string()]);
    }

    #[test]
    fn an_acp_agent_is_offered_as_ready_only_once_one_is_chosen() {
        let core = core_with("");
        let options = core.agent_options();
        assert_eq!(options.len(), 5);
        assert_eq!(options[0].label, "Claude Code");
        let acp = options
            .iter()
            .find(|option| option.choice == AgentChoice::Acp);
        assert!(!acp.unwrap().ready);
    }

    #[test]
    fn a_refresh_can_be_every_minute_to_every_quarter_hour() {
        assert_eq!(core_with("").refresh_intervals(), vec![1, 3, 5, 10, 15]);
    }
}
