//! The Settings window (⌘,) and the settings behind it, which `redpen_core::Settings` keeps in
//! `~/.config/redpen/settings.toml` (`$XDG_CONFIG_HOME/redpen` when that's set). `REDPEN_SETTINGS` points somewhere
//! else.
//!
//! The window is Typecase's settings frame: a sidebar of [`Section`]s, with a search box that finds each setting by
//! its name, what it says and its keywords, and the one chosen beside it. Each setting is a gpui-kit item, its name
//! on the left and its control on the right, and one that's been changed can be put back with the section's reset
//! button. Changes apply as they're made. Settings opens on the section shown last.

use std::borrow::Cow;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::setting::{
    RenderOptions, SettingField, SettingGroup, SettingItem, SettingPage,
};
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Selectable as _, Sizable as _, StyledExt as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::open_with::OpenWith;
use redpen_core::{
    AcpChoice, AgentKind, Appearance, Cards, Forge, McpServer, NoteFont, NoteSize, Settings,
    TEXT_SCALES, TokenSource, TourDiagrams, repo_to_follow, repos_to_match, step_text_scale,
};
use rust_i18n::t;
use typecase::agent_settings::{AgentSettings, AgentSettingsEvent, AgentSettingsSetup};
use typecase::apps_settings::AppsSettings;
use typecase::font_picker::{self, FontPicker, FontPickerEvent, Preset};
use typecase::settings::{Choice, SettingsFrame};

use crate::cli::{self, Installed};
use crate::shortcuts::RunAction;
use crate::update;
use crate::{commands, database, queue, restore, theme};
use crate::{login_item, menu_bar};

/// The Forges an Account can be on, in the order Settings offers them.
const FORGES: [Forge; 3] = [Forge::GitHub, Forge::Forgejo, Forge::Gitea];

/// How often Red Pen can refresh, in minutes.
const REFRESH_MINUTES: [u32; 5] = [1, 3, 5, 10, 15];

/// The settings, where they're kept, and the Settings window if it's open.
struct Prefs {
    settings: Settings,
    path: Option<PathBuf>,
    window: Option<AnyWindowHandle>,
    /// The view in that window, to show a section in.
    view: Option<WeakEntity<SettingsView>>,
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
        view: None,
    });
}

/// Settings that start at the defaults and are kept nowhere, for a test that changes them.
#[cfg(test)]
pub fn in_memory(cx: &mut App) {
    cx.set_global(Prefs {
        settings: Settings::default(),
        path: None,
        window: None,
        view: None,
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
/// The Agent settings, working where the Agent panel does and keeping the ACP registry and its agents in Red Pen's
/// caches beside it.
fn agent_settings_setup() -> AgentSettingsSetup {
    let caches = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Library/Caches/tech.phin.redpen");
    AgentSettingsSetup::new(
        caches.join("agent"),
        caches.join("acp"),
        |cx| current(cx).agent,
        |cx| current(cx).acp,
        |cx, agent| current(cx).chosen(agent),
    )
    .servers(|cx| current(cx).mcp.iter().map(McpServer::to_server).collect())
    .translated(|english| t!(english).into_owned())
}

/// Keeps the model and effort chosen for `agent` in the Agent panel.
pub fn set_chosen(agent: redpen_core::AgentKind, chosen: redpen_core::Chosen, cx: &mut App) {
    edit_quietly(cx, |settings| settings.set_chosen(agent, chosen));
}

/// Keeps the MCP servers of your own the agent is given beside Red Pen's, and redraws every window, so the Agent panel
/// hears of them.
pub fn set_servers(servers: Vec<McpServer>, cx: &mut App) {
    edit_quietly(cx, |settings| settings.mcp = servers);
    cx.refresh_windows();
}

/// Keeps which of your other apps the agent may use the tools of, and redraws every window, so the Agent panel hears
/// of it.
pub fn set_apps(apps: typecase_agent::discovery::Decisions, cx: &mut App) {
    edit_quietly(cx, |settings| settings.apps = apps);
    cx.refresh_windows();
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

/// Changes the repositories the lists are limited to, saves them, and redraws every window. The caller makes the
/// lists again.
fn change_limited(cx: &mut App, edit: impl FnOnce(&mut Vec<String>)) {
    edit_quietly(cx, |settings| edit(&mut settings.limited_to));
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

/// When guided tours include a flow or architecture diagram: always, when helpful, or never.
pub fn set_tour_diagrams(diagrams: TourDiagrams, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.tour_diagrams = diagrams);
}

/// Standing instructions appended to every guided tour prompt.
pub fn set_tour_instructions(instructions: String, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| {
        settings.tour_instructions = instructions;
    });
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

pub fn set_agent_floating(on: bool, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.agent_floating = on);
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

/// Keeps `searches` as every Saved Search, in order, as the sidebar has them after one's renamed, moved or removed.
pub fn set_searches(searches: Vec<redpen_core::SavedSearch>, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| settings.searches = searches);
    menus_again(cx);
}

/// The menus name each Saved Search, so they're built again when one changes.
fn menus_again(cx: &mut App) {
    cx.set_menus(crate::menus::menus(&current(cx)));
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

/// A section of Settings: a line in the sidebar, and the page beside it when it's chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    General,
    Accounts,
    PullRequests,
    Reviewing,
    Appearance,
    Agent,
    Apps,
}

impl Section {
    /// In the sidebar's order.
    pub const ALL: [Section; 7] = [
        Section::General,
        Section::Accounts,
        Section::PullRequests,
        Section::Reviewing,
        Section::Appearance,
        Section::Agent,
        Section::Apps,
    ];

    /// What `state.toml` remembers it by, which doesn't change with the language.
    fn key(self) -> &'static str {
        match self {
            Section::General => "general",
            Section::Accounts => "accounts",
            Section::PullRequests => "pull-requests",
            Section::Reviewing => "reviewing",
            Section::Appearance => "appearance",
            Section::Agent => "agent",
            Section::Apps => "apps",
        }
    }

    fn from_key(key: &str) -> Option<Section> {
        Section::ALL
            .into_iter()
            .find(|section| section.key() == key)
    }

    fn title(self) -> String {
        match self {
            Section::General => t!("General"),
            Section::Accounts => t!("Accounts"),
            Section::PullRequests => t!("Pull Requests"),
            Section::Reviewing => t!("Reviewing"),
            Section::Appearance => t!("Appearance"),
            Section::Agent => t!("Agent"),
            Section::Apps => t!("Apps"),
        }
        .into_owned()
    }

    fn icon(self) -> IconName {
        match self {
            Section::General => IconName::Settings,
            Section::Accounts => IconName::CircleUser,
            Section::PullRequests => IconName::Inbox,
            Section::Reviewing => IconName::Eye,
            Section::Appearance => IconName::Palette,
            Section::Agent => IconName::Bot,
            Section::Apps => IconName::LayoutDashboard,
        }
    }
}

/// The section a new Settings window opens on: the one asked for, or the one shown last.
fn opening_on(asked: Option<Section>, cx: &App) -> Option<Section> {
    asked.or_else(|| {
        restore::settings_section(cx)
            .as_deref()
            .and_then(Section::from_key)
    })
}

/// Opens the Settings window, or brings it forward if it's open.
pub fn open(cx: &mut App) {
    open_at(None, cx);
}

/// Opens Settings on `section`, as a button elsewhere sending you to one does, or with none, on the section shown
/// last.
pub fn open_at(section: Option<Section>, cx: &mut App) {
    let open = cx.try_global::<Prefs>().and_then(|prefs| prefs.window);
    if let Some(handle) = open
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        if let Some(section) = section
            && let Some(view) = cx
                .try_global::<Prefs>()
                .and_then(|prefs| prefs.view.as_ref()?.upgrade())
        {
            view.update(cx, |view, cx| view.show(section, cx));
        }
        return;
    }
    let bounds = Bounds::centered(None, size(px(820.), px(640.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(640.), px(420.))),
        is_minimizable: false,
        titlebar: Some(TitlebarOptions {
            title: Some(t!("%{app} Settings", app = "Red Pen").into_owned().into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.), px(17.))),
        }),
        show: !cfg!(feature = "screenshot"),
        focus: !cfg!(feature = "screenshot"),
        ..TitleBar::window_options()
    };
    let section = opening_on(section, cx);
    match gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| {
            let mut view = SettingsView::new(window, cx);
            if let Some(section) = section {
                view.show(section, cx);
            }
            view
        })
    }) {
        Ok((handle, view)) => {
            if cx.has_global::<Prefs>() {
                let prefs = cx.global_mut::<Prefs>();
                prefs.window = Some(handle);
                prefs.view = Some(view.downgrade());
            }
        }
        Err(error) => tracing::error!("the Settings window didn't open: {error}"),
    }
}

