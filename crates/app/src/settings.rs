//! The Settings window (⌘,) and the settings behind it, which `redpen_core::Settings` keeps in
//! `~/.config/redpen/settings.toml` (`$XDG_CONFIG_HOME/redpen` when that's set). `REDPEN_SETTINGS` points somewhere
//! else.

use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Sizable as _, StyledExt as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    radio::RadioGroup,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::{
    AcpChoice, AgentKind, Appearance, Cards, Forge, NoteFont, NoteSize, Settings, TokenSource,
    repo_to_follow, step_text_scale,
};
use rust_i18n::t;
use typecase_agent::registry::{self, Registry};

use crate::cli::{self, Installed};
use crate::login_item;
use crate::shortcuts::RunAction;
use crate::update;
use crate::{commands, database, queue, theme};

/// The Forges an Account can be on, in the order Settings offers them.
const FORGES: [Forge; 3] = [Forge::GitHub, Forge::Forgejo, Forge::Gitea];

/// How often Red Pen can refresh, in minutes.
const REFRESH_MINUTES: [u32; 5] = [1, 3, 5, 10, 15];

/// The settings, where they're kept, and the Settings window if it's open.
struct Prefs {
    settings: Settings,
    path: Option<PathBuf>,
    window: Option<AnyWindowHandle>,
}

impl Global for Prefs {}

/// A file the app keeps between runs, `name` in `~/.config/redpen`: `settings.toml`, `state.toml`, `data.sqlite`.
/// They go beside `REDPEN_SETTINGS` when that's set. Captures keep none otherwise, so a frame never depends on, or
/// changes, what's kept.
pub fn file(name: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("REDPEN_SETTINGS") {
        let path = PathBuf::from(path);
        return Some(match name {
            "settings.toml" => path,
            _ => path.with_file_name(name),
        });
    }
    if cfg!(feature = "screenshot") {
        return None;
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let folder = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|config| !config.is_empty())
        .map_or_else(|| home.join(".config"), PathBuf::from)
        .join("redpen");
    // Red Pen kept these in Application Support up to 0.3.1; the first look here brings them over, before anything
    // opens one, whether it's the app or the MCP server asking.
    static MOVED: std::sync::Once = std::sync::Once::new();
    MOVED.call_once(|| {
        let old = home.join("Library/Application Support/tech.phin.redpen");
        if let Err(error) = redpen_core::move_files(&old, &folder) {
            tracing::warn!(
                "couldn't move {} to {}: {error}",
                old.display(),
                folder.display()
            );
        }
    });
    Some(folder.join(name))
}

/// Reads the settings. Before any window opens, since the theme follows them.
pub fn init(cx: &mut App) {
    let path = file("settings.toml");
    let settings = path.as_deref().map(Settings::load).unwrap_or_default();
    update::set_beta(settings.beta_updates);
    cx.set_global(Prefs {
        settings,
        path,
        window: None,
    });
}

/// Settings that start at the defaults and are kept nowhere, for a test that changes them.
#[cfg(test)]
pub fn in_memory(cx: &mut App) {
    cx.set_global(Prefs {
        settings: Settings::default(),
        path: None,
        window: None,
    });
}

/// The settings as they stand, or the defaults before [`init`].
pub fn current(cx: &App) -> Settings {
    cx.try_global::<Prefs>()
        .map(|prefs| prefs.settings.clone())
        .unwrap_or_default()
}

/// Keeps the appearance and themes chosen in Typecase's picker, which has shown them already.
pub fn keep_theme(appearance: Appearance, light: String, dark: String, cx: &mut App) {
    if !cx.has_global::<Prefs>() {
        return;
    }
    let prefs = cx.global_mut::<Prefs>();
    let mut settings = prefs.settings.clone();
    settings.appearance = appearance;
    settings.light_theme = light;
    settings.dark_theme = dark;
    if prefs.settings == settings {
        return;
    }
    prefs.settings = settings;
    if let Some(path) = &prefs.path
        && let Err(error) = prefs.settings.save(path)
    {
        tracing::warn!("settings not saved to {}: {error}", path.display());
    }
}

/// Changes the settings, saves them, and redraws every window with them.
fn change(window: &mut Window, cx: &mut App, edit: impl FnOnce(&mut Settings)) {
    let mut settings = current(cx);
    edit(&mut settings);
    if let Some(prefs) = cx.try_global::<Prefs>()
        && prefs.settings == settings
    {
        return;
    }
    if cx.has_global::<Prefs>() {
        let prefs = cx.global_mut::<Prefs>();
        prefs.settings = settings;
        if let Some(path) = &prefs.path
            && let Err(error) = prefs.settings.save(path)
        {
            tracing::warn!("settings not saved to {}: {error}", path.display());
        }
    }
    // The theme is the app's, so setting it from this window changes every one; the others only need drawing.
    theme::pick_mode(window, cx);
    cx.refresh_windows();
}

/// Changes the repositories excluded, saves them, and redraws every window: from the queue, with no window to hand.
/// The caller makes the lists again.
/// Where ACP agents from the registry are kept: Red Pen's caches, beside the folder the Agent panel works in.
fn acp_folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Caches/tech.phin.redpen/acp"))
}

/// The Agent panel's own `bin`, first on an agent's `PATH`, as the panel gives it.
fn agent_bin() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Caches/tech.phin.redpen/agent/bin"))
}

/// Keeps the model and effort chosen for `agent` in the Agent panel.
pub fn set_chosen(agent: redpen_core::AgentKind, chosen: redpen_core::Chosen, cx: &mut App) {
    edit_quietly(cx, |settings| settings.set_chosen(agent, chosen));
}

