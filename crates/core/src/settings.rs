//! What a person has set in the Settings window, kept as a small TOML file. Every setting has a default, a file that's
//! missing or can't be read gives the defaults, and a setting this version doesn't know is left alone.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use jiff::{Timestamp, ToSpan as _, Zoned};
use serde::{Deserialize, Serialize};

use crate::agent::{AgentKind, Chosen};
use crate::files::write_atomically;
use crate::prompts::OwnPrompt;

/// A repository whose pull requests are kept out of the lists, for a time or for good. Unlike a Snooze, nothing new
/// on them ends it: it's the repository you've no time for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excluded {
    /// `owner/name`, or `owner/*` for all of an owner's repositories (`repo_matches`).
    pub repo: String,
    /// When it comes back; none for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Timestamp>,
}

/// How long to exclude a repository for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExcludeFor {
    Day,
    Week,
    Month,
    Good,
}

impl ExcludeFor {
    /// When it ends, from `now`: none for good.
    pub fn until(self, now: &Zoned) -> Option<Timestamp> {
        let span = match self {
            ExcludeFor::Day => 1.day(),
            ExcludeFor::Week => 1.week(),
            ExcludeFor::Month => 1.month(),
            ExcludeFor::Good => return None,
        };
        Some(
            now.checked_add(span)
                .unwrap_or_else(|_| now.clone())
                .timestamp(),
        )
    }
}

/// The light or dark look: following the system, or fixed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    /// Every choice, in the order the Settings window lists them.
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }
}

/// The typeface a note's words are set in. It's kept as a word: `app`, `code`, `serif`, or a family's name.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum NoteFont {
    /// The one the rest of the app is in, whichever the theme says.
    #[default]
    App,
    /// The one the code is in, whichever the theme says.
    Code,
    /// A serif, as on a printed page.
    Serif,
    /// A family installed, by its name.
    Family(String),
}

impl NoteFont {
    /// The ones that follow the theme or stand for a kind of face, rather than naming a family.
    pub const PRESETS: [NoteFont; 3] = [NoteFont::App, NoteFont::Code, NoteFont::Serif];

    /// The word it's kept as.
    pub fn key(&self) -> &str {
        match self {
            NoteFont::App => "app",
            NoteFont::Code => "code",
            NoteFont::Serif => "serif",
            NoteFont::Family(family) => family,
        }
    }
}

impl From<String> for NoteFont {
    fn from(word: String) -> Self {
        match word.as_str() {
            "app" => NoteFont::App,
            "code" => NoteFont::Code,
            "serif" => NoteFont::Serif,
            _ => NoteFont::Family(word),
        }
    }
}

impl From<NoteFont> for String {
    fn from(font: NoteFont) -> Self {
        font.key().to_string()
    }
}

/// How big a note's words are beside the code.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoteSize {
    Smaller,
    #[default]
    Same,
    Larger,
}

impl NoteSize {
    pub const ALL: [NoteSize; 3] = [NoteSize::Smaller, NoteSize::Same, NoteSize::Larger];
}

/// How notes, the forge's comments, House notes and the tour's stops are shown on a diff.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cards {
    /// Each a block under its lines, pushing the code below it down.
    Blocks,
    /// Each a card floating beside its lines, leaving the code where it is, even where the card covers some.
    Floating,
    /// Floating where there's room beside the code for the card, and a block where there isn't, so no code is covered.
    #[default]
    FloatingWithRoom,
}

impl Cards {
    /// Every choice, in the order the Settings window lists them.
    pub const ALL: [Cards; 3] = [Cards::Blocks, Cards::Floating, Cards::FloatingWithRoom];

    /// What the two settings this one replaced chose, read from a settings file that has them and not this: either one
    /// set away from its old default says which way someone leaned, and otherwise there's the new default.
    fn from_before(table: &toml::Table) -> Cards {
        let on = |key: &str| table.get(key).and_then(toml::Value::as_bool) == Some(true);
        match (on("notes_floating"), on("tour_card_pinned")) {
            (true, false) => Cards::Floating,
            (false, true) => Cards::Blocks,
            _ => Cards::default(),
        }
    }
}