pub struct SettingsView {
    focus: FocusHandle,
    /// Typecase's sidebar and pane, drawing the sections from this view's state.
    frame: Entity<SettingsFrame>,
    /// The font notes' words are set in: the installed families, with the app's own choices first.
    note_font: Entity<FontPicker>,
    /// The section last drawn, so it's the one Settings opens on next time.
    shown: Option<Section>,
    /// Adding an Account: which Forge, its host, and the token.
    forge: usize,
    host: Entity<InputState>,
    token: Entity<InputState>,
    /// What became of the last thing tried, shown beside where it was tried: an Account added, or why it wasn't.
    said: Option<Said>,
    checking: bool,
    /// Following a repository, and through which Account.
    repo: Entity<InputState>,
    follow_through: usize,
    /// Recording the shortcut that brings Red Pen forward: what hears the keys, until a shortcut or Escape.
    recording: Option<Subscription>,
    /// Why the last keys typed while recording weren't kept.
    hotkey_said: Option<String>,
    /// A repository to exclude for good, as typed.
    exclude: Entity<InputState>,
    /// A repository, or an owner's, to limit the lists to, as typed.
    limit: Entity<InputState>,
    /// The folders your clones are in, as typed: commas between them.
    clones: Entity<InputState>,
    /// Extra standing instructions appended to every guided tour prompt.
    tour_instructions: Entity<TextareaState>,
    /// Each Account's organizations, as typed, by its id: made as the Account is first shown.
    orgs: std::collections::HashMap<i64, Entity<InputState>>,
    /// Whether Red Pen opens at login, and whether macOS wants that allowed first. Asking macOS is a call to a system
    /// service, too slow for every frame, so it's asked when the window opens or comes forward, and after a change.
    login: (bool, bool),
    /// Whether the `redpen` command and the agent skill are installed, read as `login` is.
    installed: (Installed, Installed),
    /// Installing one of them, which isn't done twice at once.
    installing: bool,
    /// The Agent section's settings, which are Typecase's.
    agent_settings: Entity<AgentSettings>,
    /// The agent and ACP agent it was last drawn with, so it hears when the panel's header changes them.
    agent_told: Option<(AgentKind, Option<AcpChoice>)>,
    _inputs: Vec<Subscription>,
}

/// What became of something tried in Settings, and the part of it where it was tried.
#[derive(Debug, Clone)]
struct Said {
    at: Tried,
    worked: bool,
    text: String,
}