/// Keeps the ACP agent made ready from the registry, for the Agent panel to run.
pub fn set_acp(choice: redpen_core::AcpChoice, cx: &mut App) {
    edit_quietly(cx, |settings| settings.acp = Some(choice));
    cx.refresh_windows();
}

/// Edits the settings and saves them, with no window to tell of it, as a choice made in the Agent panel has.
fn edit_quietly(cx: &mut App, edit: impl FnOnce(&mut Settings)) {
    if !cx.has_global::<Prefs>() {
        return;
    }
    let prefs = cx.global_mut::<Prefs>();
    edit(&mut prefs.settings);
    if let Some(path) = &prefs.path
        && let Err(error) = prefs.settings.save(path)
    {
        tracing::warn!("settings not saved to {}: {error}", path.display());
    }
}

pub fn change_excluded(cx: &mut App, edit: impl FnOnce(&mut Vec<redpen_core::Excluded>)) {
    edit_quietly(cx, |settings| edit(&mut settings.excluded));
    cx.refresh_windows();
}

/// Makes the lists again, as after the repositories excluded change from here.
fn rebuild_lists(cx: &mut App) {
    if let Some(queue) = queue::get(cx) {
        queue.update(cx, |queue, cx| queue.rebuild(cx));
    }
}

/// Groups each list's pull requests by repository, or stops.
pub fn set_group_by_repo(on: bool, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.group_by_repo = on);
}

/// Rules notes off with a wavy line, or a straight one.
pub fn set_wavy_notes(on: bool, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.wavy_notes = on);
}

/// How notes, comments and the tour's stops are shown on a diff: under their lines, floating, or floating where there's room.
pub fn set_cards(cards: Cards, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.cards = cards);
}

/// Sets notes' words slanted or upright.
pub fn set_note_italic(on: bool, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.note_italic = on);
}

/// Sets notes' words in the app's font, the code's, or a serif.
pub fn set_note_font(font: NoteFont, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.note_font = font);
}

/// Sets notes' words smaller than, as big as, or bigger than the code beside them.
pub fn set_note_size(size: NoteSize, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.note_size = size);
}

/// Sets notes' words in their ink's colour or the text's.
pub fn set_note_in_ink(on: bool, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.note_in_ink = on);
}

/// Asks every Account again this often.
pub fn set_refresh_minutes(minutes: u32, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.refresh_minutes = minutes);
}

/// Talks to `kind` in the Agent panel from its next message on.
pub fn set_agent(kind: redpen_core::AgentKind, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.agent = kind);
}

pub fn set_appearance(appearance: Appearance, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.appearance = appearance);
}
pub fn set_beta_updates(on: bool, window: &mut Window, cx: &mut App) {
    update::set_beta(on);
    change(window, cx, |settings| settings.beta_updates = on);
}

/// Keeps `query` as the Saved Search called `name`, and puts it in the menus.
pub fn save_search(name: &str, query: &str, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.save_search(name, query));
    menus_again(cx);
}

/// Forgets the Saved Search at `index`; the ones after it move up a number.
pub fn remove_search(index: usize, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| {
        if index < settings.searches.len() {
            settings.searches.remove(index);
        }
    });
    menus_again(cx);
}

/// The menus name each Saved Search, so they're built again when one changes.
fn menus_again(cx: &mut App) {
    cx.set_menus(crate::menus::menus(&current(cx).searches));
}

/// Makes text a step bigger (1), smaller (-1), or with 0, its actual size.
pub fn step_text(steps: isize, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| {
        settings.text_scale = if steps == 0 {
            1.0
        } else {
            step_text_scale(settings.text_scale, steps)
        };
    });
}

/// Opens the Settings window, or brings it forward if it's open.
pub fn open(cx: &mut App) {
    let open = cx.try_global::<Prefs>().and_then(|prefs| prefs.window);
    if let Some(handle) = open
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let bounds = Bounds::centered(None, size(px(600.), px(760.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(480.), px(400.))),
        is_minimizable: false,
        titlebar: Some(TitlebarOptions {
            title: Some(t!("%{app} Settings", app = "Red Pen").into_owned().into()),
            ..TitleBar::title_bar_options()
        }),
        show: !cfg!(feature = "screenshot"),
        focus: !cfg!(feature = "screenshot"),
        ..TitleBar::window_options()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| SettingsView::new(window, cx))
    }) {
        Ok((handle, _)) => {
            if cx.has_global::<Prefs>() {
                cx.global_mut::<Prefs>().window = Some(handle);
            }
        }
        Err(error) => tracing::error!("the Settings window didn't open: {error}"),
    }
}

pub struct SettingsView {
    focus: FocusHandle,
    /// Adding an Account: which Forge, its host, and the token.
    forge: usize,
    host: Entity<InputState>,
    token: Entity<InputState>,
    /// What became of the last thing tried: an Account added, or why it wasn't.
    said: Option<(bool, String)>,
    checking: bool,
    /// Following a repository, and through which Account.
    repo: Entity<InputState>,
    follow_through: usize,
    hotkey: Entity<InputState>,
    /// A repository to exclude for good, as typed.
    exclude: Entity<InputState>,
    /// Each Account's organizations, as typed, by its id: made as the Account is first shown.
    orgs: std::collections::HashMap<i64, Entity<InputState>>,
    /// Whether Red Pen opens at login, and whether macOS wants that allowed first. Asking macOS is a call to a system
    /// service, too slow for every frame, so it's asked when the window opens or comes forward, and after a change.
    login: (bool, bool),
    /// Whether the `redpen` command and the agent skill are installed, read as `login` is.
    installed: (Installed, Installed),
    /// Installing one of them, which isn't done twice at once.
    installing: bool,
    /// The ACP registry's agents that run here, once it's read, or why it couldn't be.
    acp_agents: Option<Result<Vec<registry::Agent>, String>>,
    /// Making an ACP agent ready, by its name, or why the last one couldn't be.
    acp: Acp,
    /// Reading the registry, or making an agent ready.
    acp_task: Option<Task<()>>,
    _inputs: Vec<Subscription>,
}