/// When a guided tour includes a flow or architecture diagram.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TourDiagrams {
    /// Include a flow or architecture diagram on every tour.
    Always,
    /// Include one whenever the pull request touches multiple components, changes flow, or shifts architecture.
    #[default]
    WhenHelpful,
    /// Omit diagrams from tours unless requested explicitly with Add Diagram.
    Off,
}

impl TourDiagrams {
    /// Every choice, in the order the Settings window lists them.
    pub const ALL: [TourDiagrams; 3] = [
        TourDiagrams::Always,
        TourDiagrams::WhenHelpful,
        TourDiagrams::Off,
    ];

    fn is_default(&self) -> bool {
        *self == Self::WhenHelpful
    }
}

/// How much the Agent helps while resolving merge or rebase conflicts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConflictAgent {
    /// Ask the Agent per conflict (`a`) or per commit (`⇧A`); proposals appear inline.
    #[default]
    OnDemand,
    /// Automatically ask the Agent to propose resolutions when entering each commit; you still review and apply.
    PerCommit,
    /// Keep conflict resolution manual without automatic prompts or Agent toolbar emphasis.
    Manual,
}

impl ConflictAgent {
    /// Every choice, in the order the Settings window lists them.
    pub const ALL: [ConflictAgent; 3] = [
        ConflictAgent::OnDemand,
        ConflictAgent::PerCommit,
        ConflictAgent::Manual,
    ];
}

/// The ACP agent the Agent panel runs when the agent is one, from the ACP registry or a command of your own: Typecase's,
/// kept in the settings as it is.
pub use typecase_agent::AcpChoice;

/// A filter kept under a name, to jump back to: the name it's listed by, and the filter as the filter bar writes it,
/// such as `is:failing -label:wip`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub name: String,
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: Appearance,
    /// The theme shown in light mode, by its name in Typecase: `Typecase Light` or `Gruvppuccin Light`.
    pub light_theme: String,
    /// The theme shown in dark mode: `Typecase Dark`, `Gruvppuccin Dark` or `Nightbrew Cove`.
    pub dark_theme: String,
    /// How much bigger than the theme's sizes text is drawn: one of [`TEXT_SCALES`].
    pub text_scale: f32,
    /// The shortcut that brings the app forward from any app, as `global-hotkey` reads it: `ctrl+alt+super+Space`.
    pub hotkey: String,
    /// How often every Account is asked again, in minutes.
    pub refresh_minutes: u32,
    /// Whether Sparkle offers betas, which come before a release. A beta starts with them on, so it keeps getting
    /// them until they're switched off; a tester moves on to the release that follows, since builds only go up.
    pub beta_updates: bool,
    /// Each list's pull requests under a heading for each repository.
    pub group_by_repo: bool,
    /// Notes on a diff are ruled off with a wavy line, as an editor underlines; off, with a straight one.
    pub wavy_notes: bool,
    /// Notes, the forge's comments, House notes and the tour's stops on a diff: blocks under their lines, or cards
    /// floating beside them. Floating, each mark is a marker in the gutter and only the one moved to is a card.
    pub cards: Cards,
    /// When guided tours include a flow or architecture diagram: always, when helpful, or never.
    #[serde(default, skip_serializing_if = "TourDiagrams::is_default")]
    pub tour_diagrams: TourDiagrams,
    /// Standing instructions appended to every guided tour prompt (empty for Red Pen's default).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tour_instructions: String,
    /// A note's words on a diff are slanted, as handwriting is; off, upright. Cards over the diff are upright either
    /// way.
    pub note_italic: bool,
    pub note_font: NoteFont,
    pub note_size: NoteSize,
    /// A note's words are in its ink's colour, red for a Finding and so on; off, in the text's own.
    pub note_in_ink: bool,
    /// The coding agent of your own that the Agent panel talks to.
    pub agent: AgentKind,
    /// The Agent panel floats over the right of the pull request, leaving the diff its width, rather than taking a
    /// column of the window beside it.
    pub agent_floating: bool,
    /// How the Agent helps in Resolve Conflicts mode: on demand, proposing per commit, or manual only.
    pub conflict_agent: ConflictAgent,
    /// The folders your clones are in, to read a pull request's whole files from when one has its head commit, as
    /// `clones::folders` reads them; none for the usual ones (`clones::USUAL`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clones: Vec<String>,
    /// Repositories whose pull requests aren't shown, from any Account, for a time or for good. Their pull requests
    /// are still fetched and kept, so including one again shows them at once.
    pub excluded: Vec<Excluded>,
    /// The repositories to Limit the lists to, each `owner/name` or `owner/*`; none for every one. A pull request
    /// you picked or follow is shown anyway, and an Exclude still keeps one out. Written when empty too, since saving
    /// keeps what the file had and an empty list left out would bring the last one back.
    pub limited_to: Vec<String>,
    /// The ACP agent the panel runs when `agent` is one; none until one's chosen. A table, so after the plain values.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acp: Option<AcpChoice>,
    /// The model and effort chosen in the Agent panel for each agent, by its name in this file (`claude`, `pi`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub chosen: BTreeMap<String, Chosen>,
    /// The Saved Searches, in the order they're listed and numbered for ⌘1 to ⌘9. Last, since TOML puts tables
    /// after plain values.
    pub searches: Vec<SavedSearch>,
    /// Prompts of your own, to send the agent from the menus as Red Pen's own are. The first nine have Commands.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<OwnPrompt>,
    /// MCP servers of your own the agent is given beside Red Pen's, as `[[mcp]]`: another app's, such as Corkboard's,
    /// or a service's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<McpServer>,
    /// Which of your other apps on this Mac, such as Corkboard, the agent may use the tools of, and which never to
    /// ask about, as `[apps]`.
    #[serde(
        default,
        skip_serializing_if = "typecase_agent::discovery::Decisions::is_empty"
    )]
    pub apps: typecase_agent::discovery::Decisions,
    /// How a review by specialists runs, and which of Red Pen's are turned off, as `[specialists]`.
    #[serde(
        default,
        skip_serializing_if = "crate::specialists::Specialists::is_default"
    )]
    pub specialists: crate::specialists::Specialists,
    /// Specialists of yours, and changes to Red Pen's, as `[[specialist]]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub specialist: Vec<crate::specialists::OwnSpecialist>,
    /// Commands of your own to open a pull request's folder with, as `[[open_with]]`. The first nine have Commands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_with: Vec<crate::open_with::OpenWith>,
}