/// The parts of Settings where something is tried that can go wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tried {
    Accounts,
    Following,
    Excluded,
    Limited,
    CommandLine,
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
            InputState::new(window, cx).placeholder(
                t!("owner/name, owner/* for all of an owner's, or an address").into_owned(),
            )
        });
        let limit = cx.new(|cx| {
            InputState::new(window, cx).placeholder(
                t!("owner/name, owner/* for all of an owner's, or an address").into_owned(),
            )
        });
        let clones = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(redpen_core::clones::USUAL.join(", "))
                .default_value(current(cx).clones.join(", "))
        });
        let tour_instructions = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 5)
                .placeholder(
                    t!("e.g. Call out SQL migrations, auth checks, and breaking API changes…")
                        .into_owned(),
                )
                .default_value(current(cx).tour_instructions.clone())
        });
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
            // Kept as it's left, or with Return.
            cx.subscribe_in(
                &clones,
                window,
                |_, state, event: &InputEvent, window, cx| {
                    if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        return;
                    }
                    let folders: Vec<String> = state
                        .read(cx)
                        .value()
                        .split(',')
                        .map(|folder| folder.trim().to_string())
                        .filter(|folder| !folder.is_empty())
                        .collect();
                    change(window, cx, |settings| settings.clones = folders);
                },
            ),
            cx.subscribe_in(
                &exclude,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.exclude(window, cx);
                    }
                },
            ),
            cx.subscribe_in(&limit, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.limit(window, cx);
                }
            }),
            cx.subscribe_in(
                &tour_instructions,
                window,
                |_, state, event: &InputEvent, window, cx| {
                    if !matches!(event, InputEvent::Blur | InputEvent::Change) {
                        return;
                    }
                    let text = state.read(cx).value().trim().to_string();
                    if text != current(cx).tour_instructions {
                        set_tour_instructions(text, window, cx);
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
            } else if this.recording.take().is_some() {
                // Keys typed in another window aren't meant for the shortcut.
                cx.notify();
            }
        }));
        let note_font = cx.new(|cx| {
            FontPicker::new(
                note_presets(cx),
                Some(picked(&current(cx).note_font)),
                window,
                cx,
            )
        });
        inputs.push(cx.subscribe_in(
            &note_font,
            window,
            |_, _, event: &FontPickerEvent, window, cx| {
                let FontPickerEvent::Chose(font) = event;
                let font = match font {
                    font_picker::Font::Preset(key) | font_picker::Font::Family(key) => {
                        NoteFont::from(key.to_string())
                    }
                };
                set_note_font(font, window, cx);
            },
        ));
        let agent_settings = cx.new(|cx| AgentSettings::new(agent_settings_setup(), window, cx));
        inputs.push(cx.subscribe_in(
            &agent_settings,
            window,
            |_, _, event: &AgentSettingsEvent, window, cx| match event {
                AgentSettingsEvent::ChoseAgent(agent) => set_agent(*agent, window, cx),
                AgentSettingsEvent::ChoseAcp(choice) => set_acp(choice.clone(), cx),
                AgentSettingsEvent::Chose { agent, chosen } => {
                    set_chosen(*agent, chosen.clone(), cx);
                }
                AgentSettingsEvent::ChoseServers(servers) => {
                    set_servers(servers.iter().map(McpServer::from_server).collect(), cx);
                }
                // Apps have a section of their own now, so the Agent section no longer lists them; kept for the
                // match to be whole.
                AgentSettingsEvent::ChoseApps(decisions) => set_apps(decisions.clone(), cx),
            },
        ));
        let sections = sections(&cx.weak_entity(), &agent_settings, cx);
        let frame = cx.new(|cx| SettingsFrame::new(sections, window, cx));
        Self {
            focus,
            frame,
            note_font,
            shown: None,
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
            recording: None,
            hotkey_said: None,
            orgs: std::collections::HashMap::new(),
            exclude,
            limit,
            clones,
            tour_instructions,
            agent_settings,
            agent_told: None,
            _inputs: inputs,
        }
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
                    Ok(said) => this.say(Tried::CommandLine, true, said, cx),
                    Err(error) => this.say(Tried::CommandLine, false, format!("{error:#}"), cx),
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
            .children(self.said_at(Tried::CommandLine, cx))
            .child(row(
                "install-cli",
                t!("Install the redpen Command").into_owned(),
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

    /// Open at login, and when macOS wants it allowed first, what to do about it.
    /// The shortcut that brings Red Pen forward, as the Mac draws it, and a click away from recording another.
    fn hotkey_field(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let recording = self.recording.is_some();
        let shortcut = current(cx).hotkey;
        let label = if recording {
            t!("Type the shortcut…").into_owned()
        } else {
            crate::welcome::hotkey_said(&shortcut)
        };
        // A width of its own in rems, as the field it replaced had, so a message under it wraps there rather than
        // pushing past the window's edge.
        v_flex()
            .w(rems(16.))
            .gap_1()
            .items_end()
            .child(
                Button::new("hotkey")
                    .outline()
                    .small()
                    .selected(recording)
                    .label(label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.recording.take().is_none() {
                            this.record_hotkey(window, cx);
                        }
                        cx.notify();
                    })),
            )
            .when_some(self.hotkey_said.clone(), |this, said| {
                this.child(
                    div()
                        .w_full()
                        .text_right()
                        .text_sm()
                        .text_color(muted)
                        .child(said),
                )
            })
    }

    /// Hears the next keys typed in this window as the shortcut, before any Command has them, so ⌘, is recorded
    /// rather than opening Settings again.
    fn record_hotkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let here = window.window_handle();
        self.hotkey_said = None;
        self.recording = Some(cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != here {
                return;
            }
            cx.stop_propagation();
            let keystroke = event.keystroke.clone();
            let _ = view.update(cx, |this, cx| this.typed_hotkey(&keystroke, window, cx));
        }));
        cx.notify();
    }

    /// Keeps `keystroke` as the shortcut if it's one, says why not if it isn't, and stops recording at Escape.
    fn typed_hotkey(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        // Modifiers are held on the way to the key itself.
        if keystroke.is_modifier_key() {
            return;
        }
        if keystroke.key == "escape" && keystroke.modifiers == Modifiers::default() {
            self.recording = None;
            self.hotkey_said = None;
            return cx.notify();
        }
        match menu_bar::hotkey_from(keystroke) {
            Some(shortcut) => {
                change(window, cx, |settings| settings.hotkey = shortcut);
                self.recording = None;
                self.hotkey_said = None;
            }
            None => {
                let held = &keystroke.modifiers;
                self.hotkey_said = Some(
                    if held.control || held.alt || held.platform {
                        t!("That key can’t end a shortcut. Try a letter, a number or Space.")
                    } else {
                        t!("Hold Control, Option or Command with a key.")
                    }
                    .into_owned(),
                );
            }
        }
        cx.notify();
    }

    fn login_field(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_1()
            .items_end()
            .child(
                Switch::new("login")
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
                                .text_color(muted)
                                .child(t!("macOS asks you to allow it first.").into_owned()),
                        )
                        .child(
                            Button::new("login-items")
                                .outline()
                                .small()
                                .label(t!("Open Login Items").into_owned())
                                .on_click(|_, _, _| login_item::open_system_settings()),
                        ),
                )
            })
    }

    fn say(&mut self, at: Tried, worked: bool, text: String, cx: &mut Context<Self>) {
        self.said = Some(Said { at, worked, text });
        cx.notify();
    }

    /// What became of the last thing tried at `at`, if that's where it was tried.
    fn said_at(&self, at: Tried, cx: &App) -> Option<impl IntoElement + use<>> {
        let said = self.said.as_ref().filter(|said| said.at == at)?;
        let theme = cx.theme();
        Some(
            div()
                .text_sm()
                .text_color(if said.worked {
                    theme.muted_foreground
                } else {
                    theme.danger
                })
                .child(said.text.clone()),
        )
    }

    /// Goes to `section`.
    pub fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        let title = section.title();
        self.frame.update(cx, |frame, cx| frame.show(&title, cx));
    }

    /// Notes that `section` is the one being drawn, which is the one chosen in the sidebar, to open on next time.
    fn seen(&mut self, section: Section, cx: &mut App) {
        if self.shown != Some(section) {
            self.shown = Some(section);
            restore::set_settings_section(section.key(), cx);
        }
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
                    Tried::Accounts,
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
            return self.say(
                Tried::Accounts,
                false,
                t!("Paste a token first.").into_owned(),
                cx,
            );
        }
        self.checking = true;
        self.say(
            Tried::Accounts,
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
                            Tried::Accounts,
                            true,
                            t!("Added %{login} on %{host}.", login = login, host = host)
                                .into_owned(),
                            cx,
                        );
                        queue::refresh(cx);
                    }
                    Err(error) => this.say(Tried::Accounts, false, format!("{error:#}"), cx),
                }
            });
        })
        .detach();
    }

    /// Adds the GitHub account `gh` is signed in to, using its token rather than one of Red Pen's own.
    fn use_gh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.say(Tried::Accounts, true, t!("Asking gh…").into_owned(), cx);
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
                        Tried::Accounts,
                        true,
                        t!("Added %{login} on github.com, through gh.", login = login).into_owned(),
                        cx,
                    );
                    queue::refresh(cx);
                }
                Err(error) => this.say(Tried::Accounts, false, format!("{error:#}"), cx),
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
                Tried::Following,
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
                Tried::Following,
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
        self.say(
            Tried::Following,
            true,
            t!("Following %{repo}.", repo = repo).into_owned(),
            cx,
        );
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
                this.say(Tried::Accounts, true, said, cx);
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
        let said = self.said_at(Tried::Accounts, cx);
        v_flex()
            .gap_3()
            .children(said)
            .child(v_flex().gap_3().children(accounts.iter().zip(inputs).map(|(account, orgs)| {
                let id = account.id;
                let login = account.login.clone();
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
                            .on_click(cx.listener(move |_, _, window, cx| {
                                let settings = cx.entity().downgrade();
                                crate::confirm::confirm(
                                    t!("Remove %{login}?", login = login).into_owned(),
                                    t!("Red Pen stops fetching its pull requests. The token stays with the Forge, where you can revoke it.").into_owned(),
                                    t!("Remove").into_owned(),
                                    true,
                                    window,
                                    cx,
                                    move |_, cx| {
                                        database::remove_account(id, cx);
                                        let _ = settings.update(cx, |this, cx| {
                                            this.orgs.remove(&id);
                                            queue::refresh(cx);
                                            cx.notify();
                                        });
                                    },
                                );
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
                h_flex()
                    .gap_2()
                    .items_center()
                    .child({
                        let view = cx.weak_entity();
                        Choice::new("forge", FORGES.map(|forge| forge.name()), Some(self.forge))
                            .on_choose(move |ix, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.forge = ix;
                                    cx.notify();
                                });
                            })
                    })
                    .child(div().w(rems(13.)).child(Input::new(&self.host)))
                    .child(div().flex_1().child(Input::new(&self.token)))
                    .child(
                        Button::new("add-account")
                            .outline()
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
        let Some(repo) = repos_to_match(&typed) else {
            return self.say(
                Tried::Excluded,
                false,
                t!("That isn't owner/name, owner/*, or an address.").into_owned(),
                cx,
            );
        };
        change_excluded(cx, |excluded| {
            redpen_core::exclude(excluded, &repo, None, jiff::Timestamp::now());
        });
        rebuild_lists(cx);
        self.exclude
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.say(
            Tried::Excluded,
            true,
            t!("Excluded %{repo}.", repo = repo).into_owned(),
            cx,
        );
    }

    /// Limits the lists to the repositories typed, beside any they're limited to already.
    fn limit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.limit.read(cx).value().trim().to_string();
        let Some(repos) = repos_to_match(&typed) else {
            return self.say(
                Tried::Limited,
                false,
                t!("That isn't owner/name, owner/*, or an address.").into_owned(),
                cx,
            );
        };
        change_limited(cx, |limited| {
            if !limited.iter().any(|kept| kept.eq_ignore_ascii_case(&repos)) {
                limited.push(repos.clone());
                limited.sort_by_key(|kept| kept.to_lowercase());
            }
        });
        rebuild_lists(cx);
        self.limit
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.say(
            Tried::Limited,
            true,
            t!("Showing %{repos}.", repos = repos).into_owned(),
            cx,
        );
    }

    fn limited_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let limited = current(cx).limited_to;
        v_flex()
            .gap_3()
            .children(self.said_at(Tried::Limited, cx))
            .when(limited.is_empty(), |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(t!("Every repository's pull requests are shown.").into_owned()),
                )
            })
            .child(v_flex().gap_1().children(limited.into_iter().map(|repos| {
                let id = SharedString::from(format!("unlimit-{repos}"));
                let gone = repos.clone();
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(repos))
                    .child(
                        Button::new(id)
                            .ghost()
                            .small()
                            .label(t!("Remove").into_owned())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                change_limited(cx, |limited| {
                                    limited.retain(|kept| !kept.eq_ignore_ascii_case(&gone));
                                });
                                rebuild_lists(cx);
                                cx.notify();
                            })),
                    )
            })))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.limit)))
                    .child(
                        Button::new("limit")
                            .outline()
                            .label(t!("Show Only These").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.limit(window, cx))),
                    ),
            )
            .into_any_element()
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
            .children(self.said_at(Tried::Excluded, cx))
            .child(
                v_flex()
                    .gap_1()
                    .children(excluded.into_iter().map(|excluded| {
                        let id = SharedString::from(format!("include-{}", excluded.repo));
                        let until = match excluded.until {
                            Some(until) => t!(
                                "until %{when}",
                                when = until
                                    .to_zoned(zone.clone())
                                    .strftime("%a %-d %b, %-H:%M")
                                    .to_string()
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
                                            excluded.retain(|kept| {
                                                !kept.repo.eq_ignore_ascii_case(&repo)
                                            });
                                        });
                                        rebuild_lists(cx);
                                        cx.notify();
                                    })),
                            )
                    })),
            )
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
            .children(self.said_at(Tried::Following, cx))
            .child(v_flex().gap_1().children(follows.into_iter().map(
                |(account, repo, through)| {
                    let id = SharedString::from(format!("unfollow-{account}-{repo}"));
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().child(repo.clone()))
                        .when(several, |row| {
                            row.child(div().text_sm().text_color(muted).child(through))
                        })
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
                },
            )))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.repo)))
                    // Which account follows it, when there's more than one: one on its host, for an address.
                    .when(several, |row| {
                        let view = cx.weak_entity();
                        row.child(
                            Choice::new(
                                "follow-through",
                                accounts
                                    .iter()
                                    .map(|account| format!("{} @ {}", account.login, account.host)),
                                Some(self.follow_through),
                            )
                            .on_choose(move |ix, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.follow_through = ix;
                                    cx.notify();
                                });
                            }),
                        )
                    })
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
/// Your own prompts, each with its key, after a word on Red Pen's; or, with none, how to add one.
fn prompts_section(
    own: &[redpen_core::prompts::OwnPrompt],
    muted: Hsla,
    mono: SharedString,
) -> AnyElement {
    let intro = div().text_sm().text_color(muted).child(
        t!(
            "Red Pen's prompts are under Pull Request › Ask the Agent, under Ask in a pull request's changes, \
             behind Space q, and in the Agent panel's / menu. Each is sent to the agent at once, in the pull \
             request's conversation."
        )
        .into_owned(),
    );
    let listed = if own.is_empty() {
        v_flex()
            .gap_1()
            .child(div().text_sm().text_color(muted).child(
                t!("Add prompts of your own to the settings file, and they're listed with Red Pen's:").into_owned(),
            ))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(muted.opacity(0.4))
                    .text_sm()
                    .font_family(mono)
                    .child(
                        "[[prompts]]\nname = \"Check the Migrations\"\ntext = \"Check this pull request's \
                         migrations for…\"\nabout = \"pull\"  # or \"queue\"",
                    ),
            )
            .into_any_element()
    } else {
        v_flex()
            .gap_1()
            .children(own.iter().enumerate().map(|(index, prompt)| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(rems(2.5))
                            .flex_none()
                            .text_sm()
                            .text_color(muted)
                            .when(index < 9, |this| this.child(format!("⌥⌘{}", index + 1))),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(prompt.name.clone())
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(muted)
                                    .truncate()
                                    .child(prompt.text.clone()),
                            ),
                    )
                    .child(
                        div().flex_none().text_sm().text_color(muted).child(
                            match prompt.about {
                                redpen_core::prompts::About::Pull => t!("A pull request"),
                                redpen_core::prompts::About::Queue => t!("All of them"),
                            }
                            .into_owned(),
                        ),
                    )
            }))
            .into_any_element()
    };
    v_flex()
        .gap_2()
        .child(intro)
        .child(listed)
        .into_any_element()
}