/// Where making an ACP agent ready has got to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Acp {
    Idle,
    Preparing(String),
    Failed(String),
}

impl SettingsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let host = cx.new(|cx| InputState::new(window, cx).placeholder("github.com"));
        let token = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("A personal access token").into_owned())
                .masked(true)
        });
        let repo = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("owner/name, or its address").into_owned())
        });
        let exclude = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("owner/name, or its address").into_owned())
        });
        let shortcut = current(cx).hotkey;
        let hotkey = cx.new(|cx| InputState::new(window, cx).default_value(shortcut));
        let mut inputs = vec![
            cx.subscribe_in(&token, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_account(window, cx);
                }
            }),
            cx.subscribe_in(&repo, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.follow(window, cx);
                }
            }),
            cx.subscribe_in(
                &exclude,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.exclude(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &hotkey,
                window,
                |this, state, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        let shortcut = state.read(cx).value().trim().to_string();
                        if !shortcut.is_empty() {
                            change(window, cx, |settings| settings.hotkey = shortcut);
                            this.said = Some((
                                true,
                                t!("The new shortcut works from the next time Red Pen opens.")
                                    .into_owned(),
                            ));
                            cx.notify();
                        }
                    }
                },
            ),
        ];
        // Asked again when the window comes forward, as after allowing it in System Settings.
        inputs.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.login = (login_item::is_on(), login_item::needs_approval());
                this.installed = (cli::command_status(), cli::skill_status());
                cx.notify();
            }
        }));
        Self {
            focus,
            login: (login_item::is_on(), login_item::needs_approval()),
            installed: (cli::command_status(), cli::skill_status()),
            installing: false,
            forge: 0,
            host,
            token,
            said: None,
            checking: false,
            repo,
            follow_through: 0,
            hotkey,
            orgs: std::collections::HashMap::new(),
            exclude,
            acp_agents: None,
            acp: Acp::Idle,
            acp_task: None,
            _inputs: inputs,
        }
    }

    /// Reads the ACP registry off the main thread, kept an hour in Red Pen's caches, for the agents it offers.
    fn read_registry(&mut self, cx: &mut Context<Self>) {
        if self.acp_agents.is_some() || self.acp_task.is_some() {
            return;
        }
        let Some(folder) = acp_folder() else {
            self.acp_agents = Some(Err(t!("There's no home folder for it.").into_owned()));
            return;
        };
        let read =
            cx.background_spawn(async move { Registry::fetch(&folder.join("registry.json")) });
        self.acp_task = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.acp_task = None;
                this.acp_agents = Some(
                    read.map(|registry| registry.runnable().cloned().collect())
                        .map_err(|error| error.to_string()),
                );
                cx.notify();
            });
        }));
    }

    /// Makes `agent` ready off the main thread, installing it into Red Pen's caches if it must, then keeps it as the
    /// ACP agent the Agent panel runs.
    fn prepare_acp(&mut self, agent: registry::Agent, cx: &mut Context<Self>) {
        let (Some(folder), Some(bin)) = (acp_folder(), agent_bin()) else {
            return;
        };
        self.acp = Acp::Preparing(agent.name.clone());
        let id = agent.id.clone();
        let name = agent.name.clone();
        let prepare = cx.background_spawn(async move {
            let search = typecase_agent::path::search_path(&bin);
            registry::prepare(&agent, &folder.join("agents"), &search)
        });
        self.acp_task = Some(cx.spawn(async move |this, cx| {
            let prepared = prepare.await;
            let _ = this.update(cx, |this, cx| {
                this.acp_task = None;
                match prepared {
                    Ok(agent) => {
                        this.acp = Acp::Idle;
                        set_acp(AcpChoice { id, agent }, cx);
                    }
                    Err(error) => {
                        this.acp = Acp::Failed(
                            t!(
                                "%{agent} couldn't be made ready: %{error}",
                                agent = name,
                                error = error.to_string()
                            )
                            .into_owned(),
                        );
                    }
                }
                cx.notify();
            });
        }));
    }

    /// The ACP agent to choose, from the registry, and what's become of the one chosen.
    fn acp_choice(
        &mut self,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.read_registry(cx);
        let view = cx.entity();
        let muted = cx.theme().muted_foreground;
        let chosen = settings.acp.as_ref().map(|choice| choice.id.clone());
        let agents = match &self.acp_agents {
            Some(Ok(agents)) => agents.clone(),
            _ => vec![],
        };
        let label = settings
            .acp
            .as_ref()
            .map(|choice| choice.agent.label.clone())
            .unwrap_or_else(|| t!("Choose an ACP agent…").into_owned());
        let about = match (&self.acp, &self.acp_agents) {
            (Acp::Preparing(name), _) => t!("Making %{agent} ready…", agent = name).into_owned(),
            (Acp::Failed(why), _) => why.clone(),
            (Acp::Idle, Some(Err(why))) => t!("The ACP registry couldn't be read: %{error}", error = why).into_owned(),
            (Acp::Idle, None) => t!("Reading the ACP registry…").into_owned(),
            (Acp::Idle, Some(Ok(_))) => match settings.acp.as_ref().and_then(|choice| {
                agents.iter().find(|agent| agent.id == choice.id)
            }) {
                Some(agent) => agent.description.clone(),
                None => t!(
                    "Any agent in the ACP registry, as editors such as Zed list them, installed the first time it's                      chosen."
                )
                .into_owned(),
            },
        };
        let busy = matches!(self.acp, Acp::Preparing(_));
        v_flex()
            .gap_1()
            // As wide as its label, not the section.
            .items_start()
            .child(
                Button::new("acp-agent")
                    .outline()
                    .small()
                    .label(label)
                    .disabled(busy || agents.is_empty())
                    .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                        menu = menu.scrollable(true).max_h(px(360.));
                        for agent in &agents {
                            let (view, agent) = (view.clone(), agent.clone());
                            menu = menu.item(
                                PopupMenuItem::new(agent.name.clone())
                                    .checked(chosen.as_deref() == Some(agent.id.as_str()))
                                    .on_click(move |_, _, cx| {
                                        let agent = agent.clone();
                                        view.update(cx, |this, cx| this.prepare_acp(agent, cx));
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .child(div().text_sm().text_color(muted).child(about))
    }

    /// Does `work`, installing the command or the skill, off the main thread, and says how it went.
    fn install(&mut self, work: fn() -> anyhow::Result<String>, cx: &mut Context<Self>) {
        if self.installing {
            return;
        }
        self.installing = true;
        cx.notify();
        let task = cx.background_spawn(async move { work() });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |this, cx| {
                this.installing = false;
                this.installed = (cli::command_status(), cli::skill_status());
                match done {
                    Ok(said) => this.say(true, said, cx),
                    Err(error) => this.say(false, format!("{error:#}"), cx),
                }
            });
        })
        .detach();
    }

    /// The command line: the `redpen` command and the skill telling an agent how to use it, each with whether it's
    /// installed and a button to install it.
    fn command_line_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let row = |id: &'static str,
                   label: String,
                   state: String,
                   work: fn() -> anyhow::Result<String>,
                   cx: &mut Context<Self>| {
            h_flex()
                .gap_3()
                .items_center()
                .child(
                    // One width for both, in rems so it grows with the text, so what each says lines up.
                    Button::new(id)
                        .outline()
                        .flex_none()
                        .w(rems(14.))
                        .label(label)
                        .disabled(self.installing)
                        .on_click(cx.listener(move |this, _, _, cx| this.install(work, cx))),
                )
                .child(div().min_w_0().text_sm().text_color(muted).child(state))
        };
        let command = match &self.installed.0 {
            Installed::No => t!("Not installed. Terminals and agents run Red Pen's commands, such as redpen poll, by this name.").into_owned(),
            Installed::Current => t!("Installed in ~/.local/bin.").into_owned(),
            Installed::Other(target) => t!("~/.local/bin/redpen runs another copy of Red Pen: %{target}", target = target).into_owned(),
        };
        let skill = match &self.installed.1 {
            Installed::No => t!(
                "Not installed. It tells a coding agent how to take your feedback on Local Changes."
            )
            .into_owned(),
            Installed::Current => t!("Installed in ~/.claude/skills/redpen.").into_owned(),
            Installed::Other(what) => t!("Installed, %{what}.", what = what).into_owned(),
        };
        v_flex()
            .gap_2()
            .child(row(
                "install-cli",
                t!("Install redpen Command").into_owned(),
                command,
                cli::install_command,
                cx,
            ))
            .child(row(
                "install-skill",
                t!("Install Agent Skill").into_owned(),
                skill,
                cli::install_skill,
                cx,
            ))
            .into_any_element()
    }

    fn say(&mut self, worked: bool, what: String, cx: &mut Context<Self>) {
        self.said = Some((worked, what));
        cx.notify();
    }

    /// Checks the token pasted in by asking the Forge who it is, keeps it in the Keychain, and adds the Account.
    fn add_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        let forge = FORGES[self.forge];
        let typed = self.host.read(cx).value().trim().to_lowercase();
        let host = match (typed.as_str(), forge) {
            ("", Forge::GitHub) => "github.com".to_string(),
            ("", _) => {
                return self.say(
                    false,
                    t!("Say which host it's on, like git.example.com.").into_owned(),
                    cx,
                );
            }
            (host, _) => host
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/')
                .to_string(),
        };
        let token = self.token.read(cx).value().trim().to_string();
        if token.is_empty() {
            return self.say(false, t!("Paste a token first.").into_owned(), cx);
        }
        self.checking = true;
        self.say(
            true,
            t!("Checking the token with %{host}…", host = host).into_owned(),
            cx,
        );
        let task = cx.background_spawn(async move {
            let login = redpen_forges::viewer(forge, &host, &token)?;
            redpen_forges::token::save(&host, &login, &token)?;
            anyhow::Ok((host, login))
        });
        cx.spawn_in(window, async move |this, cx| {
            let checked = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.checking = false;
                match checked {
                    Ok((host, login)) => {
                        database::add_account(forge, &host, &login, TokenSource::Keychain, cx);
                        this.token
                            .update(cx, |token, cx| token.set_value("", window, cx));
                        this.say(
                            true,
                            t!("Added %{login} on %{host}.", login = login, host = host)
                                .into_owned(),
                            cx,
                        );
                        queue::refresh(cx);
                    }
                    Err(error) => this.say(false, format!("{error:#}"), cx),
                }
            });
        })
        .detach();
    }

    /// Adds the GitHub account `gh` is signed in to, using its token rather than one of Red Pen's own.
    fn use_gh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.say(true, t!("Asking gh…").into_owned(), cx);
        let task = cx.background_spawn(async move {
            let token = redpen_forges::token::gh("github.com")?;
            redpen_forges::github_viewer("github.com", &token)
        });
        cx.spawn_in(window, async move |this, cx| {
            let login = task.await;
            let _ = this.update_in(cx, |this, _, cx| match login {
                Ok(login) => {
                    database::add_account(Forge::GitHub, "github.com", &login, TokenSource::Gh, cx);
                    this.say(
                        true,
                        t!("Added %{login} on github.com, through gh.", login = login).into_owned(),
                        cx,
                    );
                    queue::refresh(cx);
                }
                Err(error) => this.say(false, format!("{error:#}"), cx),
            });
        })
        .detach();
    }

    /// Follows the repository typed in: through the Account on its host, if it's an address, or the one chosen.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let accounts = database::accounts(cx);
        let typed = self.repo.read(cx).value().to_string();
        let Some((host, repo)) = repo_to_follow(&typed) else {
            return self.say(
                false,
                t!("That isn't owner/name, or a repository's address.").into_owned(),
                cx,
            );
        };
        let account = match &host {
            Some(host) => accounts.iter().find(|account| account.host == *host),
            None => accounts.get(self.follow_through).or(accounts.first()),
        };
        let Some(account) = account else {
            return self.say(
                false,
                match host {
                    Some(host) => t!(
                        "There's no account on %{host} to follow it through.",
                        host = host
                    )
                    .into_owned(),
                    None => t!("Add an account first.").into_owned(),
                },
                cx,
            );
        };
        database::follow(account.id, &repo, cx);
        self.repo
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.say(true, t!("Following %{repo}.", repo = repo).into_owned(), cx);
        queue::refresh(cx);
    }

    /// The box for the organizations Account `id` brings, made the first time it's shown, keeping what's typed
    /// when Return is pressed or the box is left.
    fn orgs_input(
        &mut self,
        id: i64,
        orgs: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(input) = self.orgs.get(&id) {
            return input.clone();
        }
        let typed = orgs.join(" ");
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("Every organization, or only these: acme acme-labs").into_owned())
                .default_value(typed)
        });
        let kept = cx.subscribe_in(
            &input,
            window,
            move |this, state, event: &InputEvent, _, cx| {
                if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    return;
                }
                let orgs = redpen_core::orgs_from(&state.read(cx).value());
                let before = database::accounts(cx)
                    .into_iter()
                    .find(|account| account.id == id)
                    .map(|account| account.orgs);
                if before.as_ref() == Some(&orgs) {
                    return;
                }
                database::set_orgs(id, &orgs, cx);
                let said = if orgs.is_empty() {
                    t!("Bringing pull requests from every organization.").into_owned()
                } else {
                    t!(
                        "Bringing pull requests from %{orgs} only.",
                        orgs = orgs.join(", ")
                    )
                    .into_owned()
                };
                this.say(true, said, cx);
                queue::refresh(cx);
            },
        );
        self._inputs.push(kept);
        self.orgs.insert(id, input.clone());
        input
    }

    fn accounts_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let accounts = database::accounts(cx);
        let inputs: Vec<Entity<InputState>> = accounts
            .iter()
            .map(|account| self.orgs_input(account.id, &account.orgs, window, cx))
            .collect();
        let theme = cx.theme();
        let has_gh = accounts
            .iter()
            .any(|account| account.token == TokenSource::Gh);
        let muted = theme.muted_foreground;
        v_flex()
            .gap_3()
            .child(v_flex().gap_3().children(accounts.iter().zip(inputs).map(|(account, orgs)| {
                let id = account.id;
                let how = match account.token {
                    TokenSource::Gh => t!("through gh"),
                    TokenSource::Keychain => t!("token in the Keychain"),
                };
                let row = h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .child(format!("{} @ {}", account.login, account.host)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(format!("{} · {how}", account.forge.name())),
                    )
                    .child(
                        Button::new(SharedString::from(format!("remove-{id}")))
                            .ghost()
                            .small()
                            .label(t!("Remove").into_owned())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                database::remove_account(id, cx);
                                this.orgs.remove(&id);
                                queue::refresh(cx);
                                cx.notify();
                            })),
                    );
                v_flex()
                    .gap_1()
                    .child(row)
                    .child(Input::new(&orgs).small().h(rems(1.75)))
            })))
            .when(accounts.is_empty(), |this| {
                this.child(div().text_sm().text_color(muted).child(t!("No accounts yet.").into_owned()))
            })
            .child(
                RadioGroup::horizontal("forge")
                    .children(FORGES.map(|forge| forge.name()))
                    .selected_index(Some(self.forge))
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.forge = *ix;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().w(px(170.)).child(Input::new(&self.host)))
                    .child(div().flex_1().child(Input::new(&self.token)))
                    .child(
                        Button::new("add-account")
                            .primary()
                            .label(t!("Add").into_owned())
                            .loading(self.checking)
                            .on_click(cx.listener(|this, _, window, cx| this.add_account(window, cx))),
                    ),
            )
            .child(div().text_xs().text_color(muted).child(
                t!("A read-only token is enough to see pull requests; merging from Red Pen needs one that can write.")
                    .into_owned(),
            ))
            .when(!has_gh, |this| {
                this.child(
                    Button::new("use-gh")
                        .outline()
                        .label(t!("Use gh's GitHub account").into_owned())
                        .on_click(cx.listener(|this, _, window, cx| this.use_gh(window, cx))),
                )
            })
            .into_any_element()
    }

    /// Excludes the repository typed, for good, from every Account.
    fn exclude(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.exclude.read(cx).value().trim().to_string();
        let Some((_, repo)) = repo_to_follow(&typed) else {
            return self.say(
                false,
                t!("That isn't owner/name, or a repository's address.").into_owned(),
                cx,
            );
        };
        change_excluded(cx, |excluded| {
            redpen_core::exclude(excluded, &repo, None, jiff::Timestamp::now());
        });
        rebuild_lists(cx);
        self.exclude
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.say(true, t!("Excluded %{repo}.", repo = repo).into_owned(), cx);
    }

    fn excluded_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let now = jiff::Timestamp::now();
        let zone = jiff::tz::TimeZone::system();
        let excluded: Vec<redpen_core::Excluded> = current(cx)
            .excluded
            .into_iter()
            .filter(|excluded| excluded.until.is_none_or(|until| now < until))
            .collect();
        v_flex()
            .gap_3()
            .child(div().text_xs().text_color(muted).child(
                t!("Their pull requests aren't shown, from any account. x d, x w, x m and x x exclude the selected one's repository for a day, a week, a month or for good.").into_owned(),
            ))
            .child(v_flex().gap_1().children(excluded.into_iter().map(|excluded| {
                let id = SharedString::from(format!("include-{}", excluded.repo));
                let until = match excluded.until {
                    Some(until) => t!(
                        "until %{when}",
                        when = until.to_zoned(zone.clone()).strftime("%a %-d %b, %-H:%M").to_string()
                    ),
                    None => t!("for good"),
                };
                let repo = excluded.repo.clone();
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(excluded.repo))
                    .child(div().text_sm().text_color(muted).child(until.into_owned()))
                    .child(
                        Button::new(id)
                            .ghost()
                            .small()
                            .label(t!("Include Again").into_owned())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                change_excluded(cx, |excluded| {
                                    excluded.retain(|kept| !kept.repo.eq_ignore_ascii_case(&repo));
                                });
                                rebuild_lists(cx);
                                cx.notify();
                            })),
                    )
            })))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.exclude)))
                    .child(
                        Button::new("exclude")
                            .outline()
                            .label(t!("Exclude").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.exclude(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn following_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let accounts = database::accounts(cx);
        let several = accounts.len() > 1;
        let follows: Vec<(i64, String, String)> = accounts
            .iter()
            .flat_map(|account| {
                account.follows.iter().map(|repo| {
                    (
                        account.id,
                        repo.clone(),
                        format!("{} @ {}", account.login, account.host),
                    )
                })
            })
            .collect();
        v_flex()
            .gap_3()
            .child(div().text_xs().text_color(muted).child(
                t!("Open pull requests in these show under Following, even when they ask nothing of you.").into_owned(),
            ))
            .child(v_flex().gap_1().children(follows.into_iter().map(|(account, repo, through)| {
                let id = SharedString::from(format!("unfollow-{account}-{repo}"));
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(repo.clone()))
                    .when(several, |row| row.child(div().text_sm().text_color(muted).child(through)))
                    .child(
                        Button::new(id)
                            .ghost()
                            .small()
                            .label(t!("Unfollow").into_owned())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                database::unfollow(account, &repo, cx);
                                queue::refresh(cx);
                                cx.notify();
                            })),
                    )
            })))
            .when(several, |this| {
                this.child(
                    RadioGroup::horizontal("follow-through")
                        .children(accounts.iter().map(|account| format!("{} @ {}", account.login, account.host)))
                        .selected_index(Some(self.follow_through))
                        .on_click(cx.listener(|this, ix: &usize, _, cx| {
                            this.follow_through = *ix;
                            cx.notify();
                        })),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.repo)))
                    .child(
                        Button::new("follow")
                            .outline()
                            .label(t!("Follow").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.follow(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

/// The Saved Searches, numbered as ⌘1 to ⌘9 runs them, each with what it filters by.
fn searches_section(searches: &[redpen_core::SavedSearch], muted: Hsla) -> AnyElement {
    if searches.is_empty() {
        return div()
            .text_sm()
            .text_color(muted)
            .child(
                t!("None yet. Filter the lists, then choose View › Saved Searches › Save Search….")
                    .into_owned(),
            )
            .into_any_element();
    }
    v_flex()
        .gap_1()
        .children(searches.iter().enumerate().map(|(index, search)| {
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .w(rems(1.5))
                        .text_sm()
                        .text_color(muted)
                        .when(index < 9, |this| this.child(format!("⌘{}", index + 1))),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(search.name.clone())
                        .child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .truncate()
                                .child(search.query.clone()),
                        ),
                )
                .child(
                    Button::new(SharedString::from(format!("forget-search-{index}")))
                        .ghost()
                        .small()
                        .label(t!("Remove").into_owned())
                        .on_click(move |_, window, cx| remove_search(index, window, cx)),
                )
        }))
        .into_any_element()
}

/// A titled part of the window.
fn section(title: std::borrow::Cow<str>, body: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().text_sm().font_semibold().child(title.into_owned()))
        .child(body)
}