/// An MCP server of your own, as the settings file keeps it:
///
/// ```toml
/// [[mcp]]
/// name = "corkboard"
/// command = "corkboard"
/// args = ["mcp"]
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    pub name: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// What it's run with in its environment, as an API key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

impl McpServer {
    /// As Typecase gives it to the agent.
    pub fn to_server(&self) -> typecase_agent::Server {
        self.env.iter().fold(
            typecase_agent::Server::new(&self.name, &self.command).args(self.args.clone()),
            |server, (name, value)| server.env(name, value),
        )
    }

    /// As Typecase's Agent settings chose it.
    pub fn from_server(server: &typecase_agent::Server) -> McpServer {
        McpServer {
            name: server.name.clone(),
            command: server.command.clone(),
            args: server.args.clone(),
            env: server.env.clone(),
        }
    }
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            appearance: Appearance::default(),
            light_theme: "Typecase Light".to_string(),
            dark_theme: "Typecase Dark".to_string(),
            text_scale: 1.0,
            hotkey: "ctrl+alt+super+Space".to_string(),
            refresh_minutes: 3,
            beta_updates: crate::VERSION.contains("-beta"),
            group_by_repo: false,
            wavy_notes: true,
            cards: Cards::default(),
            tour_diagrams: TourDiagrams::default(),
            tour_instructions: String::new(),
            note_italic: true,
            note_font: NoteFont::default(),
            note_size: NoteSize::default(),
            note_in_ink: false,
            agent: AgentKind::default(),
            agent_floating: false,
            conflict_agent: ConflictAgent::default(),
            clones: vec![],
            excluded: vec![],
            limited_to: vec![],
            acp: None,
            chosen: BTreeMap::new(),
            prompts: vec![],
            mcp: vec![],
            apps: Default::default(),
            searches: vec![],
            specialists: Default::default(),
            specialist: vec![],
            open_with: vec![],
        }
    }
}