/// The specialists a review by several asks, as the settings file has them: each one, by which agent and model, and
/// how many at once; or what's wrong in the file, which stops a review starting until it's fixed. They're set in the
/// file, as prompts are, so the way to add or change one follows.
fn specialists_section(
    settings: &redpen_core::Settings,
    muted: Hsla,
    danger: Hsla,
    mono: SharedString,
) -> AnyElement {
    let intro = div().text_sm().text_color(muted).child(
        t!(
            "Review It with Specialists (/specialists in the Agent panel) asks several agents at once, each looking \
             for one kind of problem. One more then checks what they found and posts the notes."
        )
        .into_owned(),
    );
    let listed = match redpen_core::specialists::plan(settings) {
        Err(wrong) => v_flex()
            .gap_1()
            .text_sm()
            .text_color(danger)
            .child(
                t!("The specialists in the settings file need fixing before a review by them can start:")
                    .into_owned(),
            )
            .children(wrong.into_iter().map(|said| div().pl_3().child(format!("• {said}"))))
            .into_any_element(),
        Ok(plan) => v_flex()
            .gap_1()
            .children(plan.specialists.iter().map(|one| {
                let by = one.asked_by();
                h_flex()
                    .gap_3()
                    .items_center()
                    .when(!one.on, |row| row.opacity(0.55))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(one.name.clone())
                                    .when(one.own, |line| {
                                        line.child(
                                            div()
                                                .text_sm()
                                                .text_color(muted)
                                                .child(t!("from the settings file").into_owned()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(muted)
                                    .truncate()
                                    .child(one.looks_for.clone()),
                            ),
                    )
                    .child(div().flex_none().text_sm().text_color(muted).child(if one.on {
                        by
                    } else {
                        t!("Off").into_owned()
                    }))
            }))
            .child(
                div().pt_1().text_sm().text_color(muted).child(
                    t!(
                        "%{at_once} at a time, each given %{minutes} minutes and %{calls} tool calls.",
                        at_once = plan.at_once,
                        minutes = plan.timeout.as_secs() / 60,
                        calls = plan.max_tool_calls
                    )
                    .into_owned(),
                ),
            )
            .into_any_element(),
    };
    v_flex()
        .gap_2()
        .child(intro)
        .child(listed)
        .child(
            div().text_sm().text_color(muted).child(
                t!("Turn them off, change one's agent, model or instructions, or add your own, in the settings file:")
                    .into_owned(),
            ),
        )
        .child(
            div()
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(muted.opacity(0.4))
                .text_sm()
                .font_family(mono)
                .child(
                    "[specialists]\nat_once = 3\ntimeout_minutes = 30\nmax_tool_calls = 30\noff = [\"removed\"]\n\n\
                     [[specialist]]\nname = \"migrations\"\nlooks_for = \"Database migrations: …\"\nagent = \"pi\"\n\n\
                     [[specialist]]\nname = \"tests\"\nmodel = \"haiku\"",
                ),
        )
        .into_any_element()
}

/// Your Open With commands, each with a way to remove it, and the examples to add one from.
fn open_with_section(commands: &[OpenWith], muted: Hsla, mono: SharedString) -> AnyElement {
    let rows = commands.iter().enumerate().map(|(index, command)| {
        h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .w(rems(2.))
                    .text_sm()
                    .text_color(muted)
                    .when(index < 9, |this| this.child(format!("g {}", index + 1))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(command.label(index))
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .font_family(mono.clone())
                            .truncate()
                            .child(if command.command.is_empty() {
                                t!("No command yet").into_owned()
                            } else {
                                command.command.clone()
                            }),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("remove-open-with-{index}")))
                    .ghost()
                    .small()
                    .label(t!("Remove").into_owned())
                    .on_click(move |_, window, cx| remove_open_with(index, window, cx)),
            )
    });
    let add = Button::new("add-open-with")
        .outline()
        .small()
        .label(t!("Add an Example").into_owned())
        .dropdown_caret(true)
        .dropdown_menu(|mut menu: PopupMenu, _, _| {
            for example in redpen_core::open_with::examples() {
                let name = example.name.clone();
                menu = menu.item(
                    PopupMenuItem::new(name)
                        .on_click(move |_, window, cx| add_open_with(example.clone(), window, cx)),
                );
            }
            menu
        });
    v_flex()
        .gap_2()
        .when(commands.is_empty(), |this| {
            this.child(
                div().text_sm().text_color(muted).child(
                    t!("None yet. Add an example, then change it in the settings file to taste.")
                        .into_owned(),
                ),
            )
        })
        .children(rows)
        .child(h_flex().child(add))
        .into_any_element()
}