/// How notes' words are set, each choice on a row of its own, over a note set that way to see it by.
fn note_text_section(muted: Hsla, cx: &App) -> impl IntoElement {
    let settings = current(cx);
    let row = |label: std::borrow::Cow<str>, choices: AnyElement| {
        h_flex()
            .gap_3()
            .child(
                div()
                    .w(rems(4.5))
                    .flex_none()
                    .text_sm()
                    .text_color(muted)
                    .child(label.into_owned()),
            )
            .child(choices)
    };
    let theme = cx.theme();
    let sample = crate::changes::note_words(
        v_flex()
            .mt_1()
            .pl_3()
            .py_1()
            .border_l_2()
            .border_color(theme.danger.opacity(0.75)),
        theme.danger.opacity(0.75),
        true,
        cx,
    )
    .child(
        t!("This lease is never given back if the worker panics. Hold it in a guard?").into_owned(),
    );
    v_flex()
        .gap_2()
        .child(row(
            t!("Slant"),
            RadioGroup::horizontal("note-slant")
                .children([t!("Italic").into_owned(), t!("Upright").into_owned()])
                .selected_index(Some(usize::from(!settings.note_italic)))
                .on_click(|ix, window, cx| set_note_italic(*ix == 0, window, cx))
                .into_any_element(),
        ))
        .child(row(
            t!("Font"),
            RadioGroup::horizontal("note-font")
                .children(NoteFont::ALL.map(|font| match font {
                    NoteFont::App => t!("The app's").into_owned(),
                    NoteFont::Code => t!("The code's").into_owned(),
                    NoteFont::Serif => t!("Serif").into_owned(),
                }))
                .selected_index(
                    NoteFont::ALL
                        .iter()
                        .position(|font| *font == settings.note_font),
                )
                .on_click(|ix, window, cx| set_note_font(NoteFont::ALL[*ix], window, cx))
                .into_any_element(),
        ))
        .child(row(
            t!("Size"),
            RadioGroup::horizontal("note-size")
                .children(NoteSize::ALL.map(|size| match size {
                    NoteSize::Smaller => t!("Smaller").into_owned(),
                    NoteSize::Same => t!("As the code").into_owned(),
                    NoteSize::Larger => t!("Larger").into_owned(),
                }))
                .selected_index(
                    NoteSize::ALL
                        .iter()
                        .position(|size| *size == settings.note_size),
                )
                .on_click(|ix, window, cx| set_note_size(NoteSize::ALL[*ix], window, cx))
                .into_any_element(),
        ))
        .child(row(
            t!("Colour"),
            RadioGroup::horizontal("note-colour")
                .children([t!("The text's").into_owned(), t!("Its ink's").into_owned()])
                .selected_index(Some(usize::from(settings.note_in_ink)))
                .on_click(|ix, window, cx| set_note_in_ink(*ix == 1, window, cx))
                .into_any_element(),
        ))
        .child(sample)
}