impl Settings {
    /// The model and effort chosen for `agent` in the Agent panel; none for its own.
    pub fn chosen(&self, agent: AgentKind) -> Chosen {
        self.chosen
            .get(&agent_key(agent))
            .cloned()
            .unwrap_or_default()
    }

    /// Keeps `chosen` for `agent`; nothing chosen leaves it out of the file.
    pub fn set_chosen(&mut self, agent: AgentKind, chosen: Chosen) {
        let key = agent_key(agent);
        if chosen == Chosen::default() {
            self.chosen.remove(&key);
        } else {
            self.chosen.insert(key, chosen);
        }
    }
}

/// An agent's name as the settings file writes it, as `agent = "claude"` does.
pub(crate) fn agent_key(agent: AgentKind) -> String {
    serde_json::to_value(agent)
        .ok()
        .and_then(|name| name.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// The text sizes on offer, as multiples of the theme's own.
pub const TEXT_SCALES: [f32; 7] = [0.85, 1.0, 1.15, 1.3, 1.5, 1.75, 2.0];

/// The scale `steps` along from `current`, staying inside the range. A saved scale that isn't one of the steps moves
/// to the nearest.
pub fn step_text_scale(current: f32, steps: isize) -> f32 {
    let nearest = TEXT_SCALES
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - current).abs().total_cmp(&(*b - current).abs()))
        .map_or(1, |(index, _)| index);
    let index = (nearest as isize + steps).clamp(0, TEXT_SCALES.len() as isize - 1);
    TEXT_SCALES[index as usize]
}

impl Settings {
    /// Whether `repo` (`owner/name`, in any case) is excluded at `now`.
    pub fn excludes(&self, repo: &str, now: Timestamp) -> bool {
        excludes(&self.excluded, repo, now)
    }

    /// Excludes `repo` until `until` (none for good), in place of any time it had, forgetting those that have ended
    /// by `now`.
    pub fn exclude(&mut self, repo: &str, until: Option<Timestamp>, now: Timestamp) {
        exclude(&mut self.excluded, repo, until, now);
    }

    /// Whether a pull request in `repo` at `now` is kept out of the lists, by an Exclude or by not being in the
    /// repositories they're limited to; `chosen` when it's one you picked or follow, which a limit lets through.
    pub fn leaves_out(&self, repo: &str, chosen: bool, now: Timestamp) -> bool {
        leaves_out(&self.excluded, &self.limited_to, repo, chosen, now)
    }

    /// Includes `repo` again.
    pub fn include(&mut self, repo: &str) {
        self.excluded
            .retain(|excluded| !excluded.repo.eq_ignore_ascii_case(repo));
    }

    /// Keeps `query` as a Saved Search called `name`, in place of one already called that (in any case), or else
    /// after the rest.
    pub fn save_search(&mut self, name: &str, query: &str) {
        let search = SavedSearch {
            name: name.trim().to_string(),
            query: query.trim().to_string(),
        };
        match self
            .searches
            .iter_mut()
            .find(|kept| kept.name.eq_ignore_ascii_case(&search.name))
        {
            Some(kept) => *kept = search,
            None => self.searches.push(search),
        }
    }

    /// The settings in `path`, or the defaults if there's no file there or it doesn't parse.
    pub fn load(path: &Path) -> Settings {
        let Some(text) = fs::read_to_string(path).ok() else {
            return Settings::default();
        };
        let Ok(mut settings) = toml::from_str::<Settings>(&text) else {
            return Settings::default();
        };
        if let Ok(table) = text.parse::<toml::Table>()
            && !table.contains_key("cards")
        {
            settings.cards = Cards::from_before(&table);
        }
        settings
    }

    /// Writes the settings to `path`, making its folder if need be. Settings the file has that this version doesn't
    /// know are kept, so going back and forth between versions loses nothing.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut table: toml::Table = fs::read_to_string(path)
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or_default();
        let ours = toml::Table::try_from(self).map_err(io::Error::other)?;
        table.extend(ours);
        let text = toml::to_string(&table).map_err(io::Error::other)?;
        write_atomically(path, text.as_bytes())
    }
}