/// Adds `command` at the end of your Open With commands, under a name of its own if one has it already.
pub fn add_open_with(mut command: OpenWith, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| {
        let taken = |name: &str| settings.open_with.iter().any(|kept| kept.name == name);
        if taken(&command.name) {
            let base = command.name.clone();
            command.name = (2..)
                .map(|n| format!("{base} {n}"))
                .find(|name| !taken(name))
                .unwrap_or(base);
        }
        settings.open_with.push(command);
    });
    menus_again(cx);
}

/// Removes the Open With command at `index`; the ones after it move up a number.
pub fn remove_open_with(index: usize, window: &mut Window, cx: &mut App) {
    change(window, cx, |settings| {
        if index < settings.open_with.len() {
            settings.open_with.remove(index);
        }
    });
    menus_again(cx);
}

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

/// The choices for notes' font that aren't a family's name, each drawn in the face it stands for.
fn note_presets(cx: &App) -> Vec<Preset> {
    let theme = cx.theme();
    NoteFont::PRESETS
        .iter()
        .map(|font| {
            let (label, face) = match font {
                NoteFont::App => (t!("The app's font"), theme.font_family.clone()),
                NoteFont::Code => (t!("The code's font"), theme.mono_font_family.clone()),
                _ => (t!("A serif"), crate::changes::SERIF.into()),
            };
            Preset::new(font.key().to_string(), label.into_owned(), face)
        })
        .collect()
}

/// A note font as the picker shows it.
fn picked(font: &NoteFont) -> font_picker::Font {
    match font {
        NoteFont::Family(family) => font_picker::Font::Family(family.clone().into()),
        preset => font_picker::Font::Preset(preset.key().to_string().into()),
    }
}

/// Draws a setting from the view's state, for gpui-kit's items and fields, which hand over only the App. Drawing it
/// also notes its section as the one shown, since only the section chosen in the sidebar is drawn.
fn draw<E: IntoElement>(
    view: &WeakEntity<SettingsView>,
    section: Section,
    body: impl Fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>) -> E + 'static,
) -> impl Fn(&RenderOptions, &mut Window, &mut App) -> AnyElement + 'static {
    let view = view.clone();
    move |_, window, cx| {
        view.update(cx, |this, cx| {
            this.seen(section, cx);
            body(this, window, cx).into_any_element()
        })
        .unwrap_or_else(|_| div().into_any_element())
    }
}

/// Lets the section's reset button put a setting back: `differs` says whether it's been changed from the default,
/// and `reset` changes it back.
fn resets(
    field: SettingField<SharedString>,
    differs: fn(&Settings, &Settings) -> bool,
    reset: impl Fn(&mut Window, &mut App) + 'static,
) -> SettingField<SharedString> {
    field.on_reset(move |cx| differs(&current(cx), &Settings::default()), reset)
}

/// A setting with its name on the left and `field` on the right.
fn item(title: Cow<str>, field: SettingField<SharedString>) -> SettingItem {
    SettingItem::new(title.into_owned(), field)
}

/// Typecase's sections, one to each of Red Pen's, drawn from `view`.
fn sections(
    view: &WeakEntity<SettingsView>,
    agent: &Entity<AgentSettings>,
    cx: &App,
) -> Vec<typecase::settings::Section> {
    Section::ALL
        .into_iter()
        .map(|section| {
            typecase::settings::Section::page(section.title(), page(section, view, agent, cx))
                .icon(section.icon())
        })
        .collect()
}