fn text_button(id: &'static str, label: std::borrow::Cow<str>, steps: isize) -> Button {
    Button::new(id)
        .outline()
        .label(label.into_owned())
        .on_click(move |_, window, cx| step_text(steps, window, cx))
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let settings = current(cx);
        let every = REFRESH_MINUTES
            .iter()
            .position(|minutes| *minutes == settings.refresh_minutes);
        let said = self.said.clone();
        let (danger, muted) = (theme.danger, theme.muted_foreground);
        let accounts = self.accounts_section(window, cx);
        let following = self.following_section(cx);
        let excluded = self.excluded_section(cx);
        let command_line = self.command_line_section(cx);
        let acp_choice = self.acp_choice(&settings, cx);
        let theme = cx.theme();
        let sparkle = update::available();
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Settings")
            .on_action(cx.listener(|_, action: &RunAction, window, cx| {
                commands::run(action.name, window, cx);
            }))
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(TitleBar::new().child(t!("Settings").into_owned()))
            .child(
                v_flex()
                    .id("settings")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_6()
                    .gap_6()
                    .when_some(said, |this, (worked, said)| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(if worked { muted } else { danger })
                                .child(said),
                        )
                    })
                    .child(section(t!("Accounts"), accounts))
                    .child(section(t!("Following"), following))
                    .child(section(t!("Excluded Repositories"), excluded))
                    .child(section(t!("Saved Searches"), searches_section(&settings.searches, muted)))
                    .child(section(
                        t!("Notes on a Diff"),
                        RadioGroup::horizontal("note-rule")
                            .children([t!("Wavy line").into_owned(), t!("Straight line").into_owned()])
                            .selected_index(Some(usize::from(!settings.wavy_notes)))
                            .on_click(|ix, window, cx| set_wavy_notes(*ix == 0, window, cx)),
                    ))
                    .child(section(t!("Note Text"), note_text_section(muted, cx)))
                    .child(section(
                        t!("Notes, Comments and Tour Stops on a Diff"),
                        v_flex()
                            .gap_1()
                            .child(
                                RadioGroup::vertical("cards")
                                    .children(Cards::ALL.map(|cards| match cards {
                                        Cards::Blocks => t!("Under their lines").into_owned(),
                                        Cards::Floating => t!("Floating beside them").into_owned(),
                                        Cards::FloatingWithRoom => {
                                            t!("Floating where there's room").into_owned()
                                        }
                                    }))
                                    .selected_index(
                                        Cards::ALL.iter().position(|cards| *cards == settings.cards),
                                    )
                                    .on_click(|ix, window, cx| {
                                        set_cards(Cards::ALL[*ix], window, cx);
                                    }),
                            )
                            .child(div().text_xs().text_color(muted).child(
                                t!(
                                    "Floating leaves the code where it is. Where there's no room \
                                     beside the code, the card goes under its lines rather than \
                                     cover any."
                                )
                                .into_owned(),
                            )),
                    ))
                    .child(section(
                        t!("Refresh Every"),
                        RadioGroup::horizontal("refresh")
                            .children(REFRESH_MINUTES.map(|minutes| {
                                t!("%{minutes} min", minutes = minutes).into_owned()
                            }))
                            .selected_index(every)
                            .on_click(|ix, window, cx| {
                                set_refresh_minutes(REFRESH_MINUTES[*ix], window, cx);
                            }),
                    ))
                    .child(section(
                        t!("Shortcut to Bring Red Pen Forward"),
                        v_flex().gap_1().child(Input::new(&self.hotkey)).child(
                            div().text_xs().text_color(muted).child(
                                t!("Like ctrl+alt+super+Space. Press Return to keep it.")
                                    .into_owned(),
                            ),
                        ),
                    ))
                    .child(section(
                        t!("Startup"),
                        v_flex()
                            .gap_2()
                            .child(
                                Switch::new("login")
                                    .label(t!("Open %{app} at login", app = "Red Pen").into_owned())
                                    .checked(self.login.0)
                                    .on_click(cx.listener(|this, on, _, cx| {
                                        if let Err(error) = login_item::set(*on) {
                                            tracing::warn!("open at login not changed: {error:#}");
                                        }
                                        this.login = (login_item::is_on(), login_item::needs_approval());
                                        cx.notify();
                                    })),
                            )
                            .when(self.login.1, |this| {
                                this.child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(theme.muted_foreground)
                                                .child(t!("macOS asks you to allow it first.").into_owned()),
                                        )
                                        .child(
                                            Button::new("login-items")
                                                .outline()
                                                .label(t!("Open Login Items").into_owned())
                                                .on_click(|_, _, _| login_item::open_system_settings()),
                                        ),
                                )
                            }),
                    ))
                    .child(section(t!("Command Line"), command_line))
                    // Typecase's: the appearance, and a theme for each mode, each shown in its own colours.
                    .child(typecase::theme::ThemePicker::new("themes"))
                    .child(section(
                        t!("Agent"),
                        v_flex()
                            .gap_2()
                            .child(
                                RadioGroup::horizontal("agent")
                                    .children(
                                        redpen_core::AgentKind::ALL.map(|kind| kind.label().to_string()),
                                    )
                                    .selected_index(
                                        redpen_core::AgentKind::ALL.iter().position(|kind| *kind == settings.agent),
                                    )
                                    .on_click(|ix, window, cx| {
                                        set_agent(redpen_core::AgentKind::ALL[*ix], window, cx);
                                    }),
                            )
                            .when(settings.agent == AgentKind::Acp, |section| {
                                section.child(acp_choice)
                            })
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(
                                        t!(
                                            "The coding agent you already use, signed in as you are, talks about \
                                             pull requests in the Agent panel. It's kept to Red Pen's own tools."
                                        )
                                        .into_owned(),
                                    ),
                            ),
                    ))
                    .child(section(
                        t!("Text Size"),
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(text_button("smaller", t!("Smaller"), -1))
                            .child(text_button("actual", t!("Actual Size"), 0))
                            .child(text_button("bigger", t!("Bigger"), 1))
                            .child(
                                div()
                                    .pl_2()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{:.0}%", settings.text_scale * 100.)),
                            ),
                    ))
                    .child(section(
                        t!("Updates"),
                        v_flex()
                            .gap_3()
                            .child(
                                Switch::new("automatic")
                                    .label(t!("Check for updates automatically").into_owned())
                                    .checked(update::automatic())
                                    .disabled(!sparkle)
                                    .on_click(|on, window, _| {
                                        update::set_automatic(*on);
                                        window.refresh();
                                    }),
                            )
                            .child(
                                Switch::new("beta")
                                    .label(t!("Get beta versions, which come before a release").into_owned())
                                    .checked(settings.beta_updates)
                                    .on_click(|on, window, cx| set_beta_updates(*on, window, cx)),
                            )
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        Button::new("check")
                                            .outline()
                                            .label(t!("Check Now").into_owned())
                                            .disabled(!sparkle)
                                            .on_click(|_, _, _| {
                                                update::check();
                                            }),
                                    )
                                    .child(div().text_sm().text_color(theme.muted_foreground).child(
                                        if sparkle {
                                            t!("Once a day, %{app} looks for a newer release on apps.phin.tech.", app = "Red Pen")
                                        } else {
                                            t!("Updates come with the released app.")
                                        }
                                        .into_owned(),
                                    )),
                            ),
                    ))
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Prefs, SettingsView, current, set_appearance};
    use crate::{database, queue, theme};
    use gpui_kit::base::Root;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{AppContext as _, Context, Focusable as _};
    use gpui_kit::{TestAppContext, VisualTestContext};
    use redpen_core::{Appearance, Settings};

    #[gpui_kit::test]
    fn an_account_can_be_kept_to_some_organizations(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            super::in_memory(cx);
            database::init(cx);
            queue::init(cx);
            database::add_account(
                redpen_core::Forge::GitHub,
                "github.com",
                "me",
                redpen_core::TokenSource::Gh,
                cx,
            );
        });
        let made = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (_, cx) = cx.add_window_view(|window, cx: &mut Context<Root>| {
            let settings = cx.new(|cx| SettingsView::new(window, cx));
            *made.borrow_mut() = Some(settings.clone());
            Root::new(settings, window, cx)
        });
        let settings = made.borrow_mut().take().unwrap();
        cx.run_until_parked();
        let input = cx.update(|_, cx| settings.read(cx).orgs.values().next().cloned().unwrap());
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.set_value("@acme, acme-labs", window, cx)
            });
            input.read(cx).focus_handle(cx).focus(window, cx);
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let orgs = cx.update(|_, cx| database::accounts(cx)[0].orgs.clone());
        assert_eq!(orgs, ["acme", "acme-labs"]);
    }

    #[gpui_kit::test]
    fn choosing_an_appearance_saves_it_and_changes_the_theme(cx: &mut TestAppContext) {
        let path =
            std::env::temp_dir().join(format!("redpen-settings-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            cx.set_global(Prefs {
                settings: Settings::default(),
                path: Some(path.clone()),
                window: None,
            });
        });
        let window = cx.add_window(|_, _| gpui_kit::Empty);
        let cx = &mut VisualTestContext::from_window(*window, cx);
        cx.update(|window, cx| set_appearance(Appearance::Dark, window, cx));
        cx.update(|_, cx| {
            assert_eq!(current(cx).appearance, Appearance::Dark);
            assert!(cx.theme().mode.is_dark());
        });
        assert_eq!(Settings::load(&path).appearance, Appearance::Dark);
        cx.update(|window, cx| set_appearance(Appearance::Light, window, cx));
        cx.update(|_, cx| assert!(!cx.theme().mode.is_dark()));
        let _ = std::fs::remove_file(&path);
    }
}