/// Whether `excluded` keeps `repo` (`owner/name`, in any case) out at `now`.
pub fn excludes(excluded: &[Excluded], repo: &str, now: Timestamp) -> bool {
    excluded.iter().any(|excluded| {
        repo_matches(&excluded.repo, repo) && excluded.until.is_none_or(|until| now < until)
    })
}

/// Whether `limited_to` lets `repo` into the lists: when it's empty, or `repo` matches one of them.
pub fn limit_shows(limited_to: &[String], repo: &str) -> bool {
    limited_to.is_empty() || limited_to.iter().any(|kept| repo_matches(kept, repo))
}

/// Whether a pull request in `repo` is kept out of the lists at `now`: excluded, or outside `limited_to` and not one
/// you `chosen` to see, by picking it or following its repository.
pub fn leaves_out(
    excluded: &[Excluded],
    limited_to: &[String],
    repo: &str,
    chosen: bool,
    now: Timestamp,
) -> bool {
    excludes(excluded, repo, now) || (!chosen && !limit_shows(limited_to, repo))
}

/// Whether `pattern`, an `owner/name` or `owner/*`, takes in `repo` (`owner/name`), in any case. The owner is
/// compared whole, so `acme/*` isn't `acme-corp/web`.
pub fn repo_matches(pattern: &str, repo: &str) -> bool {
    match (pattern.split_once('/'), repo.split_once('/')) {
        (Some((owner, "*")), Some((repo_owner, _))) => owner.eq_ignore_ascii_case(repo_owner),
        _ => pattern.eq_ignore_ascii_case(repo),
    }
}