fn page(
    section: Section,
    view: &WeakEntity<SettingsView>,
    agent: &Entity<AgentSettings>,
    cx: &App,
) -> SettingPage {
    let page = SettingPage::new(section.title());
    let s = section;
    match section {
        Section::General => {
            let sparkle = update::available();
            let file = cx
                .try_global::<Prefs>()
                .and_then(|prefs| prefs.path.clone());
            // As it's written in a terminal, from the home folder.
            let shown_file = file.as_ref().map(|path| {
                let home = std::env::var_os("HOME").map(PathBuf::from);
                match home.and_then(|home| path.strip_prefix(&home).ok().map(PathBuf::from)) {
                    Some(inside) => format!("~/{}", inside.display()),
                    None => path.display().to_string(),
                }
            });
            page.group(
                SettingGroup::new()
                    .title(t!("Startup").into_owned())
                    .item(
                        item(
                            t!("Open %{app} at login", app = "Red Pen"),
                            SettingField::render(draw(view, s, |this, _, cx| this.login_field(cx))),
                        )
                        .keywords(["launch", "start", "login items"]),
                    )
                    .item(
                        item(
                            t!("Shortcut to bring %{app} forward", app = "Red Pen"),
                            resets(
                                SettingField::render(draw(view, s, |this, _, cx| this.hotkey_field(cx))),
                                |now, default| now.hotkey != default.hotkey,
                                |window, cx| {
                                    let hotkey = Settings::default().hotkey;
                                    change(window, cx, |settings| settings.hotkey = hotkey);
                                },
                            ),
                        )
                        .description(
                            t!(
                                "From any app. Click it and type the keys, or Escape to leave it; it works from the \
                                 next time %{app} opens.",
                                app = "Red Pen"
                            )
                            .into_owned(),
                        )
                        .keywords(["hotkey", "keyboard", "global", "menu bar"]),
                    ),
            )
            .group(
                SettingGroup::new()
                    .title(t!("Updates").into_owned())
                    .item(
                        item(
                            t!("Check for updates automatically"),
                            SettingField::render(draw(view, s, move |_, _, _| {
                                Switch::new("automatic")
                                    .checked(update::automatic())
                                    .disabled(!sparkle)
                                    .on_click(|on, window, _| {
                                        update::set_automatic(*on);
                                        window.refresh();
                                    })
                            })),
                        )
                        .description(
                            if sparkle {
                                t!(
                                    "Once a day, %{app} looks for a newer release on apps.phin.tech.",
                                    app = "Red Pen"
                                )
                            } else {
                                t!("Updates come with the released app.")
                            }
                            .into_owned(),
                        )
                        .disabled(!sparkle),
                    )
                    .item(
                        item(
                            t!("Get beta versions"),
                            resets(
                                SettingField::render(draw(view, s, move |_, _, cx| {
                                    Switch::new("beta")
                                        .checked(current(cx).beta_updates)
                                        .disabled(!sparkle)
                                        .on_click(|on, window, cx| set_beta_updates(*on, window, cx))
                                })),
                                |now, default| now.beta_updates != default.beta_updates,
                                |window, cx| {
                                    set_beta_updates(Settings::default().beta_updates, window, cx);
                                },
                            ),
                        )
                        .description(t!("They come before a release.").into_owned())
                        .disabled(!sparkle),
                    )
                    .item(
                        item(
                            t!("Look for an update now"),
                            SettingField::render(draw(view, s, move |_, _, _| {
                                Button::new("check")
                                    .outline()
                                    .small()
                                    .label(t!("Check Now").into_owned())
                                    .disabled(!sparkle)
                                    .on_click(|_, _, _| {
                                        update::check();
                                    })
                            })),
                        )
                        .disabled(!sparkle),
                    ),
            )
            .group(
                SettingGroup::new().title(t!("Settings File").into_owned()).item(
                    item(
                        t!("The settings, as text"),
                        SettingField::render(draw(view, s, move |_, _, _| {
                            let file = file.clone();
                            Button::new("reveal-settings")
                                .outline()
                                .small()
                                .label(t!("Show in Finder").into_owned())
                                .disabled(file.is_none())
                                .on_click(move |_, _, cx| {
                                    if let Some(file) = &file {
                                        cx.reveal_path(file);
                                    }
                                })
                        })),
                    )
                    .description(match &shown_file {
                        Some(path) => t!("Everything here is kept in %{path}, as TOML.", path = path).into_owned(),
                        None => t!("These settings are kept nowhere this time.").into_owned(),
                    })
                    .keywords(["toml", "config", "file", "edit"]),
                ),
            )
        }
        Section::Accounts => page.group(
            SettingGroup::new().item(
                SettingItem::render(draw(view, s, |this, window, cx| {
                    this.accounts_section(window, cx)
                }))
                .keywords([
                    "account",
                    "token",
                    "sign in",
                    "github",
                    "forgejo",
                    "gitea",
                    "gh",
                    "organization",
                ]),
            ),
        ),
        Section::PullRequests => page
            .group(
                SettingGroup::new()
                    .title(t!("Following").into_owned())
                    .description(
                        t!("Open pull requests in these show under Following, even when they ask nothing of you.")
                            .into_owned(),
                    )
                    .item(
                        SettingItem::render(draw(view, s, |this, _, cx| this.following_section(cx)))
                            .keywords(["follow", "following", "repository", "watch"]),
                    ),
            )
            .group(
                SettingGroup::new()
                    .title(t!("Excluded Repositories").into_owned())
                    .description(
                        t!(
                            "Their pull requests aren't shown, from any account. owner/* excludes all of an owner's. \
                             x d, x w, x m and x x exclude the selected one's repository for a day, a week, a month \
                             or for good."
                        )
                        .into_owned(),
                    )
                    .item(
                        SettingItem::render(draw(view, s, |this, _, cx| this.excluded_section(cx)))
                            .keywords(["exclude", "excluded", "hide", "ignore", "mute", "repository"]),
                    ),
            )
            .group(
                SettingGroup::new()
                    .title(t!("Only These Repositories").into_owned())
                    .description(
                        t!(
                            "With any here, the lists show only their pull requests, from every account, as on a work \
                             Mac. owner/* is all of an owner's. Those you picked or follow are shown anyway."
                        )
                        .into_owned(),
                    )
                    .item(
                        SettingItem::render(draw(view, s, |this, _, cx| this.limited_section(cx))).keywords([
                            "only",
                            "limit",
                            "allow",
                            "allowlist",
                            "whitelist",
                            "organization",
                            "owner",
                            "repository",
                        ]),
                    ),
            )
            .group(
                SettingGroup::new().title(t!("Saved Searches").into_owned()).item(
                    SettingItem::render(draw(view, s, |_, _, cx| {
                        searches_section(&current(cx).searches, cx.theme().muted_foreground)
                    }))
                    .keywords(["saved search", "search", "filter", "query"]),
                ),
            )
            .group(
                SettingGroup::new().title(t!("Refreshing").into_owned()).item(
                    item(
                        t!("Refresh every"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                let minutes = current(cx).refresh_minutes;
                                let options =
                                    REFRESH_MINUTES.map(|minutes| t!("%{minutes} min", minutes = minutes).into_owned());
                                let chosen = REFRESH_MINUTES.iter().position(|every| *every == minutes);
                                Choice::new("refresh", options, chosen).on_choose(|ix, window, cx| {
                                    set_refresh_minutes(REFRESH_MINUTES[ix], window, cx);
                                })
                            })),
                            |now, default| now.refresh_minutes != default.refresh_minutes,
                            |window, cx| {
                                set_refresh_minutes(Settings::default().refresh_minutes, window, cx);
                            },
                        ),
                    )
                    .description(t!("How often each account is asked what's new.").into_owned())
                    .keywords(["refresh", "interval", "minutes", "poll"]),
                ),
            ),
        Section::Reviewing => page
            .group(
                SettingGroup::new()
                    .title(t!("Whole Files").into_owned())
                    .description(
                        t!(
                            "A pull request's changes show the whole of each file, to see more around a change, when a \
                             clone of yours under these folders has its head commit. Nothing is fetched. Commas between \
                             them; none for the usual places."
                        )
                        .into_owned(),
                    )
                    .item(
                        SettingItem::render(draw(view, s, |this, _, _| {
                            Input::new(&this.clones).small().h(rems(1.75))
                        }))
                        .keywords(["clone", "clones", "folders", "whole files", "context", "repository"]),
                    ),
            )
            .group(
                SettingGroup::new()
                    .title(t!("Open With").into_owned())
                    .description(
                        t!(
                            "Your own commands, run in a pull request's folder from Pull Request › Open With, the \
                             command palette or the agent. Add one from an example, then change it in the settings \
                             file."
                        )
                        .into_owned(),
                    )
                    .item(
                        SettingItem::render(draw(view, s, |_, _, cx| {
                            open_with_section(&current(cx).open_with, cx.theme().muted_foreground, cx.theme().mono_font_family.clone())
                        }))
                        .keywords(["open with", "herdr", "terminal", "editor", "command", "shell", "script"]),
                    ),
            )
            .group(
            SettingGroup::new()
                .title(t!("On a Diff").into_owned())
                .item(
                    item(
                        t!("Line under a note"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                let options = [t!("Wavy").into_owned(), t!("Straight").into_owned()];
                                let chosen = Some(usize::from(!current(cx).wavy_notes));
                                Choice::new("note-rule", options, chosen)
                                    .on_choose(|ix, window, cx| set_wavy_notes(ix == 0, window, cx))
                            })),
                            |now, default| now.wavy_notes != default.wavy_notes,
                            |window, cx| set_wavy_notes(Settings::default().wavy_notes, window, cx),
                        ),
                    )
                    .keywords(["wavy", "straight", "underline", "notes"]),
                )
                .item(
                    item(
                        t!("Notes, comments and tour stops"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                let chosen = current(cx).cards;
                                let options = Cards::ALL.map(|cards| match cards {
                                    Cards::Blocks => t!("Under their lines").into_owned(),
                                    Cards::Floating => t!("Floating beside them").into_owned(),
                                    Cards::FloatingWithRoom => t!("Floating where there's room").into_owned(),
                                });
                                Choice::new("cards", options, Cards::ALL.iter().position(|cards| *cards == chosen))
                                    .on_choose(|ix, window, cx| set_cards(Cards::ALL[ix], window, cx))
                            })),
                            |now, default| now.cards != default.cards,
                            |window, cx| set_cards(Settings::default().cards, window, cx),
                        ),
                    )
                    .description(
                        t!(
                            "Floating leaves the code where it is. Where there's no room beside the code, the card \
                             goes under its lines rather than cover any."
                        )
                        .into_owned(),
                    )
                    .keywords(["cards", "floating", "blocks", "comments", "tour", "house notes"]),
                ),
        )
        .group(
            SettingGroup::new()
                .title(t!("Guided Tours").into_owned())
                .item(
                    item(
                        t!("Tour diagrams"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                let chosen = current(cx).tour_diagrams;
                                let options = TourDiagrams::ALL.map(|mode| match mode {
                                    TourDiagrams::Always => t!("Always").into_owned(),
                                    TourDiagrams::WhenHelpful => t!("When helpful").into_owned(),
                                    TourDiagrams::Off => t!("Never").into_owned(),
                                });
                                Choice::new(
                                    "tour-diagrams",
                                    options,
                                    TourDiagrams::ALL.iter().position(|mode| *mode == chosen),
                                )
                                .on_choose(|ix, window, cx| {
                                    set_tour_diagrams(TourDiagrams::ALL[ix], window, cx)
                                })
                            })),
                            |now, default| now.tour_diagrams != default.tour_diagrams,
                            |window, cx| {
                                set_tour_diagrams(Settings::default().tour_diagrams, window, cx)
                            },
                        ),
                    )
                    .description(
                        t!(
                            "When the Agent includes a flow diagram in a guided tour. You can also generate one \
                             directly from a tour at any time."
                        )
                        .into_owned(),
                    )
                    .keywords(["tour", "diagram", "flow", "graph", "architecture"]),
                )
                .item(
                    item(
                        t!("Extra tour instructions"),
                        resets(
                            SettingField::render(draw(view, s, |this, _, _| {
                                div().w_full().child(Textarea::new(&this.tour_instructions))
                            })),
                            |now, default| now.tour_instructions != default.tour_instructions,
                            {
                                let view = view.clone();
                                move |window, cx| {
                                    set_tour_instructions(String::new(), window, cx);
                                    let _ = view.update(cx, |this, cx| {
                                        this.tour_instructions.update(cx, |state, cx| {
                                            state.set_value("", window, cx);
                                        });
                                    });
                                }
                            },
                        ),
                    )
                    .layout(Axis::Vertical)
                    .description(
                        t!(
                            "Added to every tour prompt, such as invariants or risks you always want checked. \
                             Leave blank for Red Pen's default."
                        )
                        .into_owned(),
                    )
                    .keywords([
                        "tour",
                        "prompt",
                        "instructions",
                        "custom",
                        "focus",
                        "review",
                    ]),
                ),
        )
        .group(
            SettingGroup::new()
                .title(t!("Note Text").into_owned())
                .description(
                    t!(
                        "The words of notes, replies, review comments and House notes. A note's heading and \
                         buttons keep the app's font, upright."
                    )
                    .into_owned(),
                )
                .item(
                    item(
                        t!("Italic"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                Switch::new("note-italic")
                                    .checked(current(cx).note_italic)
                                    .on_click(|on, window, cx| set_note_italic(*on, window, cx))
                            })),
                            |now, default| now.note_italic != default.note_italic,
                            |window, cx| set_note_italic(Settings::default().note_italic, window, cx),
                        ),
                    )
                    .keywords(["italic", "upright", "slant", "notes"]),
                )
                .item(
                    item(
                        t!("Font"),
                        resets(
                            SettingField::render(draw(view, s, |this, _, _| this.note_font.clone())),
                            |now, default| now.note_font != default.note_font,
                            {
                                let view = view.clone();
                                move |window, cx| {
                                    let font = Settings::default().note_font;
                                    set_note_font(font.clone(), window, cx);
                                    let _ = view.update(cx, |this, cx| {
                                        this.note_font.update(cx, |picker, cx| {
                                            picker.show(&picked(&font), window, cx);
                                        });
                                    });
                                }
                            },
                        ),
                    )
                    .keywords(["font", "family", "typeface", "serif", "monospace", "notes"]),
                )
                .item(
                    item(
                        t!("Size"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                let chosen = current(cx).note_size;
                                let options = NoteSize::ALL.map(|size| match size {
                                    NoteSize::Smaller => t!("Smaller").into_owned(),
                                    NoteSize::Same => t!("As the code").into_owned(),
                                    NoteSize::Larger => t!("Larger").into_owned(),
                                });
                                Choice::new("note-size", options, NoteSize::ALL.iter().position(|size| *size == chosen))
                                    .on_choose(|ix, window, cx| set_note_size(NoteSize::ALL[ix], window, cx))
                            })),
                            |now, default| now.note_size != default.note_size,
                            |window, cx| set_note_size(Settings::default().note_size, window, cx),
                        ),
                    )
                    .description(
                        t!("Applies to notes on the diff and the guided tour sidebar.").into_owned(),
                    )
                    .keywords(["size", "font size", "bigger", "smaller", "notes", "tour", "sidebar"]),
                )
                .item(
                    item(
                        t!("In the note's ink"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                Switch::new("note-in-ink")
                                    .checked(current(cx).note_in_ink)
                                    .on_click(|on, window, cx| set_note_in_ink(*on, window, cx))
                            })),
                            |now, default| now.note_in_ink != default.note_in_ink,
                            |window, cx| set_note_in_ink(Settings::default().note_in_ink, window, cx),
                        ),
                    )
                    .description(t!("Red for a Finding, and so on. Off, they're the text's colour.").into_owned())
                    .keywords(["colour", "color", "ink", "notes"]),
                )
                .item(
                    // A note set as chosen, to see the choices by.
                    SettingItem::render(draw(view, s, |_, _, cx| {
                        let ink = cx.theme().danger.opacity(0.75);
                        crate::changes::note_words(
                            v_flex()
                                .gap_1()
                                .py_1()
                                .child(crate::changes::rule(ink, false, current(cx).wavy_notes)),
                            ink,
                            true,
                            cx,
                        )
                        .child(
                            t!("This lease is never given back if the worker panics. Hold it in a guard?")
                                .into_owned(),
                        )
                    }))
                    .keywords(["italic", "upright", "font", "size", "colour", "color", "ink", "notes"]),
                ),
        ),
        Section::Appearance => page
            .group(
                SettingGroup::new().item(
                    // Typecase's: the appearance, and a theme for each mode, each shown in its own colours.
                    SettingItem::render(draw(view, s, |_, _, _| {
                        typecase::theme::ThemePicker::new("themes")
                    }))
                    .keywords(["theme", "appearance", "dark", "light", "mode", "colour", "color"]),
                ),
            )
            .group(
                SettingGroup::new().title(t!("Text Size").into_owned()).item(
                    item(
                        t!("Text size"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                // A scale saved by hand that isn't one of the steps shows as the nearest.
                                let scale = step_text_scale(current(cx).text_scale, 0);
                                Choice::new(
                                    "text-size",
                                    TEXT_SCALES.map(|scale| format!("{:.0}%", scale * 100.)),
                                    TEXT_SCALES.iter().position(|step| *step == scale),
                                )
                                .on_choose(|ix, window, cx| {
                                    change(window, cx, |settings| settings.text_scale = TEXT_SCALES[ix]);
                                })
                            })),
                            |now, default| now.text_scale != default.text_scale,
                            |window, cx| step_text(0, window, cx),
                        ),
                    )
                    .description(
                        t!("View › Bigger Text and Smaller Text change it too, with ⌘+ and ⌘−.").into_owned(),
                    )
                    .keywords(["font", "zoom", "bigger", "smaller", "scale"]),
                ),
            ),
        Section::Agent => page
            .group(
                AgentSettings::items(agent, cx)
                    .into_iter()
                    .fold(SettingGroup::new(), SettingGroup::item),
            )
            .group(
                SettingGroup::new().title(t!("Panel").into_owned()).item(
                    item(
                        t!("The Agent panel"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                let options = [
                                    t!("Beside the pull request").into_owned(),
                                    t!("Floating over it").into_owned(),
                                ];
                                let chosen = Some(usize::from(current(cx).agent_floating));
                                Choice::new("agent-place", options, chosen)
                                    .on_choose(|ix, window, cx| set_agent_floating(ix == 1, window, cx))
                            })),
                            |now, default| now.agent_floating != default.agent_floating,
                            |window, cx| set_agent_floating(Settings::default().agent_floating, window, cx),
                        ),
                    )
                    .description(
                        t!("Floating, it leaves the diff the window's width and covers its right side while it's open.")
                            .into_owned(),
                    )
                    .keywords(["agent", "panel", "float", "floating", "dock", "docked", "beside", "overlay"]),
                )
                .item(
                    item(
                        t!("Resolving conflicts"),
                        resets(
                            SettingField::render(draw(view, s, |_, _, cx| {
                                let options = [
                                    t!("On demand").into_owned(),
                                    t!("Propose per commit").into_owned(),
                                    t!("Manual only").into_owned(),
                                ];
                                let chosen = redpen_core::ConflictAgent::ALL
                                    .iter()
                                    .position(|mode| *mode == current(cx).conflict_agent);
                                Choice::new("conflict-agent", options, chosen).on_choose(
                                    |ix, window, cx| {
                                        change(window, cx, |settings| {
                                            settings.conflict_agent =
                                                redpen_core::ConflictAgent::ALL[ix];
                                        });
                                    },
                                )
                            })),
                            |now, default| now.conflict_agent != default.conflict_agent,
                            |window, cx| {
                                change(window, cx, |settings| {
                                    settings.conflict_agent =
                                        redpen_core::ConflictAgent::default();
                                });
                            },
                        ),
                    )
                    .description(
                        t!("Propose per commit asks the agent for suggestions as each conflicting commit opens; you still review and apply every change.")
                            .into_owned(),
                    )
                    .keywords([
                        "conflict",
                        "conflicts",
                        "merge",
                        "rebase",
                        "resolve",
                        "propose",
                        "commit",
                    ]),
                ),
            )
            .group(
                SettingGroup::new().title(t!("Prompts").into_owned()).item(
                    SettingItem::render(draw(view, s, |_, _, cx| {
                        prompts_section(
                            &current(cx).prompts,
                            cx.theme().muted_foreground,
                            cx.theme().mono_font_family.clone(),
                        )
                    }))
                    .keywords(["prompt", "prompts", "ask", "review", "summarize", "own"]),
                ),
            )
            .group(
                SettingGroup::new().title(t!("Specialists").into_owned()).item(
                    SettingItem::render(draw(view, s, |_, _, cx| {
                        specialists_section(
                            &current(cx),
                            cx.theme().muted_foreground,
                            cx.theme().danger,
                            cx.theme().mono_font_family.clone(),
                        )
                    }))
                    .keywords([
                        "specialist",
                        "specialists",
                        "review",
                        "agents",
                        "model",
                        "collector",
                    ]),
                ),
            )
            .group(
                SettingGroup::new().title(t!("Command Line").into_owned()).item(
                    SettingItem::render(draw(view, s, |this, _, cx| this.command_line_section(cx)))
                        .keywords(["command", "terminal", "cli", "skill", "install", "redpen"]),
                ),
            ),
        // Your other apps on this Mac, found as Red Pen started, each with a switch for whether the agent may use its
        // tools. A change is kept as the launch dialog's and the Agent panel's are, redrawing the panel.
        Section::Apps => page.group(
            AppsSettings::new(crate::apps::found, |cx| current(cx).apps, set_apps)
                .translated(|english| t!(english).into_owned())
                .group(cx)
                // Drawn by the view, as every page has something, so the section is remembered to open on.
                .item(
                    SettingItem::render(draw(view, s, |_, _, cx| {
                        div().text_sm().text_color(cx.theme().muted_foreground).child(
                            t!("Red Pen asks about each new one it finds as it starts, and at the top of the Agent panel.")
                                .into_owned(),
                        )
                    }))
                    .keywords(["apps", "ask", "launch", "agent"]),
                ),
        ),
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Chosen elsewhere too, from the Agent panel's header, which the Agent settings hear of here.
        let settings = current(cx);
        let agent = Some((settings.agent, settings.acp));
        if self.agent_told != agent {
            let told = self.agent_told.is_some();
            self.agent_told = agent;
            if told {
                self.agent_settings
                    .update(cx, |agent_settings, cx| agent_settings.agent_changed(cx));
            }
        }
        let (bg, fg, sidebar_bg, hairline) = {
            let theme = cx.theme();
            (
                theme.background,
                theme.foreground,
                theme.sidebar,
                typecase::shell::hairline(theme),
            )
        };
        let header = crate::view::drag_bar("settings-toolbar", window, cx)
            .pl(crate::view::traffic_light_pad(window))
            .pr_4()
            .bg(sidebar_bg)
            .border_b_1()
            .border_color(hairline)
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(t!("Settings").into_owned()),
            );
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Settings")
            .on_action(cx.listener(|_, action: &RunAction, window, cx| {
                commands::run(action.name, window, cx);
            }))
            .bg(bg)
            .text_color(fg)
            .child(header)
            .child(div().flex_1().min_h_0().child(self.frame.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::{Prefs, Section, SettingsView, current, opening_on, set_appearance};
    gpui_kit::actions!(settings_test, [Probe]);
    use crate::{database, queue, restore, theme};
    use gpui_kit::base::Root;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{AppContext as _, Context, Entity, Focusable as _, KeyBinding, px, size};
    use gpui_kit::{TestAppContext, VisualTestContext};
    use redpen_core::{Appearance, Settings};

    /// A Settings window over settings and an account kept nowhere, showing `section`.
    fn window(
        cx: &mut TestAppContext,
        section: Section,
    ) -> (Entity<SettingsView>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            super::in_memory(cx);
            restore::in_memory(cx);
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
            let settings = cx.new(|cx| {
                let mut view = SettingsView::new(window, cx);
                view.show(section, cx);
                view
            });
            *made.borrow_mut() = Some(settings.clone());
            Root::new(settings, window, cx)
        });
        cx.simulate_resize(size(px(820.), px(640.)));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let settings = made.borrow_mut().take().unwrap();
        (settings, cx)
    }

    #[gpui_kit::test]
    fn recording_the_shortcut_keeps_keys_that_would_otherwise_run_a_command(
        cx: &mut TestAppContext,
    ) {
        let (settings, cx) = window(cx, Section::General);
        let ran = std::rc::Rc::new(std::cell::Cell::new(0));
        cx.update(|window, cx| {
            cx.bind_keys([KeyBinding::new("cmd-,", Probe, None)]);
            let ran = ran.clone();
            cx.on_action(move |_: &Probe, _| ran.set(ran.get() + 1));
            // Keys reach bindings through what has focus, as the search box has in a real window.
            window.focus_next(cx);
        });
        cx.simulate_keystrokes("cmd-,");
        assert_eq!(ran.get(), 1, "⌘, runs its Command while not recording");

        cx.update(|window, cx| settings.update(cx, |view, cx| view.record_hotkey(window, cx)));
        cx.simulate_keystrokes("a");
        cx.update(|_, cx| {
            assert!(
                settings.read(cx).recording.is_some(),
                "a key with no modifier isn't kept"
            );
            let said = settings.read(cx).hotkey_said.clone().unwrap_or_default();
            assert!(
                said.starts_with("Hold"),
                "and it says to hold a modifier: {said}"
            );
        });
        cx.simulate_keystrokes("cmd-escape");
        cx.update(|_, cx| {
            let said = settings.read(cx).hotkey_said.clone().unwrap_or_default();
            assert!(
                said.starts_with("That key"),
                "a key that can't end one says so: {said}"
            );
        });
        cx.simulate_keystrokes("cmd-,");
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(current(cx).hotkey, "super+,");
            assert!(
                settings.read(cx).recording.is_none(),
                "one shortcut, then it stops"
            );
        });
        assert_eq!(ran.get(), 1, "recording kept ⌘, from its Command");
    }

    #[gpui_kit::test]
    fn escape_stops_recording_the_shortcut_and_leaves_it_as_it_was(cx: &mut TestAppContext) {
        let (settings, cx) = window(cx, Section::General);
        cx.update(|window, cx| settings.update(cx, |view, cx| view.record_hotkey(window, cx)));
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            assert!(settings.read(cx).recording.is_none());
            assert_eq!(current(cx).hotkey, Settings::default().hotkey);
        });
    }

    #[gpui_kit::test]
    fn settings_opens_again_on_the_section_shown_last(cx: &mut TestAppContext) {
        let (_, cx) = window(cx, Section::PullRequests);
        cx.update(|_, cx| {
            assert_eq!(
                restore::settings_section(cx).as_deref(),
                Some("pull-requests")
            );
            assert_eq!(opening_on(None, cx), Some(Section::PullRequests));
            assert_eq!(
                opening_on(Some(Section::Accounts), cx),
                Some(Section::Accounts),
                "a button sending you to a section wins"
            );
        });
    }

    #[gpui_kit::test]
    fn your_other_apps_have_a_section_of_their_own_after_the_agent(cx: &mut TestAppContext) {
        let (_, cx) = window(cx, Section::Apps);
        cx.update(|_, cx| {
            assert_eq!(restore::settings_section(cx).as_deref(), Some("apps"));
        });
        let after = Section::ALL
            .into_iter()
            .skip_while(|section| *section != Section::Agent)
            .nth(1);
        assert_eq!(after, Some(Section::Apps));
    }

    #[gpui_kit::test]
    fn an_account_can_be_kept_to_some_organizations(cx: &mut TestAppContext) {
        let (settings, cx) = window(cx, Section::Accounts);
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
                view: None,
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