/// Excludes `repo` in `excluded` until `until`, in place of any time it had, forgetting those ended by `now`.
pub fn exclude(excluded: &mut Vec<Excluded>, repo: &str, until: Option<Timestamp>, now: Timestamp) {
    excluded.retain(|kept| {
        !kept.repo.eq_ignore_ascii_case(repo) && kept.until.is_none_or(|until| now < until)
    });
    excluded.push(Excluded {
        repo: repo.to_string(),
        until,
    });
    excluded.sort_by_key(|kept| kept.repo.to_lowercase());
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::agent::AcpAgent;

    use super::{
        AcpChoice, AgentKind, Appearance, Cards, Chosen, Excluded, NoteFont, NoteSize, SavedSearch,
        Settings, TEXT_SCALES, step_text_scale,
    };
    use std::fs;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder.join("settings.toml")
    }

    /// Codex, as the ACP registry makes it ready.
    fn codex() -> AcpChoice {
        AcpChoice::registered(
            "codex-acp",
            AcpAgent::new("Codex", "node").args([
                "/caches/acp/agents/codex-acp/node_modules/@agentclientprotocol/codex-acp/dist/index.js",
            ]),
        )
    }

    #[test]
    fn what_you_said_about_your_other_apps_is_kept_as_an_apps_table() {
        use typecase_agent::discovery::{Answer, Decisions};
        let text = "[apps]\nallowed = [\"corkboard\"]\ndeclined = [\"microfiche\"]\n";
        let settings: Settings = toml::from_str(text).unwrap();
        assert_eq!(
            settings.apps,
            Decisions::default()
                .answered("corkboard", Answer::Allow)
                .answered("microfiche", Answer::Never)
        );
        let written = toml::to_string(&settings).unwrap();
        assert_eq!(
            toml::from_str::<Settings>(&written).unwrap().apps,
            settings.apps
        );
        assert!(
            !toml::to_string(&Settings::default())
                .unwrap()
                .contains("[apps]")
        );
    }

    #[test]
    fn your_own_mcp_servers_are_kept_as_mcp_tables() {
        let text = "[[mcp]]\nname = \"corkboard\"\ncommand = \"corkboard\"\nargs = [\"mcp\"]\n\n\
                    [[mcp]]\nname = \"linear\"\ncommand = \"npx\"\n\n[mcp.env]\nLINEAR_API_KEY = \"k\"\n";
        let settings: Settings = toml::from_str(text).unwrap();
        assert_eq!(settings.mcp.len(), 2);
        let corkboard = settings.mcp[0].to_server();
        assert_eq!(
            corkboard,
            typecase_agent::Server::new("corkboard", "corkboard").args(["mcp"])
        );
        assert_eq!(settings.mcp[1].to_server().env["LINEAR_API_KEY"], "k");
        assert_eq!(super::McpServer::from_server(&corkboard), settings.mcp[0]);
        let written = toml::to_string(&settings).unwrap();
        assert_eq!(
            toml::from_str::<Settings>(&written).unwrap().mcp,
            settings.mcp
        );
        assert!(
            !toml::to_string(&Settings::default())
                .unwrap()
                .contains("mcp"),
            "none, no table"
        );
    }

    #[test]
    fn each_agents_model_and_effort_and_the_acp_agent_read_plainly() {
        let mut settings = Settings {
            agent: AgentKind::Acp,
            acp: Some(codex()),
            ..Settings::default()
        };
        settings.set_chosen(
            AgentKind::Claude,
            Chosen::new(Some("opus".to_string()), None),
        );
        settings.set_chosen(AgentKind::Pi, Chosen::new(None, Some("high".to_string())));
        settings.set_chosen(AgentKind::Pig, Chosen::default());
        assert_eq!(
            settings.chosen(AgentKind::Claude).model.as_deref(),
            Some("opus")
        );
        assert_eq!(settings.chosen(AgentKind::Omp), Chosen::default());
        let text = toml::to_string(&settings).unwrap();
        let tail = &text[text.find("[acp]").unwrap()..];
        insta::assert_snapshot!(tail, @r#"
        [acp]
        id = "codex-acp"

        [acp.agent]
        label = "Codex"
        command = "node"
        args = ["/caches/acp/agents/codex-acp/node_modules/@agentclientprotocol/codex-acp/dist/index.js"]

        [chosen.claude]
        model = "opus"

        [chosen.pi]
        effort = "high"
        "#);
    }

    #[test]
    fn settings_come_back_as_they_were_saved() {
        let path = scratch("round-trip");
        let settings = Settings {
            appearance: Appearance::Dark,
            light_theme: "Gruvppuccin Light".to_string(),
            dark_theme: "Nightbrew Cove".to_string(),
            text_scale: 1.3,
            hotkey: "ctrl+alt+super+KeyN".to_string(),
            refresh_minutes: 10,
            beta_updates: true,
            group_by_repo: true,
            wavy_notes: false,
            cards: Cards::Blocks,
            tour_diagrams: super::TourDiagrams::Always,
            tour_instructions: "Call out SQL migrations and breaking API changes.".to_string(),
            note_italic: false,
            note_font: NoteFont::Serif,
            note_size: NoteSize::Larger,
            note_in_ink: true,
            agent: AgentKind::Acp,
            agent_floating: true,
            conflict_agent: super::ConflictAgent::PerCommit,
            clones: vec!["~/src".to_string()],
            excluded: vec![Excluded {
                repo: "acme/legacy".to_string(),
                until: Some("2026-12-01T09:00:00Z".parse().unwrap()),
            }],
            limited_to: vec!["acme/*".to_string()],
            acp: Some(codex()),
            chosen: BTreeMap::from([(
                "claude".to_string(),
                Chosen::new(Some("opus".to_string()), Some("high".to_string())),
            )]),
            prompts: vec![],
            mcp: vec![],
            apps: Default::default(),
            searches: vec![SavedSearch {
                name: "Failing".to_string(),
                query: "is:failing -label:\"good first issue\"".to_string(),
            }],
            specialists: crate::specialists::Specialists {
                at_once: 2,
                off: vec!["removed".to_string()],
                ..Default::default()
            },
            specialist: vec![crate::specialists::OwnSpecialist {
                name: "migrations".to_string(),
                looks_for: Some("Database migrations.".to_string()),
                agent: Some("pi".to_string()),
                ..Default::default()
            }],
            open_with: vec![crate::open_with::OpenWith {
                name: "Herdr".to_string(),
                command: "herdr-app do space.new --folder \"$REDPEN_FOLDER\"".to_string(),
                login: true,
            }],
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
    }

    #[test]
    fn a_settings_file_reads_plainly() {
        let settings = Settings {
            appearance: Appearance::System,
            light_theme: "Typecase Light".to_string(),
            dark_theme: "Nightbrew Cove".to_string(),
            text_scale: 1.0,
            hotkey: "ctrl+alt+super+Space".to_string(),
            refresh_minutes: 3,
            beta_updates: false,
            group_by_repo: false,
            wavy_notes: true,
            cards: Cards::FloatingWithRoom,
            tour_diagrams: super::TourDiagrams::WhenHelpful,
            tour_instructions: String::new(),
            note_italic: true,
            note_font: NoteFont::App,
            note_size: NoteSize::Same,
            note_in_ink: false,
            agent: AgentKind::Claude,
            agent_floating: false,
            conflict_agent: super::ConflictAgent::OnDemand,
            clones: vec![],
            excluded: vec![],
            limited_to: vec![],
            acp: None,
            chosen: BTreeMap::new(),
            prompts: vec![],
            mcp: vec![],
            apps: Default::default(),
            searches: vec![SavedSearch {
                name: "Platform".to_string(),
                query: "repo:acme/api repo:acme/web".to_string(),
            }],
            // Left as they are, so the file says nothing about them.
            specialists: Default::default(),
            specialist: vec![],
            open_with: vec![],
        };
        let text = toml::to_string(&settings).unwrap();
        insta::assert_snapshot!(text, @r#"
        appearance = "system"
        light_theme = "Typecase Light"
        dark_theme = "Nightbrew Cove"
        text_scale = 1.0
        hotkey = "ctrl+alt+super+Space"
        refresh_minutes = 3
        beta_updates = false
        group_by_repo = false
        wavy_notes = true
        cards = "floating-with-room"
        note_italic = true
        note_font = "app"
        note_size = "same"
        note_in_ink = false
        agent = "claude"
        agent_floating = false
        conflict_agent = "on-demand"
        excluded = []
        limited_to = []

        [[searches]]
        name = "Platform"
        query = "repo:acme/api repo:acme/web"
        "#);
    }

    #[test]
    fn a_notes_font_is_kept_as_a_word_or_the_name_of_a_family() {
        let path = scratch("note-font");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for (written, font) in [
            ("serif", NoteFont::Serif),
            ("code", NoteFont::Code),
            ("Iosevka Aile", NoteFont::Family("Iosevka Aile".into())),
        ] {
            std::fs::write(&path, format!("note_font = \"{written}\"\n")).unwrap();
            assert_eq!(Settings::load(&path).note_font, font);
        }
        let settings = Settings {
            note_font: NoteFont::Family("Charter".into()),
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).note_font, settings.note_font);
    }

    #[test]
    fn the_two_settings_cards_replaced_carry_over_a_choice_made_in_them() {
        let read = |name: &str, text: &str| {
            let path = scratch(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            Settings::load(&path).cards
        };
        assert_eq!(
            read(
                "floating-before",
                "notes_floating = true\ntour_card_pinned = false\n"
            ),
            Cards::Floating
        );
        assert_eq!(
            read(
                "pinned-before",
                "notes_floating = false\ntour_card_pinned = true\n"
            ),
            Cards::Blocks
        );
        assert_eq!(
            read(
                "defaults-before",
                "notes_floating = false\ntour_card_pinned = false\n"
            ),
            Cards::FloatingWithRoom
        );
        assert_eq!(
            read(
                "chosen-since",
                "notes_floating = true\ncards = \"blocks\"\n"
            ),
            Cards::Blocks
        );
    }

    #[test]
    fn a_repository_is_excluded_until_its_time_or_for_good() {
        use super::ExcludeFor;
        let now: jiff::Zoned = "2026-11-04T15:00[America/New_York]".parse().unwrap();
        let at = now.timestamp();
        let mut settings = Settings::default();
        settings.exclude("acme/web", ExcludeFor::Day.until(&now), at);
        settings.exclude("Acme/API", ExcludeFor::Good.until(&now), at);
        settings.exclude("acme/web", ExcludeFor::Week.until(&now), at);
        assert_eq!(
            settings.excluded.len(),
            2,
            "once each, the latest time kept"
        );
        assert!(settings.excludes("acme/api", at), "in any case");
        let later = |days: i64| at + jiff::SignedDuration::from_hours(24 * days);
        assert!(settings.excludes("acme/web", later(6)));
        assert!(
            !settings.excludes("acme/web", later(7)),
            "back after a week"
        );
        assert!(settings.excludes("acme/api", later(400)), "for good");
        settings.exclude("acme/infra", None, later(8));
        assert_eq!(settings.excluded.len(), 2, "an ended one is forgotten");
        settings.include("ACME/api");
        assert!(!settings.excludes("acme/api", at));
        let month = ExcludeFor::Month.until(&now).unwrap();
        assert_eq!(
            month.to_string(),
            "2026-12-04T20:00:00Z",
            "a calendar month"
        );
    }

    #[test]
    fn an_owner_with_a_star_takes_in_all_its_repositories_and_no_other_owner() {
        let now = jiff::Timestamp::now();
        let mut settings = Settings::default();
        settings.exclude("Phin-Tech/*", None, now);
        assert!(settings.excludes("phin-tech/redpen", now));
        assert!(settings.excludes("PHIN-TECH/corkboard", now));
        assert!(!settings.excludes("phin-tech-labs/redpen", now));
        assert!(!settings.excludes("sam/phin-tech", now));
        settings.include("Phin-Tech/*");
        assert!(!settings.excludes("phin-tech/redpen", now));
    }

    #[test]
    fn a_limit_shows_only_its_repositories_but_lets_through_those_you_chose() {
        let now = jiff::Timestamp::now();
        let mut settings = Settings::default();
        assert!(
            !settings.leaves_out("anyone/anything", false, now),
            "no limit, everything"
        );
        settings.limited_to = vec!["phin-tech/*".to_string(), "acme/api".to_string()];
        assert!(!settings.leaves_out("phin-tech/redpen", false, now));
        assert!(!settings.leaves_out("Acme/API", false, now));
        assert!(settings.leaves_out("acme/web", false, now));
        assert!(
            !settings.leaves_out("acme/web", true, now),
            "picked or followed"
        );
        settings.exclude("phin-tech/legacy", None, now);
        assert!(
            settings.leaves_out("phin-tech/legacy", false, now),
            "an Exclude wins"
        );
        assert!(settings.leaves_out("phin-tech/legacy", true, now));
    }

    #[test]
    fn a_limit_taken_away_stays_away_once_saved() {
        let path = scratch("limit");
        let mut settings = Settings {
            limited_to: vec!["phin-tech/*".to_string()],
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        settings.limited_to.clear();
        settings.save(&path).unwrap();
        assert!(Settings::load(&path).limited_to.is_empty());
    }

    #[test]
    fn saving_a_search_under_a_name_it_has_replaces_it() {
        let mut settings = Settings::default();
        settings.save_search("Failing", "is:failing");
        settings.save_search(" Mine ", "is:mine ");
        settings.save_search("failing", "is:failing -is:draft");
        let kept: Vec<_> = settings
            .searches
            .iter()
            .map(|search| (search.name.as_str(), search.query.as_str()))
            .collect();
        assert_eq!(
            kept,
            [("failing", "is:failing -is:draft"), ("Mine", "is:mine")]
        );
    }

    #[test]
    fn a_missing_or_broken_file_gives_the_defaults() {
        let path = scratch("broken");
        assert_eq!(Settings::load(&path), Settings::default());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "appearance = [").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn saving_keeps_settings_from_another_version() {
        let path = scratch("unknown");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "appearance = \"light\"\nfrom_the_future = 3\n").unwrap();
        let mut settings = Settings::load(&path);
        assert_eq!(settings.appearance, Appearance::Light);
        settings.appearance = Appearance::System;
        settings.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("from_the_future = 3"), "{text}");
        assert!(text.contains("appearance = \"system\""), "{text}");
    }

    #[test]
    fn text_size_steps_stop_at_both_ends() {
        let last = TEXT_SCALES[TEXT_SCALES.len() - 1];
        assert_eq!(step_text_scale(1.0, 1), 1.15);
        assert_eq!(step_text_scale(1.0, -5), TEXT_SCALES[0]);
        assert_eq!(step_text_scale(last, 1), last);
    }

    #[test]
    fn an_odd_saved_text_size_steps_from_the_nearest() {
        assert_eq!(step_text_scale(1.2, 0), 1.15);
        assert_eq!(step_text_scale(9.0, -1), 1.75);
    }
}
