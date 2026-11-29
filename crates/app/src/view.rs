//! The window: the Review Queue and Your Pulls, a section at a time, driven from the keyboard.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme, InteractiveElementExt as _, Selectable as _, StyledExt as _, TitleBar, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::{Timestamp, Zoned};
use redpen_core::{
    Change, Checks, CommentKind, ExcludeFor, GROUPS, Group, IS, Item, Label, Lists, Narrow,
    Reviewer, SORTS, Section, SnoozeFor, Verdict, mark_said,
};
use rust_i18n::t;
use typecase::shell::{self, Footer};
use typecase::{
    Choice, DateEvent, DatePrompt, FilterBar, FilterBarEvent, Filters, SavedSearches,
    SavedSearchesEvent,
};

use crate::changes::{ChangesView, Layer, Replied, Wrote};
use crate::commands::{self, COMMANDS};
use crate::guides::{Guide, Setup};
use crate::palette::{self, Palette, Target};
use crate::queue::{Queue, Talk};
use crate::shortcuts::{CONTEXT, RunAction};
use crate::sidebar::{self, Place};
use crate::{leader, marks, queue, restore, searches, settings, specialists, theme, when};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use redpen_core::local::{self, Checkout};
use typecase::agent::{AgentEvent, AgentPanel};
use typecase::leader::{Leader, Placement, Press, which_key_for};
use typecase::palette::{Command as PaletteCommand, PaletteEvent};
use typecase::tour::{Tour, TourEvent, TourTargetExt as _};

/// Opens a window on the app; with `remembered`, where the last one was when the app quit.
pub fn open(remembered: bool, cx: &mut App) -> Option<AnyWindowHandle> {
    open_with(remembered, cx, move |window, cx| {
        let mut view = MainView::new(window, cx);
        // The window the app opens with has the tabs back; another window starts with none, and keeps none, so it
        // can't write over them.
        if remembered && !cfg!(feature = "screenshot") {
            view.keeps_tabs = true;
            view.reopen_tabs(window, cx);
        }
        // If cached pull requests are already loaded and no remembered tab is taking over, select the first right away.
        view.open_first(cx);
        view
    })
}

/// Shows the pull request `text` names in a main window on your own pull requests, opening one if there's none, and
/// brings it to the front.
pub fn open_pull(text: &str, cx: &mut App) {
    let main = |handle: AnyWindowHandle, cx: &mut App| {
        handle
            .update(cx, |root, _, cx| {
                let main = root
                    .downcast::<gpui_kit::base::Root>()
                    .ok()?
                    .read(cx)
                    .view()
                    .clone();
                let main = main.downcast::<MainView>().ok()?;
                (!main.read(cx).examples(cx)).then_some(main)
            })
            .ok()
            .flatten()
    };
    let front = cx.active_window().into_iter().chain(cx.windows());
    let found = front
        .filter_map(|handle| Some((handle, main(handle, cx)?)))
        .next()
        .or_else(|| {
            let handle = open(true, cx)?;
            Some((handle, main(handle, cx)?))
        });
    let Some((handle, view)) = found else {
        return;
    };
    let _ = handle.update(cx, |_, window, cx| {
        view.update(cx, |view, cx| view.show_pull(text, window, cx));
        window.activate_window();
    });
}

/// Opens a window on made-up pull requests, to try the keys on without touching yours.
pub fn open_examples(cx: &mut App) -> Option<AnyWindowHandle> {
    let queue = queue::examples(cx)?;
    open_with(false, cx, move |window, cx| {
        MainView::over(Some(queue), window, cx)
    })
}

/// Opens the made-up pull requests with `guide`'s tour over them, which starts as soon as the window is drawn.
pub fn open_guide(guide: Guide, cx: &mut App) -> Option<AnyWindowHandle> {
    let queue = queue::examples(cx)?;
    open_with(false, cx, move |window, cx| {
        let mut view = MainView::over(Some(queue), window, cx);
        view.begin_tour(guide, window, cx);
        view
    })
}

/// Opens a window on the view `build` makes.
pub fn open_with(
    remembered: bool,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<MainView>) -> MainView,
) -> Option<AnyWindowHandle> {
    // `REDPEN_WIDTH` narrows a capture, for checking a layout at a width of its own.
    let width = std::env::var("REDPEN_WIDTH")
        .ok()
        .filter(|_| cfg!(feature = "screenshot"))
        .and_then(|width| width.parse().ok())
        // Wide enough for the queue, the pull request and the Agent panel side by side.
        .unwrap_or(1280.);
    let centered = WindowBounds::Windowed(Bounds::centered(None, size(px(width), px(800.)), cx));
    let restored = remembered && !cfg!(feature = "screenshot");
    let bounds = restored.then(|| restore::bounds(cx)).flatten();
    let options = WindowOptions {
        window_bounds: Some(bounds.unwrap_or(centered)),
        window_min_size: Some(size(px(480.), px(320.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Red Pen".into()),
            appears_transparent: true,
            // Vertically centered inside the 48px unified split-view column toolbar.
            traffic_light_position: Some(point(px(16.), px(17.))),
        }),
        // Captures run hidden, so they never take over the screen.
        show: !cfg!(feature = "screenshot"),
        focus: !cfg!(feature = "screenshot"),
        ..TitleBar::window_options()
    };
    match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| build(window, cx))) {
        Ok((handle, _view)) => Some(handle),
        Err(error) => {
            tracing::error!("no window: {error}");
            None
        }
    }
}

/// The line height of Markdown that's read at length, as a multiple of its size: descriptions and the agent's
/// answers. The theme's own is about 1.6, which packs a long description tightly.
pub const READING_LINE: f32 = 1.75;

/// The queue's column's width beside the pull request, in rems, until it's dragged, and how far it can be dragged.
const QUEUE_WIDTH: f32 = 320. / 13.;
const QUEUE_LEAST: f32 = 240. / 13.;
const QUEUE_MOST: f32 = 560. / 13.;

/// The least the middle column keeps for the changes, in rems. A window narrower than the queue, this and the Agent
/// panel puts the queue away while the changes are open, as they once covered it, so the diff isn't squeezed.
const CHANGES_LEAST: f32 = 560. / 13.;

/// The Agent panel's own width, in rems, as Typecase draws it until it's dragged.
const AGENT_WIDTH: f32 = 26.;

/// The sidebar's width, in rems, and the narrowest window it shows in: below that, the lists need the room more.
const SIDEBAR_WIDTH: f32 = 13.5;
const SIDEBAR_LEAST: f32 = 1000. / 13.;

/// Height of the unified column-aligned top toolbar across Sidebar, Queue, and Detail.
const TOOLBAR_HEIGHT: Pixels = px(48.);

/// Left inset reserved for macOS traffic-light buttons on whichever column sits at the leading edge.
pub(crate) fn traffic_light_pad(window: &Window) -> Pixels {
    if cfg!(target_os = "macos") && !window.is_fullscreen() {
        px(82.)
    } else {
        px(12.)
    }
}

/// Tracks mouse-down state for dragging the window from any column's unified top toolbar.
struct DragChrome {
    should_move: bool,
}

impl Render for DragChrome {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Builds a 48px draggable window-chrome bar for the top of a split-view column, supporting native
/// macOS window drag and titlebar double-click zoom without swallowing clicks on interactive children.
pub(crate) fn drag_bar(id: &'static str, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let state = window.use_state(cx, |_, _| DragChrome { should_move: false });
    h_flex()
        .id(id)
        .flex_none()
        .h(TOOLBAR_HEIGHT)
        .w_full()
        .items_center()
        .window_control_area(WindowControlArea::Drag)
        .when(cfg!(target_os = "macos"), |bar| {
            bar.on_double_click(|_, window, _| window.titlebar_double_click())
        })
        .on_mouse_down_out(window.listener_for(&state, |state, _, _, _| {
            state.should_move = false;
        }))
        .on_mouse_down(
            MouseButton::Left,
            window.listener_for(&state, |state, _, _, _| {
                state.should_move = true;
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            window.listener_for(&state, |state, _, _, _| {
                state.should_move = false;
            }),
        )
        .on_mouse_move(window.listener_for(&state, |state, _, window, _| {
            if state.should_move {
                state.should_move = false;
                window.start_window_move();
            }
        }))
}

/// How the selection came to move, which says whether it takes Local Changes' place in the middle column.
#[derive(Clone, Copy)]
enum Follow {
    /// A click on a row, which means to look at that one.
    Clicked,
    /// A key or a Command, which leaves Local Changes where they are.
    Moved,
}

/// What dragging the edge between the queue and the pull request carries, drawn as nothing.
#[derive(Clone)]
struct ResizeQueue;

impl Render for ResizeQueue {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// A pull request, or Local Changes, open in the strip over the middle column, with its own place in it: the
/// description or the changes, and whether the Agent panel shows beside it.
struct Tab {
    /// `Pull::key`, or the Local Changes' key.
    key: String,
    /// Kept open until it's closed. The one tab that isn't follows the queue's selection, so moving through the queue
    /// doesn't leave a tab behind on every pull request passed over; opening its changes, writing a note or asking the
    /// agent about it keeps it.
    kept: bool,
    /// The pull request as it was last listed, so a tab whose pull request has left the lists still shows it.
    item: Option<Item>,
    /// The Local Changes' folder, to open them again at the next launch.
    folder: Option<std::path::PathBuf>,
    /// Its changes were open when the app quit, and open again once its pull request is listed.
    reopen_changes: bool,
    /// Its own state while another tab shows; the tab showing has its in the view's own fields.
    parked: Parked,
}

/// What a tab keeps of its own while another shows.
struct Parked {
    changes: Option<Entity<ChangesView>>,
    replies: Vec<Subscription>,
    scroll: ScrollHandle,
    show_agent: bool,
    checks: bool,
}

impl Parked {
    /// A tab's state as it opens: its description, from the top, with the Agent panel as the window had it.
    fn fresh(show_agent: bool) -> Self {
        Parked {
            changes: None,
            replies: vec![],
            scroll: ScrollHandle::new(),
            show_agent,
            checks: false,
        }
    }
}

/// What the middle column shows of a pull request, as the switcher over it says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Showing {
    Description,
    Changes,
    Checks,
}

impl Showing {
    const ALL: [Showing; 3] = [Showing::Description, Showing::Changes, Showing::Checks];

    fn label(self) -> String {
        match self {
            Showing::Description => t!("Description"),
            Showing::Changes => t!("Changes"),
            Showing::Checks => t!("Checks"),
        }
        .into_owned()
    }
}

/// Where a moved selection took the tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Followed {
    /// The selection didn't move to another pull request.
    Stayed,
    /// To a kept tab already open on it.
    Kept,
    /// To the tab that follows the selection.
    Unkept,
}

pub struct MainView {
    focus: FocusHandle,
    /// The open pull requests and Local Changes, in the strip over the middle column, in order.
    tabs: Vec<Tab>,
    /// The tab showing, whose state is in the fields below rather than parked.
    active: Option<usize>,
    /// The selection the tabs last followed, so a selection moved since is seen.
    synced: Option<String>,
    /// Where the strip of tabs is scrolled to, when there are more than fit.
    tab_scroll: ScrollHandle,
    /// The tab that was showing when the app quit, to show once it's back.
    reopening: Option<redpen_core::OpenTab>,
    /// The pull request a key in the palette acts on, while its Command runs, over the tab showing.
    palette_target: Option<String>,
    /// This window's kept tabs are the ones remembered for the next launch: the window the app opened with.
    keeps_tabs: bool,
    /// The selected pull request, by `Pull::key`, so it stays selected when a refresh reorders the lists.
    selected: Option<String>,
    scroll: ScrollHandle,
    /// Whether the preview pane shows beside the lists, with the selected pull request in it.
    pub preview: bool,
    /// Keys move through the preview, not the lists: after Tab, or with the full sheet open.
    pub in_preview: bool,
    /// The selected pull request as a sheet over the whole window.
    pub full: bool,
    /// The pull request being read in the preview, noted as seen when you move on from it, so what's changed on it
    /// shows while you're reading.
    looking: Option<String>,
    /// The selected pull request has been looked at on purpose (clicked, Return, Tab, the sheet, its changes or a scroll
    /// of its description), so it's noted as seen once you move on. Passing over it with `j` and `k` isn't reading it,
    /// though the middle column shows it, so what's new on it stays marked.
    engaged: bool,
    /// Whether the first row has been selected for you, once, as the queue first filled, so the middle column opens
    /// ready to read instead of empty.
    opened_first: bool,
    /// Bots' comments shown in the conversation, not folded away.
    show_bots: bool,
    /// The leader menu behind `,`, and where its keys have got to.
    leader: Leader,
    /// The date prompt, over the lists, while it asks when a Snooze or an exclusion ends.
    date_prompt: Option<(Entity<DatePrompt>, Subscription)>,
    /// A word on what the last Command did, in the footer, such as a command copied.
    said: Option<String>,
    /// Whether `said` is a failure, so its Toast shows as an error.
    said_error: bool,
    /// What of `said` has gone by in a Toast, so a message is shown once and still there for tests to read.
    toasted: Option<String>,
    preview_scroll: ScrollHandle,
    filter: Entity<FilterBar>,
    /// The Saved Searches in the sidebar, Typecase's list over the ones in the settings.
    saved: Entity<SavedSearches>,
    _saved: Subscription,
    /// What the filter bar narrows the lists to.
    narrow: Narrow,
    _filter: Subscription,
    _appearance: Subscription,
    _bounds: Option<Subscription>,
    _queue: Option<Subscription>,
    /// The pull requests this window shows: yours, the one queue every window shares, or the examples'.
    queue: Option<Entity<Queue>>,
    /// The Agent panel, once it's been opened, and whether it shows.
    agent: Option<(Entity<AgentPanel>, Subscription)>,
    /// The agent and ACP command the panel was last told of, so it hears when Settings or its header changes them.
    agent_told: Option<(redpen_core::AgentKind, Option<redpen_core::AcpChoice>)>,
    /// Your own MCP servers the panel was last told of, so its agents are started again with them when they change.
    servers_told: Option<(
        Vec<redpen_core::McpServer>,
        typecase_agent::discovery::Decisions,
    )>,
    show_agent: bool,
    /// The floating Agent panel is sliding out, so it's drawn until it says it's gone.
    agent_leaving: bool,
    /// The showing tab has its pull request's checks in the middle column, in place of its description. The changes
    /// open take their place, so this says nothing while they are.
    checks: bool,
    /// The queue's column's width beside the pull request, in rems.
    queue_width: f32,
    /// The selected pull request's changes, over the lists, while they're open.
    changes: Option<Entity<ChangesView>>,
    /// Hears the changes: replies to the agent's notes, to pass them to it, and anything written, which keeps the tab.
    _replies: Vec<Subscription>,
    /// Changes show the two sides apart, rather than in one column.
    split: bool,
    /// The tour, while there's one to draw: it's made for the window opened by `open_tour`.
    tour: Option<(Entity<Tour>, Subscription)>,
}

impl MainView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let queue = queue::get(cx);
        MainView::over(queue, window, cx)
    }

    /// A view of `queue`'s pull requests.
    pub fn over(queue: Option<Entity<Queue>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        theme::pick_mode(window, cx);
        let appearance =
            cx.observe_window_appearance(window, |_, window, cx| theme::pick_mode(window, cx));
        let examples = queue
            .as_ref()
            .is_some_and(|queue| queue.read(cx).is_examples());
        // Where the examples were is nothing to put your own window back at.
        let bounds = (!examples).then(|| {
            cx.observe_window_bounds(window, |_, window, cx| restore::remember(window, cx))
        });
        let observed = queue.as_ref().map(|queue| {
            cx.observe(queue, |this: &mut MainView, _, cx| {
                this.open_first(cx);
                this.fill_changes(cx);
                this.want_talk(cx);
                this.follow_reading(cx);
                cx.notify();
            })
        });
        let choices = queue.clone();
        let filter = cx.new(|cx| {
            FilterBar::new(
                redpen_core::filter_kinds(),
                move |key, cx| filter_choices(choices.as_ref(), key, cx),
                t!("Filter pull requests…").into_owned(),
                window,
                cx,
            )
        });
        let filter_events = cx.subscribe_in(&filter, window, |this, _, event, window, cx| {
            match event {
                FilterBarEvent::Changed(filters) => {
                    this.narrow = Narrow::from_filters(filters);
                    this.selected = None;
                    this.saved
                        .update(cx, |saved, cx| saved.show_filters(filters, cx));
                }
                FilterBarEvent::Dismissed => this.focus.focus(window, cx),
            }
            cx.notify();
        });
        let kept = sidebar::to_typecase(&settings::current(cx).searches);
        let saved = cx.new(|_| SavedSearches::new(kept, redpen_core::filter_kinds()));
        let saved_events = cx.subscribe_in(&saved, window, |this, _, event, window, cx| {
            match event {
                SavedSearchesEvent::Chosen(filters) => {
                    this.show_filters(filters.clone(), window, cx)
                }
                SavedSearchesEvent::Changed(searches) => {
                    settings::set_searches(sidebar::from_typecase(searches), window, cx);
                }
            }
            cx.notify();
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            filter,
            saved,
            _saved: saved_events,
            narrow: Narrow::default(),
            _filter: filter_events,
            focus,
            tabs: vec![],
            active: None,
            synced: None,
            keeps_tabs: false,
            palette_target: None,
            reopening: None,
            tab_scroll: ScrollHandle::new(),
            selected: None,
            scroll: ScrollHandle::new(),
            // The selected pull request shows beside the queue from the start: the window is three columns, the queue,
            // what's selected, and the Agent panel.
            preview: true,
            in_preview: false,
            engaged: false,
            opened_first: false,
            full: false,
            looking: None,
            show_bots: false,
            leader: Leader::new(leader::tree()),
            date_prompt: None,
            said: None,
            said_error: false,
            toasted: None,
            preview_scroll: ScrollHandle::new(),
            _appearance: appearance,
            _bounds: bounds,
            _queue: observed,
            queue,
            agent: None,
            agent_told: None,
            servers_told: None,
            show_agent: false,
            agent_leaving: false,
            checks: false,
            queue_width: restore::queue_width(cx).unwrap_or(QUEUE_WIDTH),
            changes: None,
            _replies: vec![],
            split: false,
            tour: None,
        }
    }

    /// Starts `guide`'s tour of this window, once it's drawn, so the places the steps point at are there to find.
    fn begin_tour(&mut self, guide: Guide, window: &mut Window, cx: &mut Context<Self>) {
        let (steps, setups): (Vec<_>, Vec<_>) = guide.steps().into_iter().unzip();
        let tour = cx.new(|cx| Tour::new(steps, cx));
        let heard = cx.subscribe_in(
            &tour,
            window,
            move |this: &mut MainView, _, event: &TourEvent, window, cx| match event {
                TourEvent::Shown(at) => {
                    for setup in setups.get(*at).into_iter().flatten() {
                        this.set_up(*setup, window, cx);
                    }
                    cx.notify();
                }
                // The tour held the keys while it ran; the lists have them back.
                TourEvent::Done | TourEvent::Skipped(_) => {
                    this.tour = None;
                    // Some steps put the middle column away to point at the queue; it's back once they're done.
                    this.preview = true;
                    if guide.opens_changes() {
                        this.changes = None;
                    }
                    this.focus.focus(window, cx);
                    cx.notify();
                }
            },
        );
        self.tour = Some((tour.clone(), heard));
        cx.defer_in(window, move |_, window, cx| {
            tour.update(cx, |tour, cx| tour.start(window, cx));
        });
    }

    /// Does what a tour's step needs of the window.
    fn set_up(&mut self, setup: Setup, window: &mut Window, cx: &mut Context<Self>) {
        match setup {
            Setup::Select => {
                if self.selected.is_none() {
                    self.select(0, cx);
                }
            }
            Setup::Preview(on) => {
                self.preview = on;
                self.in_preview &= on;
                if on && self.selected.is_none() {
                    self.select(0, cx);
                }
            }
            // The tour keeps the keys while it runs, so these don't move them.
            Setup::Changes(false) => {
                self.changes = None;
            }
            Setup::Changes(true) => {
                if self.selected.is_none() {
                    self.select(0, cx);
                }
                if self.changes.is_none() {
                    self.show_changes(false, window, cx);
                }
            }
        }
    }

    /// Shows or hides the Agent panel, and tells the changes, whose Agent button says which.
    /// Whether the Agent panel floats over the pull request, as the settings say.
    fn agent_floats(&self, cx: &App) -> bool {
        settings::current(cx).agent_floating
    }

    fn set_show_agent(&mut self, shown: bool, cx: &mut Context<Self>) {
        // Floating, it slides in and out, and is drawn going out until it says it's gone.
        if shown != self.show_agent
            && settings::current(cx).agent_floating
            && let Some((panel, _)) = &self.agent
        {
            self.agent_leaving = !shown;
            panel.update(cx, |panel, cx| {
                if shown {
                    panel.slide_in(cx);
                } else {
                    panel.slide_out(cx);
                }
            });
        }
        self.show_agent = shown;
        if let Some(changes) = &self.changes {
            changes.update(cx, |changes, cx| changes.agent_changed(shown, cx));
        }
    }

    /// Shows the Agent panel, with its input focused, or hides it and goes back to the lists.
    fn toggle_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The examples are made up, and the agent would read your real pull requests, so they don't mix.
        if self.examples(cx) {
            self.said =
                Some(t!("The agent talks about your own pull requests, not these.").into_owned());
            cx.notify();
            return;
        }
        if self.show_agent {
            self.set_show_agent(false, cx);
            self.focus.focus(window, cx);
            cx.notify();
            return;
        }
        let Some(panel) = self.agent_panel(window, cx) else {
            return;
        };
        self.set_show_agent(true, cx);
        panel.read(cx).input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// The Agent panel, made the first time it's wanted. None, and says why, if there's nowhere for an agent to work.
    fn agent_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<AgentPanel>> {
        if let Some((panel, _)) = &self.agent {
            return Some(panel.clone());
        }
        let Some(setup) = crate::agent::setup(cx) else {
            self.said = Some(t!("There's no home folder for the agent to work in.").into_owned());
            cx.notify();
            return None;
        };
        let panel = cx.new(|cx| {
            let mut panel = AgentPanel::new(setup, window, cx);
            panel.offer_agents(true, cx);
            panel
        });
        let heard = cx.subscribe_in(
            &panel,
            window,
            |this: &mut MainView, _, event: &AgentEvent, window, cx| match event {
                // A link the agent wrote to a note shows it in the diff.
                AgentEvent::Link(url) => match redpen_core::notes::linked(url) {
                    Some(id) => this.reveal_note(id, window, cx),
                    // Or to lines of a pull request's diff.
                    None => match redpen_core::notes::lines_linked(url) {
                        Some(link) => this.reveal_lines(&link, window, cx),
                        None => tracing::info!("no such link from the agent: {url}"),
                    },
                },
                AgentEvent::Resized(width) => restore::set_agent_width(*width, cx),
                // Floating, it's drawn sliding out until it's gone.
                AgentEvent::SlidOut => {
                    this.agent_leaving = false;
                    cx.notify();
                }
                // Chosen in the panel's header, kept as Settings keeps it.
                AgentEvent::ChoseAgent(agent) => settings::set_agent(*agent, window, cx),
                AgentEvent::Chose { agent, chosen } => {
                    settings::set_chosen(*agent, chosen.clone(), cx);
                }
                // One of the prompts, chosen from the panel's `/` menu, sent as the Ask menu sends it.
                AgentEvent::Slash(name) => {
                    // `/specialists` and `/stop-specialists` first, as a prompt of yours by either name would only
                    // be one agent's answer where several were asked for.
                    if let Some(command) = specialists::slash_command(name).or_else(|| {
                        crate::conflicts::SLASH
                            .iter()
                            .find(|(slash, _, _)| *slash == name)
                            .map(|(_, command, _)| *command)
                    }) {
                        this.run(command, window, cx);
                        return;
                    }
                    let own = settings::current(cx).prompts;
                    if let Some(prompt) = redpen_core::prompts::by_slash(name, &own) {
                        this.ask_prompt(prompt.command, window, cx);
                    }
                }
                AgentEvent::Found { id, answer } => crate::apps::answer(id, *answer, cx),
                // Finished while another pull request was showing, so the window says which, until the next thing.
                AgentEvent::Answered(topic) => {
                    this.said = Some(match topic {
                        Some(topic) => {
                            t!("The agent answered about %{topic}.", topic = topic).into_owned()
                        }
                        None => t!("The agent answered about all your pull requests.").into_owned(),
                    });
                    cx.notify();
                }
            },
        );
        self.agent = Some((panel.clone(), heard));
        Some(panel)
    }

    /// Opens the Agent panel with a message begun with `asking`, about what's selected in the changes, for you to
    /// finish; with nothing to ask about, just the panel.
    fn ask_agent(&mut self, asking: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.examples(cx) {
            return self.toggle_agent(window, cx);
        }
        let Some(panel) = self.agent_panel(window, cx) else {
            return;
        };
        self.set_show_agent(true, cx);
        match asking {
            Some(text) => {
                panel.update(cx, |panel, cx| panel.draft(&text, window, cx));
            }
            None => panel.read(cx).input.focus_handle(cx).focus(window, cx),
        }
        cx.notify();
    }

    /// Sends the prompt the Command `name` names: about the pull request you're looking at, in its conversation, or
    /// about them all, in the conversation about them all. The panel shows, to see it answer.
    fn ask_prompt(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = redpen_core::prompts::find(name, &settings::current(cx).prompts) else {
            return;
        };
        if self.examples(cx) {
            self.said =
                Some(t!("The agent doesn't talk about made-up pull requests.").into_owned());
            return cx.notify();
        }
        let topic = match prompt.about {
            redpen_core::prompts::About::Queue => None,
            redpen_core::prompts::About::Pull => {
                let Some(item) = self.pull_to_ask(cx) else {
                    return;
                };
                Some(format!("{}#{}", item.pull.repo, item.pull.number))
            }
        };
        let Some(panel) = self.agent_panel(window, cx) else {
            return;
        };
        panel.update(cx, |panel, cx| panel.send_in(topic, prompt.text, cx));
        self.set_show_agent(true, cx);
        cx.notify();
    }

    /// The selected pull request, to ask the agent about, or none, having said why: Local Changes have their own agent.
    fn pull_to_ask(&mut self, cx: &mut Context<Self>) -> Option<Item> {
        // Local Changes have their own agent, the one writing them, which rounds go to.
        if let Some(changes) = &self.changes
            && local::is_local(&changes.read(cx).key())
        {
            self.say(
                t!("Prompts are for pull requests. Local Changes go to their agent in rounds.")
                    .into_owned(),
                cx,
            );
            return None;
        }
        let item = self.shown_item(cx);
        if item.is_none() {
            self.say(t!("Select a pull request to ask about.").into_owned(), cx);
        }
        item
    }

    /// Review It with Specialists: several agents on the selected pull request, in the background, one review at a
    /// time.
    fn review_with_specialists(&mut self, cx: &mut Context<Self>) {
        if self.examples(cx) {
            return self.say(
                t!("The agent doesn't talk about made-up pull requests.").into_owned(),
                cx,
            );
        }
        let Some(item) = self.pull_to_ask(cx) else {
            return;
        };
        match specialists::start(&item, cx.entity().downgrade(), cx) {
            Ok(()) => {
                self.said = None;
                self.said_error = false;
            }
            Err(why) => {
                self.said = Some(why);
                self.said_error = true;
            }
        }
        cx.notify();
    }

    fn stop_specialists(&mut self, cx: &mut Context<Self>) {
        if !specialists::stop(cx) {
            self.say(t!("No specialists are reviewing.").into_owned(), cx);
        }
    }

    /// Passes your reply or request to the agent, in the pull request's thread. Shows the panel when requested,
    /// leaving tours and stop-level questions quiet so they don't hijack the diff layout.
    fn reply_to_agent(&mut self, replied: &Replied, window: &mut Window, cx: &mut Context<Self>) {
        // The examples' notes are made up, and the agent doesn't talk about them.
        if self.examples(cx) {
            return;
        }
        let Some(panel) = self.agent_panel(window, cx) else {
            return;
        };
        let (pull, message) = (replied.pull.clone(), replied.message.clone());
        panel.update(cx, |panel, cx| panel.send_in(Some(pull), message, cx));
        if replied.show_panel {
            self.set_show_agent(true, cx);
        }
        cx.notify();
    }

    /// Asks the agent for a tour quietly inside Changes without popping open the Agent panel.
    fn ask_for_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.examples(cx) {
            self.said =
                Some(t!("The agent doesn't talk about made-up pull requests.").into_owned());
            return cx.notify();
        }
        if self.pull_to_ask(cx).is_none() {
            return;
        }
        if self.changes.is_none() {
            self.show_changes(true, window, cx);
        }
        if let Some(changes) = self.changes.clone() {
            changes.update(cx, |changes, cx| changes.request_tour(cx));
        }
    }

    /// Opens Changes (if needed) and shows the Build / Rebuild Tour… dialog for per-run focus and diagram choice.
    fn rebuild_pull_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.examples(cx) {
            self.said =
                Some(t!("The agent doesn't talk about made-up pull requests.").into_owned());
            return cx.notify();
        }
        if self.pull_to_ask(cx).is_none() {
            return;
        }
        if self.changes.is_none() {
            self.show_changes(true, window, cx);
        }
        if let Some(changes) = self.changes.clone() {
            changes.update(cx, |changes, cx| changes.rebuild_tour_prompt(window, cx));
        }
    }

    /// Opens the pull request's changes directly into its Tour rail.
    fn start_pull_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.is_none() {
            self.show_changes(true, window, cx);
        }
        if let Some(changes) = self.changes.clone() {
            changes.update(cx, |changes, cx| changes.start_tour(cx));
        }
    }

    /// Opens the pull request's changes directly at a specific zero-based stop of its tour.
    fn start_pull_tour_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.is_none() {
            self.show_changes(true, window, cx);
        }
        if let Some(changes) = self.changes.clone() {
            changes.update(cx, |changes, cx| changes.jump_to_stop(index, cx));
        }
    }

    /// Opens the pull request's tour in Changes and quietly asks the agent to attach a flow diagram to it.
    fn generate_pull_tour_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.is_none() {
            self.show_changes(true, window, cx);
        }
        if let Some(changes) = self.changes.clone() {
            changes.update(cx, |changes, cx| {
                changes.start_tour(cx);
                changes.request_tour_diagram(cx);
            });
        }
    }

    /// Opens the selected pull request's changes over the lists, and asks the Forge for them if they're not to hand.
    fn open_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_changes(true, window, cx);
    }

    /// Opens the showing tab's changes with the keys in them or, for a tour, which keeps them, where they were. A tab
    /// is opened only when asked for, so opening the changes doesn't keep one.
    fn show_changes(&mut self, take_keys: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_tab(None, window, cx);
        let (Some(item), Some(queue)) = (self.active_item(cx), self.queue.clone()) else {
            return;
        };
        let split = self.split;
        let notes = queue.clone();
        // What's new since you last looked, if they've been looked at before and there are new commits.
        let since = queue
            .read(cx)
            .see_changes(&item.pull, cx)
            .filter(|seen| *seen != item.pull.head);
        let changes = cx.new(|cx| ChangesView::new(&item.pull, split, since, notes, cx));
        self.engaged = true;
        self.checks = false;
        if take_keys {
            changes.read(cx).state.focus_handle(cx).focus(window, cx);
        }
        self._replies = self.hear_changes(&changes, window, cx);
        let shown = self.show_agent;
        changes.update(cx, |changes, cx| changes.agent_changed(shown, cx));
        self.changes = Some(changes);
        // Filled from the queue when the diff arrives, or at once if it's been fetched since the last commit.
        // With what's been said on it, for the review comments on its lines.
        self.save_tabs(cx);
        queue.update(cx, |queue, cx| {
            queue.want_patch(&item.pull, cx);
            queue.want_talk(&item.pull, cx);
            queue.want_house(&item.pull, cx);
        });
        self.fill_changes(cx);
        cx.notify();
    }

    /// Shows note `id` in its pull request's changes, opening them if they're not open: what a link the agent wrote
    /// to it does. A House note belongs to no pull request, so it's looked for in the one selected.
    fn reveal_note(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(queue) = self.queue.clone() else {
            return;
        };
        let Some(note) = queue.read(cx).note(id, cx) else {
            self.said = Some(t!("That note has been deleted.").into_owned());
            cx.notify();
            return;
        };
        // Local Changes aren't in the lists, so only the ones open can show it.
        if let Some(key) = note.pull.as_ref().filter(|key| local::is_local(key)) {
            if let Some(at) = self.tabs.iter().position(|tab| tab.key == *key) {
                self.activate(at, window, cx);
            }
            match self.changes.clone() {
                Some(changes) if changes.read(cx).key() == *key => {
                    changes.update(cx, |changes, cx| changes.reveal(id, cx));
                    changes.read(cx).state.focus_handle(cx).focus(window, cx);
                }
                _ => {
                    self.said =
                        Some(t!("That note is on local changes that aren't open.").into_owned());
                    cx.notify();
                }
            }
            return;
        }
        if let Some(key) = note.pull {
            let lists = self.lists(cx);
            let Some(row) = lists.rows().position(|item| item.pull.key() == key) else {
                self.said = Some(t!("That note's pull request isn't in your lists.").into_owned());
                cx.notify();
                return;
            };
            self.show_row(&key, row, window, cx);
        }
        let Some(item) = self.active_item(cx) else {
            return;
        };
        if !self
            .changes
            .as_ref()
            .is_some_and(|changes| changes.read(cx).is_of(&item.pull))
        {
            self.open_changes(window, cx);
        }
        if let Some(changes) = self.changes.clone() {
            changes.update(cx, |changes, cx| changes.reveal(id, cx));
            changes.read(cx).state.focus_handle(cx).focus(window, cx);
        }
    }

    /// Shows the pull request in row `row`, under `key`: its tab if one's open on it, or else the selection moved
    /// there, which the tab following it follows, though Local Changes may be what's showing.
    fn show_row(&mut self, key: &str, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.tabs.iter().position(|tab| tab.key == key) {
            return self.activate(at, window, cx);
        }
        if self.selected.as_deref() == Some(key) {
            self.synced = None;
        } else {
            self.select(row as isize, cx);
        }
        self.follow_tab(None, window, cx);
    }

    /// Shows the lines a link from the agent names: the pull request's changes, opened if they aren't, at those lines.
    fn reveal_lines(
        &mut self,
        link: &redpen_core::notes::LinesLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lists = self.lists(cx);
        let found = lists.rows().enumerate().find(|(_, item)| {
            item.pull.number == link.number && item.pull.repo.eq_ignore_ascii_case(&link.repo)
        });
        let Some((row, item)) = found else {
            self.say(
                t!("That pull request isn't in your lists.").into_owned(),
                cx,
            );
            return;
        };
        let key = item.pull.key();
        self.show_row(&key, row, window, cx);
        let Some(item) = self.active_item(cx) else {
            return;
        };
        if !self
            .changes
            .as_ref()
            .is_some_and(|changes| changes.read(cx).is_of(&item.pull))
        {
            self.open_changes(window, cx);
        }
        if let Some(changes) = self.changes.clone() {
            changes.update(cx, |changes, cx| {
                changes.reveal_lines(&link.path, link.lines, cx)
            });
            changes.read(cx).state.focus_handle(cx).focus(window, cx);
        }
    }

    /// Review a Pull Request…: asks for one that asks nothing of you, picks it, and selects it once it's listed.
    fn pick_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.examples(cx) {
            self.say(
                t!("Pull requests are picked in your own window, not the examples'.").into_owned(),
                cx,
            );
            return;
        }
        let view = cx.entity().downgrade();
        crate::picks::ask(window, cx, move |text, window, cx| {
            let _ = view.update(cx, |this, cx| this.pick(&text, window, cx));
        });
    }

    /// Picks the pull request `text` names, and selects it once it's listed.
    fn pick(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(queue) = self.queue.clone() else {
            return;
        };
        let picking = queue.update(cx, |queue, cx| queue.pick(text, cx));
        cx.spawn_in(window, async move |view, cx| {
            let picked = picking.await;
            let _ = view.update_in(cx, |this, window, cx| match picked {
                Ok(key) => {
                    this.select_key(&key, window, cx);
                    this.say(t!("Picked to review: it's under Picked.").into_owned(), cx);
                }
                Err(error) => this.say_error(format!("{error:#}"), cx),
            });
        })
        .detach();
    }

    /// Shows the pull request a `redpen:pull/…` link names, as the browser extension's button sends: selected if
    /// it's in your lists already, and otherwise picked, as Review a Pull Request… would.
    pub fn show_pull(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, repo, number)) = redpen_core::pull_to_pick(text) else {
            self.say(t!("That link isn't to a pull request.").into_owned(), cx);
            return;
        };
        let listed = self
            .lists(cx)
            .rows()
            .find(|item| item.pull.number == number && item.pull.repo.eq_ignore_ascii_case(&repo))
            .map(|item| item.pull.key());
        match listed {
            Some(key) => self.select_key(&key, window, cx),
            None => self.pick(text, window, cx),
        }
    }

    /// Shows the pull request listed under `key`: its tab, if one is open on it, or else it's selected.
    fn select_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.tabs.iter().position(|tab| tab.key == key) {
            self.activate(at, window, cx);
            return self.focus_tab(window, cx);
        }
        let rows: Vec<String> = self.lists(cx).rows().map(|item| item.pull.key()).collect();
        if let Some(at) = rows.iter().position(|row| row == key) {
            self.select(at as isize, cx);
            self.follow_tab(None, window, cx);
            self.focus_tab(window, cx);
        }
    }

    /// Does pull request Command `name` to the pull request a Command acts on, on its Forge (`pull_actions.rs`), and
    /// once it's done says so and fetches it again, so the lists show what's changed.
    fn pull_action(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.examples(cx) {
            self.say(
                t!("These are made up, so there's no Forge to change them on.").into_owned(),
                cx,
            );
            return;
        }
        let Some(item) = self.target_item(cx) else {
            return;
        };
        let this = cx.entity().downgrade();
        let pull = item.pull.clone();
        crate::pull_actions::run(name, item.pull, window, cx, move |said, cx| {
            let _ = this.update(cx, |this, cx| match said {
                Ok(said) => {
                    this.say(said, cx);
                    if let Some(queue) = this.queue.clone() {
                        let refreshing = queue.update(cx, |queue, cx| queue.refresh_one(&pull, cx));
                        cx.spawn(async move |_, _| refreshing.await).detach();
                    }
                }
                Err(error) => this.say_error(format!("{error:#}"), cx),
            });
        });
    }

    /// Starts Resolve Conflicts mode for the pull request a Command acts on, in a local clone or managed worktree.
    fn resolve_pull_conflicts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.examples(cx) {
            self.say(
                t!("These are made up, so there's no local clone to resolve conflicts in.")
                    .into_owned(),
                cx,
            );
            return;
        }
        let Some(item) = self.target_item(cx) else {
            return;
        };
        let pull = item.pull.clone();
        let clones = crate::clones::of(&pull.repo, cx).unwrap_or_default();
        let account = crate::database::accounts(cx)
            .into_iter()
            .find(|account| account.id == pull.account);
        let folders = redpen_core::clones::folders(
            &settings::current(cx).clones,
            std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .as_deref(),
        );
        let host = account.as_ref().map(|acc| acc.host.as_str()).unwrap_or("");
        let default_clone_dest =
            redpen_core::conflicts::suggested_clone_path(&folders, host, &pull.repo);
        let this = cx.entity().downgrade();
        crate::conflicts::open_pr_resolve_dialog(
            pull.clone(),
            account,
            clones,
            default_clone_dest,
            window,
            cx,
            move |result, window, cx| match result {
                Ok(redpen_core::conflicts::StartOutcome::Conflicted { session, state }) => {
                    let _ = this.update(cx, |this, cx| {
                        this.show_changes(true, window, cx);
                        if let Some(changes) = this.changes.clone() {
                            changes.update(cx, |changes, cx| {
                                changes.enter_conflict_mode(*state, Some(session), cx);
                            });
                            this.keep_tab_of(&changes, cx);
                        }
                    });
                }
                Ok(redpen_core::conflicts::StartOutcome::Clean { session }) => {
                    let _ = this.update(cx, |this, cx| {
                        this.show_changes(true, window, cx);
                        if let Some(changes) = this.changes.clone() {
                            changes.update(cx, |changes, cx| {
                                changes.enter_ready_to_push(session, cx);
                            });
                            this.keep_tab_of(&changes, cx);
                        }
                    });
                }
                Err(error) => {
                    typecase::Toast::error(format!("{error:#}"))
                        .key("conflict-start")
                        .show(window, cx);
                }
            },
        );
    }

    /// Fetches the pull request a Command acts on again, alone, rather than every Account's lists.
    fn refresh_one(&mut self, cx: &mut Context<Self>) {
        if self.examples(cx) {
            self.say(
                t!("These are made up, so there's nothing to refresh.").into_owned(),
                cx,
            );
            return;
        }
        let (Some(item), Some(queue)) = (self.target_item(cx), self.queue.clone()) else {
            return;
        };
        let name = format!("{}#{}", item.pull.repo, item.pull.number);
        self.say(t!("Refreshing %{pull}…", pull = name).into_owned(), cx);
        let refreshing = queue.update(cx, |queue, cx| queue.refresh_one(&item.pull, cx));
        cx.spawn(async move |this, cx| {
            let outcome = refreshing.await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(said) => this.say(said, cx),
                Err(error) => {
                    let error = error
                        .context(t!("%{pull} couldn't be refreshed", pull = name).into_owned());
                    this.say_error(format!("{error:#}"), cx);
                }
            });
        })
        .detach();
    }

    /// Runs your command in `slot` on the open Local Changes' clone, or the pull request a Command acts on
    /// (`open_with.rs`).
    fn run_open_with(&mut self, slot: &str, cx: &mut Context<Self>) {
        // The made-up pull requests have no repository to open.
        if self.examples(cx) {
            self.say(t!("The examples have no folder to open.").into_owned(), cx);
            return;
        }
        let local = self
            .changes
            .as_ref()
            .and_then(|changes| changes.read(cx).checkout().cloned());
        let subject = match (local, self.target_item(cx)) {
            (Some(checkout), _) => crate::open_with::Source::Local(checkout),
            (None, Some(item)) => crate::open_with::Source::Pull(Box::new(item.pull)),
            (None, None) => return,
        };
        let opening = crate::open_with::open(slot, subject, cx);
        cx.spawn(async move |this, cx| {
            let said = match opening.await {
                Ok(said) => said,
                Err(error) => {
                    tracing::info!("not opened with your command: {error:#}");
                    format!("{error:#}")
                }
            };
            let _ = this.update(cx, |this, cx| this.say(said, cx));
        })
        .detach();
    }

    /// Asks which clone to review the Local Changes of, and opens them over the lists.
    fn pick_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The examples keep what's done to them in memory, and notes on your own code would be lost with them.
        if self.examples(cx) {
            self.say(
                t!("Local changes open in your own window, not the examples'.").into_owned(),
                cx,
            );
            return;
        }
        // A capture can't answer the picker, so `REDPEN_LOCAL` names the folder for it.
        let named = std::env::var_os("REDPEN_LOCAL")
            .filter(|_| cfg!(feature = "screenshot"))
            .map(std::path::PathBuf::from);
        let picked = named.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(t!("Review").into_owned().into()),
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let path = match (named, picked) {
                (Some(path), _) => path,
                (None, Some(picked)) => {
                    let Ok(Ok(Some(paths))) = picked.await else {
                        return;
                    };
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    path
                }
                (None, None) => return,
            };
            let opened = cx
                .background_spawn(async move { Checkout::open(&path) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match opened {
                Ok(checkout) => this.open_local(checkout, window, cx),
                Err(error) => {
                    let error = anyhow::Error::from(error)
                        .context(t!("The local changes couldn't be opened").into_owned());
                    this.say(format!("{error:#}"), cx);
                }
            });
        })
        .detach();
    }

    /// Opens the Local Changes in `checkout` over the lists, read from it as they are now.
    fn open_local(&mut self, checkout: Checkout, window: &mut Window, cx: &mut Context<Self>) {
        let Some(queue) = self.queue.clone() else {
            return;
        };
        // In their own tab, kept, which a second open shows again rather than opening another.
        let key = checkout.key();
        if let Some(at) = self.tabs.iter().position(|tab| tab.key == key) {
            self.activate(at, window, cx);
            return self.focus_tab(window, cx);
        }
        let folder = checkout.root.clone();
        self.new_tab(key, true, None, Some(folder), cx);
        let split = self.split;
        let changes = cx.new(|cx| ChangesView::local(checkout, split, queue, window, cx));
        changes.read(cx).state.focus_handle(cx).focus(window, cx);
        self._replies = self.hear_changes(&changes, window, cx);
        let shown = self.show_agent;
        changes.update(cx, |changes, cx| changes.agent_changed(shown, cx));
        self.changes = Some(changes);
        cx.notify();
    }

    /// Gives every tab's open changes their diff, once the queue has it, the tabs not showing too.
    fn fill_changes(&mut self, cx: &mut Context<Self>) {
        let Some(queue) = self.queue.clone() else {
            return;
        };
        let open: Vec<Entity<ChangesView>> = self
            .changes
            .iter()
            .chain(
                self.tabs
                    .iter()
                    .filter_map(|tab| tab.parked.changes.as_ref()),
            )
            .cloned()
            .collect();
        for changes in open {
            // The changes' own pull request, not the selection's: with the queue beside them, the filter or a refresh
            // can move the selection while they're open.
            let Some(pull) = changes.read(cx).of_pull().cloned() else {
                continue;
            };
            let patch = queue.read(cx).patch(&pull).cloned();
            changes.update(cx, |changes, cx| changes.fill(patch.as_ref(), cx));
        }
    }

    /// Puts the changes away, leaving the description in their tab; Local Changes have no description, so their tab
    /// closes.
    fn close_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self
            .active
            .filter(|at| local::is_local(&self.tabs[*at].key))
        {
            return self.close_tab(at, window, cx);
        }
        self.changes = None;
        self._replies = vec![];
        if let Some(at) = self.active {
            self.tabs[at].reopen_changes = false;
        }
        self.save_tabs(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Which of the pull request's description, changes and checks the middle column shows.
    fn showing(&self) -> Showing {
        match (&self.changes, self.checks) {
            (Some(_), _) => Showing::Changes,
            (None, true) => Showing::Checks,
            (None, false) => Showing::Description,
        }
    }

    /// Shows `showing` in the middle column, as the switcher over it and its keys do. The changes are put away for
    /// the description or the checks, unless a note's being written in them, which would be lost.
    fn show(&mut self, showing: Showing, window: &mut Window, cx: &mut Context<Self>) {
        // Local Changes are only changes: no description, and no checks on a Forge.
        if self
            .active
            .is_some_and(|at| local::is_local(&self.tabs[at].key))
            || self.active_item(cx).is_none()
        {
            return;
        }
        if showing == self.showing() {
            return;
        }
        if showing != Showing::Changes && self.changes.is_some() {
            if self
                .changes
                .as_ref()
                .is_some_and(|changes| changes.read(cx).is_writing())
            {
                return self.say(
                    t!("Post or cancel what you're writing in the changes first.").into_owned(),
                    cx,
                );
            }
            self.close_changes(window, cx);
        }
        self.checks = showing == Showing::Checks;
        match showing {
            Showing::Changes => self.show_changes(true, window, cx),
            Showing::Checks => self.want_checks(cx),
            Showing::Description => {}
        }
        self.save_tabs(cx);
        cx.notify();
    }

    /// Asks again for the checks of the pull request showing, which may have finished since they were last asked.
    fn want_checks(&mut self, cx: &mut Context<Self>) {
        if let (Some(item), Some(queue)) = (self.active_item(cx), self.queue.clone()) {
            queue.update(cx, |queue, cx| queue.want_checks(&item.pull, cx));
        }
    }

    /// Hears `changes`: a reply to the agent's note goes to the agent, and anything written keeps their tab open.
    fn hear_changes(
        &mut self,
        changes: &Entity<ChangesView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        vec![
            cx.subscribe_in(
                changes,
                window,
                |this: &mut MainView, _, replied: &Replied, window, cx| {
                    this.reply_to_agent(replied, window, cx)
                },
            ),
            cx.subscribe(changes, |this: &mut MainView, changes, _: &Wrote, cx| {
                this.keep_tab_of(&changes, cx);
            }),
        ]
    }

    /// Keeps open the tab `changes` are in, showing or not.
    fn keep_tab_of(&mut self, changes: &Entity<ChangesView>, cx: &mut Context<Self>) {
        let at = if self.changes.as_ref() == Some(changes) {
            self.active
        } else {
            self.tabs
                .iter()
                .position(|tab| tab.parked.changes.as_ref() == Some(changes))
        };
        if let Some(at) = at
            && !self.tabs[at].kept
        {
            self.tabs[at].kept = true;
            self.save_tabs(cx);
            cx.notify();
        }
    }

    /// The pull request listed under `key`, whether the filter shows it or not.
    fn find_item(&self, key: &str, cx: &App) -> Option<Item> {
        let queue = self.queue.as_ref()?;
        queue
            .read(cx)
            .lists
            .rows()
            .find(|item| item.pull.key() == key)
            .cloned()
    }

    /// The pull request the showing tab is on, as it's listed or as it last was.
    fn active_item(&self, cx: &App) -> Option<Item> {
        let tab = self.tabs.get(self.active?)?;
        if local::is_local(&tab.key) {
            return None;
        }
        self.find_item(&tab.key, cx).or_else(|| tab.item.clone())
    }

    /// The tab that follows the selection, if there is one.
    fn unkept(&self) -> Option<usize> {
        self.tabs.iter().position(|tab| !tab.kept)
    }

    /// Whether a note or a review is being written in tab `at`'s changes.
    fn tab_writing(&self, at: usize, cx: &App) -> bool {
        let changes = if self.active == Some(at) {
            self.changes.as_ref()
        } else {
            self.tabs[at].parked.changes.as_ref()
        };
        changes.is_some_and(|changes| changes.read(cx).is_writing())
    }

    /// Takes the showing tab's state out of the view's fields, to park it while another shows.
    fn park(&mut self) -> Parked {
        Parked {
            changes: self.changes.take(),
            replies: std::mem::take(&mut self._replies),
            scroll: std::mem::replace(&mut self.preview_scroll, ScrollHandle::new()),
            show_agent: self.show_agent,
            checks: std::mem::take(&mut self.checks),
        }
    }

    /// Puts a tab's parked state back in the view's fields, to show it.
    fn unpark(&mut self, parked: Parked, cx: &mut Context<Self>) {
        self.changes = parked.changes;
        self._replies = parked.replies;
        self.preview_scroll = parked.scroll;
        self.checks = parked.checks;
        self.set_show_agent(parked.show_agent, cx);
    }

    /// Whether the changes showing have the keys, so the ones shown next should take them.
    fn changes_have_keys(&self, window: &Window, cx: &App) -> bool {
        self.changes.as_ref().is_some_and(|changes| {
            changes
                .read(cx)
                .state
                .focus_handle(cx)
                .contains_focused(window, cx)
        })
    }

    /// Gives the keys to the showing tab's changes, or to the lists if it has none.
    fn focus_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.changes {
            Some(changes) => changes.read(cx).state.focus_handle(cx).focus(window, cx),
            None => self.focus.focus(window, cx),
        }
    }

    /// Shows tab `at` as it was left, its pull request selected in the queue if the filter lists it.
    fn activate(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(at) || at >= self.tabs.len() {
            return;
        }
        let had_keys = self.changes_have_keys(window, cx);
        if let Some(was) = self.active {
            self.tabs[was].parked = self.park();
        }
        let parked = std::mem::replace(&mut self.tabs[at].parked, Parked::fresh(false));
        self.unpark(parked, cx);
        self.active = Some(at);
        // With more tabs than fit, the strip scrolls to show the one showing.
        self.tab_scroll.scroll_to_item(at);
        let key = self.tabs[at].key.clone();
        // Local Changes are in no row, so the selection stays where it was.
        if !local::is_local(&key) {
            let lists = self.lists(cx);
            let row = lists.rows().position(|item| item.pull.key() == key);
            if let Some(row) = row {
                let group = self.group(cx);
                self.scroll
                    .scroll_to_item(row + headings_before(&lists, row, group));
            }
            // A row the filter hides isn't marked; one that isn't the tab's would be acted on in its place.
            if self.selected.as_deref() != Some(key.as_str()) {
                // Shown without being read yet, as passing over a row with `j` is.
                self.engaged = false;
            }
            self.selected = row.map(|_| key);
            self.synced = self.selected.clone();
        }
        if self.changes.is_none() && self.checks {
            self.want_checks(cx);
        }
        // The keys were in the changes put away, so they'd be lost with them.
        if had_keys {
            self.focus_tab(window, cx);
        }
        self.save_tabs(cx);
        cx.notify();
    }

    /// Opens a tab on `key`, after the others, and shows it, with the Agent panel as the window had it.
    fn new_tab(
        &mut self,
        key: String,
        kept: bool,
        item: Option<Item>,
        folder: Option<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) -> usize {
        let show_agent = self.show_agent;
        if let Some(was) = self.active {
            self.tabs[was].parked = self.park();
        }
        self.unpark(Parked::fresh(show_agent), cx);
        self.tabs.push(Tab {
            key,
            kept,
            item,
            folder,
            reopen_changes: false,
            parked: Parked::fresh(show_agent),
        });
        let at = self.tabs.len() - 1;
        self.active = Some(at);
        self.tab_scroll.scroll_to_item(at);
        self.save_tabs(cx);
        cx.notify();
        at
    }

    /// Brings the tabs up to a selection moved in the queue: the kept tab on that pull request shows, or else the tab
    /// that follows the selection moves to it. With `follow`, how it moved, the changes stay open if they were.
    fn follow_tab(
        &mut self,
        follow: Option<Follow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Followed {
        if self.selected == self.synced {
            return Followed::Stayed;
        }
        self.synced = self.selected.clone();
        let Some(key) = self.selected.clone() else {
            // With nothing selected the tab following it has nothing to show, unless it's being written in.
            if let Some(at) = self.unkept() {
                if self.tab_writing(at, cx) {
                    self.tabs[at].kept = true;
                } else {
                    self.drop_tab(at, window, cx);
                }
            }
            return Followed::Stayed;
        };
        let had = self
            .changes
            .as_ref()
            .map(|changes| changes.read(cx).pull_key().is_some());
        let had_keys = self.changes_have_keys(window, cx);
        let had_checks = self.changes.is_none() && self.checks;
        if let Some(at) = self.tabs.iter().position(|tab| tab.key == key) {
            let kept = self.tabs[at].kept;
            self.activate(at, window, cx);
            return if kept {
                Followed::Kept
            } else {
                Followed::Unkept
            };
        }
        // A note half written keeps its tab, rather than going with it.
        if let Some(at) = self.unkept()
            && self.tab_writing(at, cx)
        {
            self.tabs[at].kept = true;
        }
        let item = self.find_item(&key, cx);
        match self.unkept() {
            Some(at) if self.active == Some(at) => {
                let tab = &mut self.tabs[at];
                tab.key = key.clone();
                tab.item = item;
            }
            Some(at) => {
                let show_agent = self.show_agent;
                let tab = &mut self.tabs[at];
                tab.key = key.clone();
                tab.item = item;
                tab.parked = Parked::fresh(show_agent);
                self.activate(at, window, cx);
            }
            None => {
                self.new_tab(key.clone(), false, item, None, cx);
            }
        }
        // Moving through the queue with the changes open shows each one's changes, as a click on a row does; Local
        // Changes belong to no row, so only a click moves on from them.
        let carry = match (follow, had) {
            (Some(Follow::Clicked), Some(_)) => Some(true),
            (Some(Follow::Moved), Some(true)) => Some(had_keys),
            _ => None,
        };
        let stale = self
            .changes
            .as_ref()
            .is_some_and(|changes| changes.read(cx).pull_key().as_deref() != Some(key.as_str()));
        match carry {
            Some(take_keys) if stale || self.changes.is_none() => {
                self.show_changes(take_keys, window, cx);
            }
            _ if stale => {
                self.changes = None;
                self._replies = vec![];
            }
            _ => {}
        }
        if had_keys && self.changes.is_none() {
            self.focus.focus(window, cx);
        }
        // Moving through the queue with the checks showing shows each one's checks, as it does the changes.
        if follow.is_some() && had_checks && self.changes.is_none() {
            self.checks = true;
        }
        if self.checks {
            self.want_checks(cx);
        }
        self.save_tabs(cx);
        Followed::Unkept
    }

    /// Keeps the showing tab open, rather than following the selection: you've done something in it.
    fn keep_active(&mut self, cx: &mut Context<Self>) {
        if let Some(at) = self.active
            && !self.tabs[at].kept
        {
            self.tabs[at].kept = true;
            self.save_tabs(cx);
            cx.notify();
        }
    }

    /// Closes tab `at`, unless something's being written in it, and shows the one beside it.
    fn close_tab(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if at >= self.tabs.len() {
            return;
        }
        if self.tab_writing(at, cx) {
            self.say(
                t!("Post or cancel what you're writing in it first.").into_owned(),
                cx,
            );
            return;
        }
        let was_active = self.active == Some(at);
        self.drop_tab(at, window, cx);
        if was_active {
            match self.tabs.len() {
                0 => {
                    self.selected = None;
                    self.synced = None;
                }
                len => self.activate(at.min(len - 1), window, cx),
            }
            self.focus_tab(window, cx);
        }
        cx.notify();
    }

    /// Takes tab `at` out of the strip, with what it held.
    fn drop_tab(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.active == Some(at) {
            let had_keys = self.changes_have_keys(window, cx);
            drop(self.park());
            self.active = None;
            if had_keys {
                self.focus.focus(window, cx);
            }
        }
        self.tabs.remove(at);
        if let Some(active) = self.active
            && active > at
        {
            self.active = Some(active - 1);
        }
        self.save_tabs(cx);
        cx.notify();
    }

    /// Shows the tab `by` places along from the one showing, round from one end to the other.
    fn step_tab(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.tabs.len() as isize;
        if len == 0 {
            return;
        }
        let at = self
            .active
            .map_or(0, |at| (at as isize + by).rem_euclid(len));
        self.activate(at as usize, window, cx);
        self.engaged = self.selected.is_some();
        self.focus_tab(window, cx);
    }

    /// Remembers the kept tabs, to open again at the next launch. Not the examples', which are made up.
    fn save_tabs(&self, cx: &mut App) {
        if !self.keeps_tabs || self.examples(cx) {
            return;
        }
        let mut active = None;
        let mut tabs = vec![];
        for (at, tab) in self.tabs.iter().enumerate().filter(|(_, tab)| tab.kept) {
            let saved = match &tab.folder {
                Some(folder) => redpen_core::OpenTab::Local {
                    folder: folder.clone(),
                },
                None if local::is_local(&tab.key) => continue,
                None => {
                    let changes = if self.active == Some(at) {
                        self.changes.is_some()
                    } else {
                        tab.parked.changes.is_some()
                    };
                    redpen_core::OpenTab::Pull {
                        key: tab.key.clone(),
                        changes: changes || tab.reopen_changes,
                    }
                }
            };
            // The tab to show once it's back counts as showing until it is, or quitting first would forget it.
            let showing = match &self.reopening {
                Some(pending) => pending.same_tab(&saved),
                None => self.active == Some(at),
            };
            if showing {
                active = Some(tabs.len());
            }
            tabs.push(saved);
        }
        restore::set_tabs(tabs, active, cx);
    }

    /// Shows the tab that was showing when the app quit once it's back, and a reopened tab's changes once its pull
    /// request is listed, which the first refresh may take a while to do.
    fn finish_reopening(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pending) = self.reopening.clone() {
            let found = self.tabs.iter().position(|tab| match &pending {
                redpen_core::OpenTab::Pull { key, .. } => tab.key == *key,
                redpen_core::OpenTab::Local { folder } => tab.folder.as_ref() == Some(folder),
            });
            let listed = match &pending {
                redpen_core::OpenTab::Pull { key, .. } => self.find_item(key, cx).is_some(),
                redpen_core::OpenTab::Local { .. } => true,
            };
            let refreshed = self
                .queue
                .as_ref()
                .is_some_and(|queue| queue.read(cx).refreshed.is_some());
            match found {
                // Something's been chosen meanwhile, which wins.
                _ if self.active.is_some() => self.reopening = None,
                Some(at) if listed || refreshed => {
                    self.reopening = None;
                    self.activate(at, window, cx);
                    self.focus_tab(window, cx);
                }
                // Local Changes still being read, or a pull request not listed yet.
                Some(_) => {}
                None if matches!(pending, redpen_core::OpenTab::Local { .. }) && !refreshed => {}
                None => self.reopening = None,
            }
        }
        if let Some(at) = self.active
            && self.tabs[at].reopen_changes
            && self.changes.is_none()
            && self.active_item(cx).is_some()
        {
            self.tabs[at].reopen_changes = false;
            self.show_changes(true, window, cx);
        }
    }

    /// Opens the tabs kept when the app last quit, none of them showing: pull requests by key, found once the queue
    /// lists them, and Local Changes read from their clones again.
    fn reopen_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (saved, active) = restore::tabs(cx);
        self.reopening = active.and_then(|at| saved.get(at)).cloned();
        for (index, tab) in saved.into_iter().enumerate() {
            match tab {
                redpen_core::OpenTab::Pull { key, changes } => self.tabs.push(Tab {
                    item: self.find_item(&key, cx),
                    key,
                    kept: true,
                    folder: None,
                    reopen_changes: changes,
                    parked: Parked::fresh(false),
                }),
                redpen_core::OpenTab::Local { folder } => {
                    cx.spawn_in(window, async move |this, cx| {
                        let opened = cx
                            .background_spawn({
                                let folder = folder.clone();
                                async move { Checkout::open(&folder) }
                            })
                            .await;
                        let checkout = match opened {
                            Ok(checkout) => checkout,
                            Err(error) => {
                                tracing::info!(
                                    "local changes in {} not reopened: {error}",
                                    folder.display()
                                );
                                return;
                            }
                        };
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.reopen_local(checkout, index, window, cx);
                        });
                    })
                    .detach();
                }
            }
        }
        // Drawn again, which shows the tab that was showing once it's listed.
        cx.notify();
    }

    /// Puts reopened Local Changes back in the strip, at `index` or as near as the tabs allow, without showing them.
    fn reopen_local(
        &mut self,
        checkout: Checkout,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(queue), key) = (self.queue.clone(), checkout.key()) else {
            return;
        };
        if self.tabs.iter().any(|tab| tab.key == key) {
            return;
        }
        let folder = checkout.root.clone();
        let changes = cx.new(|cx| ChangesView::local(checkout, self.split, queue, window, cx));
        let replies = self.hear_changes(&changes, window, cx);
        let at = index.min(self.tabs.len());
        self.tabs.insert(
            at,
            Tab {
                key,
                kept: true,
                item: None,
                folder: Some(folder),
                reopen_changes: false,
                parked: Parked {
                    changes: Some(changes),
                    replies,
                    ..Parked::fresh(false)
                },
            },
        );
        if let Some(active) = self.active
            && active >= at
        {
            self.active = Some(active + 1);
        }
        cx.notify();
    }

    /// The strip of tabs over the middle column: one per open pull request or Local Changes, the one following the
    /// selection in italics.
    fn tab_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let border = cx.theme().border;
        // The tab showing is Typecase's chip, in the accent, so it's told from the rest at a glance in every theme.
        // Only the tabs opened on purpose: the one following the selection is the middle column itself.
        let tabs = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.kept)
            .map(|(at, tab)| {
                let (label, tip) = match &tab.item {
                    Some(item) => (
                        format!("#{} {}", item.pull.number, item.pull.title),
                        format!(
                            "{}#{}: {}",
                            item.pull.repo, item.pull.number, item.pull.title
                        ),
                    ),
                    None => {
                        let changes = if self.active == Some(at) {
                            self.changes.as_ref()
                        } else {
                            tab.parked.changes.as_ref()
                        };
                        let name = changes.map_or_else(
                            || tab.key.rsplit(':').next().unwrap_or(&tab.key).to_string(),
                            |changes| changes.read(cx).name().to_string(),
                        );
                        (name.clone(), name)
                    }
                };
                let clicked = view.clone();
                let closed = view.clone();
                let showing = self.active == Some(at);
                shell::chip(showing, cx)
                    .id(("tab", at))
                    .debug_selector(move || format!("tab-{at}"))
                    // Its close button is its own padding on the right.
                    .pr_1()
                    .child(div().max_w(rems(16.)).truncate().child(label))
                    .child(
                        gpui_kit::component::button::Button::new(("close-tab", at))
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .accessibility_label(t!("Close Tab").into_owned())
                            .tooltip(t!("Close Tab").into_owned())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                let _ =
                                    closed.update(cx, |this, cx| this.close_tab(at, window, cx));
                            }),
                    )
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(move |_, window, cx| {
                        let _ = clicked.update(cx, |this, cx| {
                            this.activate(at, window, cx);
                            this.engaged = this.selected.is_some();
                            this.focus_tab(window, cx);
                            this.want_talk(cx);
                            this.follow_reading(cx);
                        });
                    })
            });
        let hairline = shell::hairline(cx.theme());
        let recessed = shell::recessed_colour(cx.theme());
        let _ = border;
        h_flex()
            .id("tabs-strip")
            .w_full()
            .gap_1()
            .px_4()
            .py_1p5()
            .bg(recessed)
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll)
            .border_b_1()
            .border_color(hairline)
            .children(tabs)
            .into_any_element()
    }

    fn with_agent(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut AgentPanel, &mut Context<AgentPanel>),
    ) {
        if let Some((panel, _)) = &self.agent {
            panel.update(cx, act);
        }
    }

    /// Whether this window shows the examples, not your pull requests.
    fn examples(&self, cx: &App) -> bool {
        self.queue
            .as_ref()
            .is_some_and(|queue| queue.read(cx).is_examples())
    }

    fn lists(&self, cx: &App) -> Lists {
        let lists = self
            .queue
            .as_ref()
            .map(|queue| queue.read(cx).lists.narrowed(&self.narrow))
            .unwrap_or_default();
        lists.arranged(self.narrow.sort, self.group(cx))
    }

    /// What the lists are grouped under: the filter's `group:`, or else what View › Group by Repository says.
    fn group(&self, cx: &App) -> Group {
        self.narrow
            .group
            .unwrap_or(if settings::current(cx).group_by_repo {
                Group::Repo
            } else {
                Group::Nothing
            })
    }

    /// Asks when to snooze the selected pull request, or exclude its repository, until: a day on a calendar, or
    /// typed as `fri 3pm`, `+2h` or `next mon`. The prompt sits over the lists and takes the keys until it's done.
    fn ask_until(&mut self, what: Until, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.target_item(cx) else {
            return;
        };
        let now = Zoned::now();
        let title = match what {
            Until::Snooze => t!("Snooze until"),
            Until::Exclude => t!("Exclude %{repo} until", repo = item.pull.repo),
        };
        let from = when::moment(&now);
        let zone = now.time_zone().clone();
        let prompt = cx.new(|cx| DatePrompt::new(&title, from, from, false, window, cx));
        let events = cx.subscribe_in(
            &prompt,
            window,
            move |this, _, event: &DateEvent, window, cx| {
                this.date_prompt = None;
                this.chose_until(what, *event, &zone, window, cx);
                cx.notify();
            },
        );
        self.date_prompt = Some((prompt, events));
        cx.notify();
    }

    /// Snoozes or excludes until what the date prompt chose, unless it was dismissed or chose a time gone by.
    fn chose_until(
        &mut self,
        what: Until,
        event: DateEvent,
        zone: &jiff::tz::TimeZone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        let DateEvent::Chosen(chosen) = event else {
            return;
        };
        match when::timestamp(chosen, zone) {
            Some(until) if until > Timestamp::now() => match what {
                Until::Snooze => self.hold_until(Some(until), cx),
                Until::Exclude => self.exclude_until(Some(until), cx),
            },
            _ => self.say(t!("That time's already gone.").into_owned(), cx),
        }
    }

    /// Excludes the selected pull request's repository for `how_long`, keeping the selection where it was.
    fn exclude(&mut self, how_long: ExcludeFor, cx: &mut Context<Self>) {
        let until = how_long.until(&Zoned::now());
        self.exclude_until(until, cx);
    }

    /// Excludes the selected pull request's repository until `until`, or with none for good, keeping the selection
    /// where it was.
    fn exclude_until(&mut self, until: Option<Timestamp>, cx: &mut Context<Self>) {
        let (Some(item), Some(queue)) = (self.target_item(cx), self.queue.clone()) else {
            return;
        };
        let at = self.position(&self.lists(cx)).unwrap_or(0) as isize;
        let now = Zoned::now();
        let repo = item.pull.repo.clone();
        queue.update(cx, |queue, cx| queue.exclude(&repo, until, cx));
        let said = match until {
            Some(until) => t!(
                "Excluded %{repo} until %{when} (u to undo).",
                repo = repo,
                when = until
                    .to_zoned(now.time_zone().clone())
                    .strftime("%a %-d %b, %-H:%M")
                    .to_string()
            ),
            None => t!("Excluded %{repo} for good (u to undo).", repo = repo),
        };
        self.selected = None;
        self.select(at, cx);
        self.say(said.into_owned(), cx);
    }

    /// Where the selection is among every row, the first row if it's on none.
    fn position(&self, lists: &Lists) -> Option<usize> {
        let rows: Vec<&Item> = lists.rows().collect();
        if rows.is_empty() {
            return None;
        }
        let found = self
            .selected
            .as_ref()
            .and_then(|key| rows.iter().position(|item| item.pull.key() == *key));
        Some(found.unwrap_or(0))
    }

    /// The pull request the window is about: the showing tab's, filtered out or not, or else the one selected, if one
    /// is. Local Changes are about none.
    fn shown_item(&self, cx: &App) -> Option<Item> {
        if self.active.is_some() {
            return self.active_item(cx);
        }
        self.selected.as_ref()?;
        self.selected_item(cx)
    }

    /// The pull request a Command acts on: the showing tab's, which a kept tab keeps though the filter hides its row,
    /// or else the selected row's. Local Changes are no pull request.
    fn target_item(&self, cx: &App) -> Option<Item> {
        if let Some(key) = &self.palette_target {
            return self.find_item(key, cx);
        }
        if self.active.is_some() {
            return self.active_item(cx);
        }
        self.selected_item(cx)
    }

    pub fn selected_item(&self, cx: &App) -> Option<Item> {
        let lists = self.lists(cx);
        let at = self.position(&lists)?;
        lists.rows().nth(at).cloned()
    }

    /// Moves the selection to row `to`, kept within the rows.
    /// A click on the `index`th row: it's selected and shown beside the queue, its changes in place of the ones open.
    /// A note or a review being written keeps its tab, so nothing's lost moving on.
    fn click_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.select(index as isize, cx);
        self.engaged = true;
        if !self.preview {
            self.run("queue.preview", window, cx);
        }
        self.follow_selection(Follow::Clicked, window, cx);
        self.want_talk(cx);
        self.follow_reading(cx);
    }

    /// Opens the `index`th row in a tab of its own, which stays when the selection moves on: a double click, a ⌘-click,
    /// ⌘Return or the row's menu.
    fn open_row_in_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.click_row(index, window, cx);
        self.keep_active(cx);
    }

    /// Keeps the open changes on the selected pull request, now that the queue sits beside them and the selection can
    /// move while they're open. Local Changes belong to no row, so only a click on one replaces them.
    fn follow_selection(&mut self, follow: Follow, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_tab(Some(follow), window, cx);
    }

    /// Selects the first row once, when the queue first has one and nothing is selected, unread (`engaged` stays false,
    /// as passing over a row with `j` does). Not for made-up pull requests, whose windows set their own selection.
    fn open_first(&mut self, cx: &mut Context<Self>) {
        if self.opened_first || self.selected.is_some() || self.reopening.is_some() {
            return;
        }
        if self
            .queue
            .as_ref()
            .is_none_or(|queue| queue.read(cx).made_up())
        {
            return;
        }
        if self.lists(cx).rows().next().is_some() {
            self.opened_first = true;
            self.select(0, cx);
        }
    }

    fn select(&mut self, to: isize, cx: &mut Context<Self>) {
        let lists = self.lists(cx);
        let count = lists.rows().count();
        if count == 0 {
            return;
        }
        let to = to.clamp(0, count as isize - 1) as usize;
        let selected = lists.rows().nth(to).map(|item| item.pull.key());
        if selected != self.selected {
            self.engaged = false;
        }
        self.selected = selected;
        let group = self.group(cx);
        self.scroll
            .scroll_to_item(to + headings_before(&lists, to, group));
        // Each pull request's description starts at its top.
        self.preview_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let lists = self.lists(cx);
        let at = self.position(&lists).map_or(0, |at| at as isize);
        // Nothing selected yet: the first step lands on the first row.
        let by = if self.selected.is_none() { 0 } else { by };
        self.select(at + by, cx);
    }

    /// Holds the selected pull request, keeping the selection where it was in the list.
    fn hold(&mut self, until: Option<SnoozeFor>, cx: &mut Context<Self>) {
        let until = until.map(|choice| choice.until(&Zoned::now()));
        self.hold_until(until, cx);
    }

    /// Snoozes the selected pull request until `until`, or with none, Dismisses it, keeping the selection where it
    /// was in the list.
    fn hold_until(&mut self, until: Option<Timestamp>, cx: &mut Context<Self>) {
        let (Some(item), Some(queue)) = (self.target_item(cx), self.queue.clone()) else {
            return;
        };
        let at = self.position(&self.lists(cx)).unwrap_or(0) as isize;
        queue.update(cx, |queue, cx| queue.hold(&item, until, cx));
        self.selected = None;
        self.select(at, cx);
    }

    /// Asks which agent to validate the note or review comment moved to last with, and starts it.
    fn validate_current(
        &mut self,
        changes: &Entity<ChangesView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Made-up pull requests, the examples' or a sample's, aren't in the data the agent reads.
        if self
            .queue
            .as_ref()
            .is_some_and(|queue| queue.read(cx).made_up())
        {
            return self.say(
                t!("Comments are validated in your own window, not the examples'.").into_owned(),
                cx,
            );
        }
        let Some(item) = self.active_item(cx) else {
            return;
        };
        let Some((claim, verdict)) = changes.read(cx).claim(cx) else {
            return self.say(
                t!("Move to a note or a review comment first, with ] or [, to validate it.")
                    .into_owned(),
                cx,
            );
        };
        crate::validate::ask(item, claim, verdict, cx.entity().downgrade(), window, cx);
    }

    /// Does what a menu item or a shortcut named: the Commands that are this view's own, then the rest.
    fn run(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match name {
            "queue.description" => return self.show(Showing::Description, window, cx),
            "queue.checks" => return self.show(Showing::Checks, window, cx),
            // The checks step back to the description, as the changes do.
            "view.back"
                if self.changes.is_none() && self.checks && !self.in_preview && !self.full =>
            {
                return self.show(Showing::Description, window, cx);
            }
            // They're asked again with the rest.
            "queue.refresh" if self.changes.is_none() && self.checks => self.want_checks(cx),
            _ => {}
        }
        // With the changes open, the list's keys move through them, and Escape (or q) closes them.
        if let Some(changes) = self.changes.clone() {
            match name {
                // The changes have the window to themselves until the queue is asked for beside them, which is kept
                // for next time; asking again gives them the window back.
                "queue.toggle" => {
                    let beside = !(restore::queue_beside_changes(cx) && !restore::queue_hidden(cx));
                    restore::set_queue_beside_changes(beside, cx);
                    if beside {
                        restore::set_queue_hidden(false, cx);
                    }
                    return cx.notify();
                }
                // In the Log, the list's keys move through its commits.
                "queue.down" if changes.read(cx).log_shown() => {
                    return changes.update(cx, |changes, cx| changes.log_step(1, cx));
                }
                "queue.up" if changes.read(cx).log_shown() => {
                    return changes.update(cx, |changes, cx| changes.log_step(-1, cx));
                }
                "queue.down" => {
                    return changes.update(cx, |changes, cx| changes.step_change(true, cx));
                }
                "queue.up" => {
                    return changes.update(cx, |changes, cx| changes.step_change(false, cx));
                }
                // Comparing with the base, the files stepped through are those both have changed.
                "queue.next" if changes.read(cx).base_compare_shown() => {
                    return changes.update(cx, |changes, cx| changes.base_compare_step(1, cx));
                }
                "queue.previous" if changes.read(cx).base_compare_shown() => {
                    return changes.update(cx, |changes, cx| changes.base_compare_step(-1, cx));
                }
                "queue.next" => return changes.update(cx, |changes, cx| changes.step_file(1, cx)),
                "queue.previous" => {
                    return changes.update(cx, |changes, cx| changes.step_file(-1, cx));
                }
                // Cancel an inline custom conflict edit first before closing the changes.
                "view.back" if changes.read(cx).is_editing_conflict() => {
                    return changes
                        .update(cx, |changes, cx| changes.conflict_cancel_edit(window, cx));
                }
                // So is the Log, back to the changes.
                "view.back" if changes.read(cx).log_shown() => {
                    return changes.update(cx, |changes, cx| changes.toggle_log(window, cx));
                }
                // So is the comparison with the base, back to the changes.
                "view.back" if changes.read(cx).base_compare_shown() => {
                    return changes.update(cx, |changes, cx| changes.toggle_base_compare(cx));
                }
                // A tour's card is put away first, so Escape doesn't close the changes it's walking through.
                "view.back" if changes.read(cx).tour_shown() => {
                    return changes.update(cx, |changes, cx| changes.tour_hide(cx));
                }
                // So is a note's floating card.
                "view.back" if changes.read(cx).card_open(cx) => {
                    return changes.update(cx, |changes, cx| changes.close_card(cx));
                }
                "view.back" | "queue.changes" => return self.close_changes(window, cx),
                // Local Changes are read from the clone, so refreshing reads them again, not the forges.
                "queue.refresh" if local::is_local(&changes.read(cx).key()) => {
                    return changes.update(cx, |changes, cx| changes.reread(cx));
                }
                "changes.note" => {
                    return changes.update(cx, |changes, cx| changes.note_selected(window, cx));
                }
                "changes.ink" => return changes.update(cx, |changes, cx| changes.next_ink(cx)),
                "changes.next-note" => {
                    return changes.update(cx, |changes, cx| changes.step_note(true, cx));
                }
                "changes.previous-note" => {
                    return changes.update(cx, |changes, cx| changes.step_note(false, cx));
                }
                "changes.reply" => {
                    return changes.update(cx, |changes, cx| changes.reply_current(window, cx));
                }
                "changes.validate" => return self.validate_current(&changes, window, cx),
                "changes.edit-note" => {
                    return changes.update(cx, |changes, cx| changes.edit_current(window, cx));
                }
                "changes.resolve" => {
                    return changes.update(cx, |changes, cx| changes.resolve_current(cx));
                }
                "changes.delete-note" => {
                    return changes.update(cx, |changes, cx| changes.delete_current(cx));
                }
                "changes.ask" => {
                    let asking = changes.read(cx).asking(cx);
                    return self.ask_agent(asking, window, cx);
                }
                "changes.propose" => {
                    return changes.update(cx, |changes, cx| changes.propose_current(window, cx));
                }
                "changes.since" => {
                    return changes.update(cx, |changes, cx| changes.toggle_since(window, cx));
                }
                "changes.show-notes" => {
                    return changes
                        .update(cx, |changes, cx| changes.toggle_layer(Layer::Notes, cx));
                }
                "changes.show-forge" => {
                    return changes
                        .update(cx, |changes, cx| changes.toggle_layer(Layer::Forge, cx));
                }
                "changes.show-house" => {
                    return changes
                        .update(cx, |changes, cx| changes.toggle_layer(Layer::House, cx));
                }
                "changes.show-tour" => {
                    return changes.update(cx, |changes, cx| changes.toggle_layer(Layer::Tour, cx));
                }
                "changes.files" => {
                    return changes.update(cx, |changes, cx| changes.toggle_files(cx));
                }
                "changes.viewed" => {
                    return changes.update(cx, |changes, cx| changes.toggle_viewed(None, cx));
                }
                "changes.folder" => {
                    return changes.update(cx, |changes, cx| changes.fold_current(cx));
                }
                "changes.copy-path" => {
                    return changes.update(cx, |changes, cx| changes.copy_path(None, cx));
                }
                "changes.whole-files" => {
                    return changes.update(cx, |changes, cx| changes.toggle_whole_files(cx));
                }
                "changes.compare-base" => {
                    return changes.update(cx, |changes, cx| changes.toggle_base_compare(cx));
                }
                "changes.annotate" => {
                    return changes.update(cx, |changes, cx| changes.toggle_annotate(cx));
                }
                "changes.log" => {
                    return changes.update(cx, |changes, cx| changes.toggle_log(window, cx));
                }
                "changes.show-all" => {
                    return changes.update(cx, |changes, cx| changes.show_all_layers(cx));
                }
                "changes.tour" => return changes.update(cx, |changes, cx| changes.tour_next(cx)),
                "changes.tour-back" => {
                    return changes.update(cx, |changes, cx| changes.tour_back(cx));
                }
                "changes.tour-overview" => {
                    return changes.update(cx, |changes, cx| changes.tour_overview(cx));
                }
                "changes.tour-diagram" => {
                    return changes.update(cx, |changes, cx| changes.tour_diagram_action(cx));
                }
                "changes.tour-rebuild" => {
                    return changes
                        .update(cx, |changes, cx| changes.rebuild_tour_prompt(window, cx));
                }
                "changes.tour-end" => {
                    return changes.update(cx, |changes, cx| changes.tour_hide(cx));
                }
                "changes.promote" => {
                    return changes.update(cx, |changes, cx| changes.promote_current(cx));
                }
                "changes.review" => {
                    return changes.update(cx, |changes, cx| changes.review(window, cx));
                }
                "changes.post-review" => {
                    return changes.update(cx, |changes, cx| changes.post_review(window, cx));
                }
                "changes.cancel-note" => {
                    return changes.update(cx, |changes, cx| changes.cancel_note(window, cx));
                }
                "conflicts.next" => {
                    return changes
                        .update(cx, |changes, cx| changes.conflict_step(true, false, cx));
                }
                "conflicts.previous" => {
                    return changes
                        .update(cx, |changes, cx| changes.conflict_step(false, false, cx));
                }
                "conflicts.next-unresolved" => {
                    return changes.update(cx, |changes, cx| changes.conflict_step(true, true, cx));
                }
                "conflicts.previous-unresolved" => {
                    return changes
                        .update(cx, |changes, cx| changes.conflict_step(false, true, cx));
                }
                "conflicts.toggle-base" => {
                    return changes.update(cx, |changes, cx| changes.conflict_toggle_base(cx));
                }
                "conflicts.toggle-view" => {
                    return changes.update(cx, |changes, cx| changes.conflict_toggle_view(cx));
                }
                "conflicts.toggle-commit-diff" => {
                    return changes
                        .update(cx, |changes, cx| changes.conflict_toggle_commit_context(cx));
                }
                "conflicts.skip-commit" => {
                    return changes
                        .update(cx, |changes, cx| changes.conflict_skip_commit(window, cx));
                }
                "conflicts.accept-current" => {
                    return changes.update(cx, |changes, cx| {
                        changes.conflict_choose(
                            Some(gpui_kit::component::diff::DiffConflictResolution::Current),
                            window,
                            cx,
                        )
                    });
                }
                "conflicts.accept-incoming" => {
                    return changes.update(cx, |changes, cx| {
                        changes.conflict_choose(
                            Some(gpui_kit::component::diff::DiffConflictResolution::Incoming),
                            window,
                            cx,
                        )
                    });
                }
                "conflicts.accept-both" => {
                    return changes.update(cx, |changes, cx| {
                        changes.conflict_choose(
                            Some(gpui_kit::component::diff::DiffConflictResolution::Both),
                            window,
                            cx,
                        )
                    });
                }
                "conflicts.undo" => {
                    return changes
                        .update(cx, |changes, cx| changes.conflict_choose(None, window, cx));
                }
                "conflicts.edit" => {
                    return changes.update(cx, |changes, cx| {
                        changes.conflict_start_edit(None, None, window, cx)
                    });
                }
                "conflicts.apply-edit" => {
                    return changes
                        .update(cx, |changes, cx| changes.conflict_apply_edit(window, cx));
                }
                "conflicts.cancel-edit" => {
                    return changes
                        .update(cx, |changes, cx| changes.conflict_cancel_edit(window, cx));
                }
                "conflicts.apply-proposal" => {
                    return changes.update(cx, |changes, cx| {
                        changes.conflict_apply_proposal(None, window, cx)
                    });
                }
                "conflicts.apply-all-proposals" => {
                    return changes.update(cx, |changes, cx| {
                        changes.conflict_apply_all_proposals(window, cx)
                    });
                }
                "conflicts.plan" => {
                    return changes.update(cx, |changes, cx| changes.conflict_toggle_plan(cx));
                }
                "conflicts.stage-file" => {
                    return changes.update(cx, |changes, cx| {
                        changes.conflict_stage_file(None, window, cx)
                    });
                }
                "conflicts.continue" => {
                    return changes.update(cx, |changes, cx| changes.conflict_continue(window, cx));
                }
                "conflicts.abort" => {
                    return changes.update(cx, |changes, cx| changes.conflict_abort(window, cx));
                }
                "conflicts.ask" => {
                    let topic = changes.read(cx).conflict_topic();
                    if let Some(prompt) = changes.read(cx).conflict_ask_hunk_prompt(None) {
                        self.reply_to_agent(
                            &Replied {
                                pull: topic,
                                message: prompt,
                                show_panel: true,
                            },
                            window,
                            cx,
                        );
                    }
                    return;
                }
                "conflicts.ask-all" => {
                    let topic = changes.read(cx).conflict_topic();
                    if let Some(prompt) = changes.read(cx).conflict_ask_all_prompt() {
                        self.reply_to_agent(
                            &Replied {
                                pull: topic,
                                message: prompt,
                                show_panel: true,
                            },
                            window,
                            cx,
                        );
                    }
                    return;
                }
                _ => {}
            }
        }
        // In the preview, the list's keys scroll it, and Escape (or q) steps back out.
        if self.in_preview || self.full {
            match name {
                "queue.down" => return self.scroll_preview(PREVIEW_LINE, cx),
                "queue.up" => return self.scroll_preview(-PREVIEW_LINE, cx),
                "queue.top" => return self.scroll_preview(f32::MIN, cx),
                "queue.bottom" => return self.scroll_preview(f32::MAX, cx),
                "view.back" => {
                    if self.full {
                        self.full = false;
                    }
                    self.in_preview = false;
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        match name {
            "app.palette" => self.open_palette(window, cx),
            // Nothing left to step back from: Escape stays put, rather than hiding the app as it once did.
            "view.back" => {}
            "tab.next" => self.step_tab(1, window, cx),
            "tab.previous" => self.step_tab(-1, window, cx),
            "tab.keep" => {
                // The selected row, which the middle column shows, gets a tab of its own.
                if !self.preview && self.selected.is_some() {
                    self.preview = true;
                }
                self.follow_tab(None, window, cx);
                self.keep_active(cx);
            }
            // ⌘W closes the tab showing, and the window once there are none; Close Window (⇧⌘W) always the window.
            "tab.close" if self.active.is_some() => {
                if let Some(at) = self.active {
                    self.close_tab(at, window, cx);
                }
            }
            "tab.close" => {
                commands::run("file.close", window, cx);
            }
            "agent.toggle" => self.toggle_agent(window, cx),
            "ask.review" => self.ask_prompt(name, window, cx),
            "ask.summary" => self.ask_prompt(name, window, cx),
            "ask.risks" => self.ask_prompt(name, window, cx),
            "ask.tests" => self.ask_prompt(name, window, cx),
            "ask.since" => self.ask_prompt(name, window, cx),
            "ask.house" => self.ask_prompt(name, window, cx),
            "ask.answers" => self.ask_prompt(name, window, cx),
            "ask.tour" => self.ask_for_tour(window, cx),
            "ask.triage" => self.ask_prompt(name, window, cx),
            "ask.specialists" => self.review_with_specialists(cx),
            "ask.stop-specialists" => self.stop_specialists(cx),
            "ask.own-1" => self.ask_prompt(name, window, cx),
            "ask.own-2" => self.ask_prompt(name, window, cx),
            "ask.own-3" => self.ask_prompt(name, window, cx),
            "ask.own-4" => self.ask_prompt(name, window, cx),
            "ask.own-5" => self.ask_prompt(name, window, cx),
            "ask.own-6" => self.ask_prompt(name, window, cx),
            "ask.own-7" => self.ask_prompt(name, window, cx),
            "ask.own-8" => self.ask_prompt(name, window, cx),
            "ask.own-9" => self.ask_prompt(name, window, cx),
            "queue.changes" => self.open_changes(window, cx),
            "local.open" => self.pick_local(window, cx),
            "open.with-1" => self.run_open_with(name, cx),
            "open.with-2" => self.run_open_with(name, cx),
            "open.with-3" => self.run_open_with(name, cx),
            "open.with-4" => self.run_open_with(name, cx),
            "open.with-5" => self.run_open_with(name, cx),
            "open.with-6" => self.run_open_with(name, cx),
            "open.with-7" => self.run_open_with(name, cx),
            "open.with-8" => self.run_open_with(name, cx),
            "open.with-9" => self.run_open_with(name, cx),
            "queue.pick" => self.pick_pull(window, cx),
            "changes.tour" => self.start_pull_tour(window, cx),
            "changes.tour-rebuild" => self.rebuild_pull_tour(window, cx),
            // Notes are written on the changes, so without them open these do nothing.
            "changes.note"
            | "changes.ink"
            | "changes.cancel-note"
            | "changes.next-note"
            | "changes.previous-note"
            | "changes.reply"
            | "changes.validate"
            | "changes.resolve"
            | "changes.delete-note"
            | "changes.promote"
            | "changes.since"
            | "changes.show-notes"
            | "changes.show-forge"
            | "changes.show-house"
            | "changes.show-tour"
            | "changes.show-all"
            | "changes.tour-back"
            | "changes.tour-diagram"
            | "changes.tour-overview"
            | "changes.tour-end"
            | "changes.propose"
            | "changes.review"
            | "changes.post-review"
            | "changes.viewed"
            | "changes.folder"
            | "changes.copy-path"
            | "changes.whole-files"
            | "changes.compare-base"
            | "changes.annotate"
            | "changes.log"
            | "conflicts.next"
            | "conflicts.previous"
            | "conflicts.next-unresolved"
            | "conflicts.previous-unresolved"
            | "conflicts.toggle-base"
            | "conflicts.toggle-view"
            | "conflicts.toggle-commit-diff"
            | "conflicts.skip-commit"
            | "conflicts.accept-current"
            | "conflicts.accept-incoming"
            | "conflicts.accept-both"
            | "conflicts.edit"
            | "conflicts.undo"
            | "conflicts.ask"
            | "conflicts.ask-all"
            | "conflicts.apply-proposal"
            | "conflicts.apply-all-proposals"
            | "conflicts.plan"
            | "conflicts.stage-file"
            | "conflicts.continue"
            | "conflicts.abort"
            | "conflicts.apply-edit"
            | "conflicts.cancel-edit" => {}
            // Without the changes, there's nothing selected to ask about, so it's the panel alone.
            "changes.ask" => self.toggle_agent(window, cx),
            "agent.float" => {
                let floating = !settings::current(cx).agent_floating;
                settings::set_agent_floating(floating, window, cx);
                self.agent_leaving = false;
            }
            // Kept for every pull request's changes, as the split is.
            "changes.whitespace" => {
                let hidden = !restore::whitespace_hidden(cx);
                restore::set_whitespace_hidden(hidden, cx);
                if let Some(changes) = &self.changes {
                    changes.update(cx, |changes, cx| changes.redisplay(cx));
                }
                self.say(
                    if hidden {
                        t!("Changes to whitespace alone are hidden.")
                    } else {
                        t!("Changes to whitespace are shown.")
                    }
                    .into_owned(),
                    cx,
                );
            }
            "changes.split" => {
                self.split = !self.split;
                let split = self.split;
                if let Some(changes) = &self.changes {
                    changes.update(cx, |changes, cx| changes.set_split(split, cx));
                }
            }
            "agent.leave" => self.focus.focus(window, cx),
            "agent.stop" => self.with_agent(cx, |panel, cx| panel.stop(cx)),
            "agent.new" => self.with_agent(cx, |panel, cx| panel.clear(cx)),
            "queue.next" => self.step(1, cx),
            "queue.previous" => self.step(-1, cx),
            "queue.switch-pane" => {
                if !self.preview {
                    self.preview = true;
                    self.in_preview = true;
                } else {
                    self.in_preview = !self.in_preview;
                }
                if self.selected.is_none() {
                    self.select(0, cx);
                }
                self.engaged |= self.in_preview;
                cx.notify();
            }
            "queue.full" => {
                self.full = !self.full;
                self.in_preview = self.full;
                if self.full {
                    if self.selected.is_none() {
                        self.select(0, cx);
                    }
                    self.engaged = true;
                    self.preview_scroll.set_offset(point(px(0.), px(0.)));
                }
                cx.notify();
            }
            "queue.down" => self.step(1, cx),
            "queue.up" => self.step(-1, cx),
            "queue.top" => self.select(0, cx),
            "queue.bottom" => self.select(isize::MAX, cx),
            "queue.open" => {
                if let Some(item) = self.target_item(cx) {
                    cx.open_url(&item.pull.url);
                    self.look_now(cx);
                }
            }
            "queue.mark-waiting" => self.toggle_mark("waiting-for-author", cx),
            "queue.mark-waiting-review" => self.toggle_mark("waiting-on-review", cx),
            "queue.mark-blocked" => self.toggle_mark("blocked", cx),
            "queue.mark-testing" => self.toggle_mark("needs-testing", cx),
            "queue.mark-reviewed" => self.toggle_mark("reviewed", cx),
            "queue.mark-other" => self.ask_mark(window, cx),
            "queue.unmark" => self.unmark_all(cx),
            "app.leader" => {
                self.leader.open();
                cx.notify();
            }
            "stack.open" => {
                if let Some((_, url)) = self.target_item(cx).and_then(|item| item.stack?.github) {
                    cx.open_url(&url);
                } else {
                    self.say(t!("GitHub keeps no stack for this one.").into_owned(), cx);
                }
            }
            "stack.link" => self.copy_stack_command(false, cx),
            "stack.merge" => self.copy_stack_command(true, cx),
            "queue.repo" => {
                if let Some(item) = self.target_item(cx) {
                    cx.open_url(&item.pull.repo_url());
                }
            }
            "queue.bots" => {
                self.show_bots = !self.show_bots;
                cx.notify();
            }
            "queue.copy" => {
                if let Some(item) = self.target_item(cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(item.pull.url));
                }
            }
            "queue.copy-branch" => {
                if let Some(item) = self.target_item(cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(item.pull.branch.clone()));
                    self.say(
                        t!("Copied “%{branch}”.", branch = item.pull.branch).into_owned(),
                        cx,
                    );
                }
            }
            "queue.snooze-later" => self.hold(Some(SnoozeFor::Later), cx),
            "queue.snooze-tomorrow" => self.hold(Some(SnoozeFor::Tomorrow), cx),
            "queue.snooze-monday" => self.hold(Some(SnoozeFor::Monday), cx),
            "queue.dismiss" => self.hold(None, cx),
            "queue.snooze-until" => self.ask_until(Until::Snooze, window, cx),
            "queue.exclude-until" => self.ask_until(Until::Exclude, window, cx),
            "queue.exclude-day" => self.exclude(ExcludeFor::Day, cx),
            "queue.exclude-week" => self.exclude(ExcludeFor::Week, cx),
            "queue.exclude-month" => self.exclude(ExcludeFor::Month, cx),
            "queue.exclude-good" => self.exclude(ExcludeFor::Good, cx),
            "view.group-repo" => {
                let on = !settings::current(cx).group_by_repo;
                settings::set_group_by_repo(on, window, cx);
                self.selected = None;
            }
            "view.sidebar" => {
                let hidden = !restore::sidebar_hidden(cx);
                restore::set_sidebar_hidden(hidden, cx);
                cx.notify();
            }
            "place.all" => self.show_filters(Place::All.filters(), window, cx),
            "place.review" => self.show_filters(Place::Review.filters(), window, cx),
            "place.team" => self.show_filters(Place::Team.filters(), window, cx),
            "place.mine" => self.show_filters(Place::Mine.filters(), window, cx),
            "place.following" => self.show_filters(Place::Following.filters(), window, cx),
            "place.picked" => self.show_filters(Place::Picked.filters(), window, cx),
            "queue.toggle" => {
                let hidden = !restore::queue_hidden(cx);
                restore::set_queue_hidden(hidden, cx);
                // Without the queue, something has to be shown in its place.
                if hidden && self.selected.is_some() {
                    self.preview = true;
                }
                cx.notify();
            }
            "queue.preview" => {
                // With nothing selected, the first row is shown in the middle, which shows nothing until then; once
                // one is, Return puts the middle away, giving the queue the window, and brings it back.
                if self.selected.is_none() {
                    self.preview = true;
                    self.select(0, cx);
                } else {
                    self.preview = !self.preview;
                    self.in_preview &= self.preview;
                }
                self.engaged |= self.preview;
                cx.notify();
            }
            "queue.filter" => {
                let filter = self.filter.clone();
                filter.update(cx, |bar, cx| bar.focus(window, cx));
            }
            "search.save" => {
                let query = self.filter.read(cx).filters().query();
                if query.is_empty() {
                    self.say(
                        t!("Filter the lists first, then save that.").into_owned(),
                        cx,
                    );
                } else {
                    searches::save(query, window, cx);
                }
            }
            "search.jump" => {
                if settings::current(cx).searches.is_empty() {
                    self.say(
                        t!("No saved searches yet: filter the lists, then save that.").into_owned(),
                        cx,
                    );
                } else {
                    let view = cx.entity().downgrade();
                    searches::pick(window, cx, move |index, window, cx| {
                        let _ = view.update(cx, |view, cx| view.show_search(index, window, cx));
                    });
                }
            }
            "search.1" => self.show_search(0, window, cx),
            "search.2" => self.show_search(1, window, cx),
            "search.3" => self.show_search(2, window, cx),
            "search.4" => self.show_search(3, window, cx),
            "search.5" => self.show_search(4, window, cx),
            "search.6" => self.show_search(5, window, cx),
            "search.7" => self.show_search(6, window, cx),
            "search.8" => self.show_search(7, window, cx),
            "search.9" => self.show_search(8, window, cx),
            "queue.preview-down" => self.scroll_preview(PREVIEW_STEP, cx),
            "queue.preview-up" => self.scroll_preview(-PREVIEW_STEP, cx),
            "queue.refresh-one" => self.refresh_one(cx),
            "pull.close" => self.pull_action(name, window, cx),
            "pull.reopen" => self.pull_action(name, window, cx),
            "pull.comment" => self.pull_action(name, window, cx),
            "pull.approve" => self.pull_action(name, window, cx),
            "pull.request-changes" => self.pull_action(name, window, cx),
            "pull.squash" => self.pull_action(name, window, cx),
            "pull.merge" => self.pull_action(name, window, cx),
            "pull.rebase" => self.pull_action(name, window, cx),
            "pull.auto-merge" => self.pull_action(name, window, cx),
            "pull.update-branch" => self.pull_action(name, window, cx),
            "pull.ready" => self.pull_action(name, window, cx),
            "pull.draft" => self.pull_action(name, window, cx),
            "pull.reviewers" => self.pull_action(name, window, cx),
            "pull.label" => self.pull_action(name, window, cx),
            "pull.unlabel" => self.pull_action(name, window, cx),
            "pull.resolve-conflicts" => self.resolve_pull_conflicts(window, cx),

            "queue.refresh" if self.examples(cx) => {
                self.say(
                    t!("These are made up, so there's nothing to refresh.").into_owned(),
                    cx,
                );
            }
            "queue.undo" => {
                if let Some(queue) = self.queue.clone() {
                    queue.update(cx, |queue, cx| queue.undo(cx));
                }
            }
            _ => {
                let ran = commands::run(name, window, cx);
                debug_assert!(ran || !COMMANDS.contains(&name), "{name} has no case here");
            }
        }
        self.want_talk(cx);
        self.follow_reading(cx);
    }

    /// Notes the pull request you were reading as seen once you've moved on from it, or closed the preview.
    fn follow_reading(&mut self, cx: &mut Context<Self>) {
        let reading = (self.engaged
            && self.selected.is_some()
            && (self.preview || self.full || self.changes.is_some()))
        .then(|| self.selected_item(cx))
        .flatten()
        .map(|item| item.pull.key());
        if reading == self.looking {
            return;
        }
        if let (Some(left), Some(queue)) = (self.looking.take(), self.queue.clone()) {
            queue.update(cx, |queue, cx| queue.look(&left, cx));
        }
        self.looking = reading;
    }

    /// Opens the command palette with the pull requests in the lists under `#`.
    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let listen: palette::Listener = Rc::new(move |palette, event, window, cx| {
            let _ = view.update(cx, |view, cx| {
                view.heard_palette(palette, event, window, cx)
            });
        });
        let source = palette::pull_source(self.palette_pulls(cx));
        palette::open(window, cx, Some((source, listen)));
    }

    /// The pull requests in the lists, in their order, each with its repository, number and list beside it so
    /// typing any of them finds it.
    fn palette_pulls(&self, cx: &App) -> Vec<PaletteCommand<Target>> {
        let lists = self.lists(cx);
        Section::ALL
            .into_iter()
            .flat_map(|section| {
                lists.section(section).iter().map(move |item| {
                    let pull = &item.pull;
                    let group = format!("{}#{} · {}", pull.repo, pull.number, t!(section.title()));
                    PaletteCommand::new(pull.title.clone(), Target::Pull(pull.key())).group(group)
                })
            })
            .collect()
    }

    /// Does what was asked of a pull request in the palette: choosing one selects it, and a key runs its Command on
    /// it while the selection stays where it was.
    fn heard_palette(
        &mut self,
        palette: &Entity<Palette>,
        event: &PaletteEvent<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PaletteEvent::Run(Target::Pull(key)) => {
                if self.changes.is_some() {
                    self.close_changes(window, cx);
                }
                let rows: Vec<String> = self.lists(cx).rows().map(|item| item.pull.key()).collect();
                if let Some(at) = rows.iter().position(|row| row == key) {
                    self.select(at as isize, cx);
                }
                self.in_preview = false;
                self.focus.focus(window, cx);
            }
            PaletteEvent::Key {
                action,
                command: Some(Target::Pull(key)),
            } => {
                let Some(&name) = COMMANDS.iter().find(|name| *name == action) else {
                    return;
                };
                let was = self.selected.replace(key.clone());
                self.palette_target = Some(key.clone());
                self.run(name, window, cx);
                self.palette_target = None;
                if was.as_ref() != Some(key) {
                    self.selected = was;
                }
                let notice = match name {
                    "queue.copy" => Some(t!("Copied the link.")),
                    "queue.snooze-later" => Some(t!("Snoozed for 3 hours.")),
                    "queue.dismiss" => Some(t!("Dismissed.")),
                    _ => None,
                };
                let pulls = self.palette_pulls(cx);
                palette.update(cx, |palette, cx| {
                    palette.set_commands(pulls, cx);
                    palette.set_notice(notice.map(|notice| notice.into_owned()), cx);
                });
                cx.notify();
            }
            PaletteEvent::Key { command: None, .. } => palette.update(cx, |palette, cx| {
                palette.set_notice(Some(t!("No pull request matches.").into_owned()), cx);
            }),
            PaletteEvent::Moved(target) => {
                let preview = match target {
                    Some(Target::Pull(key)) => self
                        .lists(cx)
                        .rows()
                        .find(|item| item.pull.key() == *key)
                        .map(palette_preview)
                        .unwrap_or_default(),
                    _ => vec![],
                };
                palette.update(cx, |palette, cx| palette.set_preview(preview, cx));
            }
            _ => {}
        }
    }

    /// Filters the lists as the Saved Search at `index` does, and goes back to them.
    fn show_search(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = settings::current(cx).searches.get(index).cloned() else {
            return self.say(
                t!("There's no saved search %{number}.", number = index + 1).into_owned(),
                cx,
            );
        };
        let filters = Filters::from_query(&search.query, &redpen_core::filter_kinds());
        self.show_filters(filters, window, cx);
        self.say(search.name, cx);
    }

    /// Filters the lists with `filters`, as a place or a Saved Search does, and goes back to them.
    fn show_filters(&mut self, filters: Filters, window: &mut Window, cx: &mut Context<Self>) {
        // The bar says nothing back when it's set, so the lists are narrowed here, and the sidebar told.
        self.filter
            .update(cx, |bar, cx| bar.set_filters(filters.clone(), window, cx));
        self.saved
            .update(cx, |saved, cx| saved.show_filters(&filters, cx));
        self.narrow = Narrow::from_filters(&filters);
        self.selected = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn say(&mut self, said: String, cx: &mut Context<Self>) {
        self.said = Some(said);
        self.said_error = false;
        cx.notify();
    }

    fn say_error(&mut self, said: String, cx: &mut Context<Self>) {
        self.said = Some(said);
        self.said_error = true;
        cx.notify();
    }

    /// A key while the leader menu is open: on through its groups, back with Backspace, away with Escape.
    fn leader_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.leader.is_open() {
            return;
        }
        cx.stop_propagation();
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => self.leader.close(),
            "backspace" => {
                if !self.leader.back() {
                    self.leader.close();
                }
            }
            _ => {
                let typed = keystroke
                    .key_char
                    .clone()
                    .unwrap_or_else(|| keystroke.key.clone());
                let mut chars = typed.chars();
                if let (Some(key), None) = (chars.next(), chars.next())
                    && let Press::Run(name) = self.leader.press(key)
                {
                    // A Command is a static name; the leader's are all in COMMANDS.
                    if let Some(name) = COMMANDS.iter().find(|command| **command == name) {
                        self.run(name, window, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    /// Copies the `gh stack` command for the selected pull request's stack: `link` to make GitHub keep a stack the
    /// branches make, or `merge` to merge GitHub's stack up to here. Copied, not run: it wants a clone to run in.
    fn copy_stack_command(&mut self, merge: bool, cx: &mut Context<Self>) {
        let Some(item) = self.target_item(cx) else {
            return;
        };
        let Some(stack) = item.stack.clone() else {
            return self.say(t!("This one isn't in a stack.").into_owned(), cx);
        };
        let pull = &item.pull;
        let command = if merge {
            if stack.github.is_none() {
                return self.say(
                    t!("GitHub keeps no stack for this one: copy gh stack link first (Space s l).")
                        .into_owned(),
                    cx,
                );
            }
            format!("gh stack merge {}", pull.number)
        } else {
            let base = pull
                .url
                .rsplit_once("/pull/")
                .map_or(pull.url.as_str(), |(base, _)| base);
            let urls: Vec<String> = stack
                .numbers
                .iter()
                .filter(|number| !stack.merged.contains(number))
                .map(|number| format!("{base}/pull/{number}"))
                .collect();
            format!("gh stack link {}", urls.join(" "))
        };
        cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
        self.say(
            t!(
                "Copied `%{command}`: run it in a clone of %{repo}.",
                command = command,
                repo = pull.repo
            )
            .into_owned(),
            cx,
        );
    }

    /// Puts `mark` on the selected pull request, or takes it off if it's on already.
    fn toggle_mark(&mut self, mark: &str, cx: &mut Context<Self>) {
        if let (Some(item), Some(queue)) = (self.target_item(cx), self.queue.clone()) {
            queue.update(cx, |queue, cx| {
                queue.toggle_mark(&item.pull.key(), mark, cx)
            });
        }
    }

    /// Takes every mark off the selected pull request.
    fn unmark_all(&mut self, cx: &mut Context<Self>) {
        if let (Some(item), Some(queue)) = (self.target_item(cx), self.queue.clone()) {
            queue.update(cx, |queue, cx| queue.unmark_all(&item.pull.key(), cx));
        }
    }

    /// Asks for a word of your own to mark the selected pull request with.
    fn ask_mark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(item), Some(queue)) = (self.target_item(cx), self.queue.clone()) else {
            return;
        };
        let used = queue
            .read(cx)
            .lists
            .marks()
            .into_iter()
            .map(|(mark, _)| mark)
            .collect();
        let key = item.pull.key();
        marks::ask(item.marks, used, window, cx, move |mark, _, cx| {
            queue.update(cx, |queue, cx| queue.toggle_mark(&key, &mark, cx));
        });
    }

    /// Notes the selected pull request as seen now, as on opening it in the browser.
    fn look_now(&mut self, cx: &mut Context<Self>) {
        if let (Some(item), Some(queue)) = (self.target_item(cx), self.queue.clone()) {
            queue.update(cx, |queue, cx| queue.look(&item.pull.key(), cx));
        }
    }

    /// With the preview showing, asks for what's been said on the selected pull request.
    fn want_talk(&self, cx: &mut Context<Self>) {
        if !(self.preview || self.full) {
            return;
        }
        if let (Some(item), Some(queue)) = (self.target_item(cx), self.queue.clone()) {
            queue.update(cx, |queue, cx| queue.want_talk(&item.pull, cx));
        }
    }

    /// What's been said on `item`, a comment at a time.
    fn conversation(&self, item: &Item, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let talk = self
            .queue
            .as_ref()
            .and_then(|queue| queue.read(cx).talk(&item.pull).cloned());
        let comments = match talk {
            None | Some(Talk::Loading) => {
                return h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(Spinner::new().small())
                    .child(t!("Loading the conversation…").into_owned())
                    .into_any_element();
            }
            Some(Talk::Failed(error)) => {
                return Alert::error("conversation-failed", error)
                    .title(t!("Couldn’t load the conversation").into_owned())
                    .into_any_element();
            }
            Some(Talk::Loaded(comments)) => comments,
        };
        let bots = comments.iter().filter(|comment| comment.bot).count();
        let comments: Vec<_> = comments
            .into_iter()
            .filter(|comment| self.show_bots || !comment.bot)
            .collect();
        let key = item.pull.key();
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .text_color(theme.muted_foreground)
                    .child(if comments.is_empty() && bots == 0 {
                        t!("No comments yet").into_owned()
                    } else {
                        format!("{} · {}", t!("Conversation"), comments.len())
                    }),
            )
            .when(bots > 0, |this| {
                let said = if self.show_bots {
                    t!("%{count} from bots shown · Hide", count = bots)
                } else {
                    t!("%{count} from bots hidden · Show", count = bots)
                };
                this.child(
                    h_flex().child(
                        crate::changes::Hinted {
                            button: gpui_kit::component::button::Button::new("toggle-bots")
                                .ghost()
                                .xsmall()
                                .label(said.into_owned()),
                            id: ElementId::from("toggle-bots-hint"),
                            title: t!("Bots' Comments").into_owned(),
                            detail: t!("Shows or hides what bots wrote.").into_owned(),
                            key: Some("b"),
                        }
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(RunAction { name: "queue.bots" }), cx);
                        }),
                    ),
                )
            })
            .children(comments.into_iter().enumerate().map(|(index, comment)| {
                let said = match &comment.kind {
                    CommentKind::Reply => String::new(),
                    CommentKind::Review(Verdict::Approved) => t!("approved").into_owned(),
                    CommentKind::Review(Verdict::ChangesRequested) => {
                        t!("requested changes").into_owned()
                    }
                    CommentKind::Review(Verdict::Commented) => t!("reviewed").into_owned(),
                    CommentKind::Inline { path, line, .. } => match line {
                        Some(line) => format!("{} {path}:{line}", t!("on")),
                        None => format!("{} {path}", t!("on")),
                    },
                };
                let accent = match comment.kind {
                    CommentKind::Review(Verdict::Approved) => theme.success,
                    CommentKind::Review(Verdict::ChangesRequested) => theme.danger,
                    _ => theme.border,
                };
                let body = comment.body.trim().to_string();
                v_flex()
                    .gap_1()
                    .pl_3()
                    .border_l_2()
                    .border_color(accent)
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(div().font_semibold().child(comment.author.clone()))
                            .when(!said.is_empty(), |header| {
                                header.child(div().text_color(theme.muted_foreground).child(said))
                            })
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child(age(comment.at)),
                            ),
                    )
                    .when(!body.is_empty(), |comment| {
                        comment.child(
                            TextView::markdown(
                                SharedString::from(format!("{key} comment {index}")),
                                body,
                            )
                            .selectable(true),
                        )
                    })
            }))
            .into_any_element()
    }

    /// Scrolls the preview by `by` points, down for more, keeping within the description.
    fn scroll_preview(&mut self, by: f32, cx: &mut Context<Self>) {
        if !(self.preview || self.full) {
            return;
        }
        let offset = self.preview_scroll.offset();
        let bottom = -self.preview_scroll.max_offset().y;
        let mut y = offset.y - px(by);
        if y < bottom {
            y = bottom;
        }
        if y > px(0.) {
            y = px(0.);
        }
        self.preview_scroll.set_offset(point(offset.x, y));
        self.engaged = true;
        cx.notify();
    }

    /// The pill segmented switch centered in the Detail toolbar between Description, Changes, and Checks.
    fn switcher(&self, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let showing = self.showing();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        // The checks' tab says how they stand before it's chosen, by shape and colour as the row's lane does.
        let checks = match item.pull.checks {
            Checks::Failing => (IconName::CircleX, theme.danger),
            Checks::Pending => (IconName::Clock, theme.warning),
            Checks::Passing => (IconName::CircleCheck, theme.success),
            Checks::None => (IconName::ListChecks, muted),
        };
        // How many files it changes, once its diff has been fetched; it isn't fetched for the count alone.
        let files =
            self.queue
                .as_ref()
                .and_then(|queue| match queue.read(cx).patch(&item.pull)? {
                    queue::Patch::Loaded(text) => Some(files_in(text)),
                    _ => None,
                });
        let segments = Showing::ALL.into_iter().enumerate().map(|(at, each)| {
            let active = each == showing;
            let (icon, color) = match each {
                Showing::Description => (
                    IconName::FileText,
                    if active {
                        theme.tab_active_foreground
                    } else {
                        muted
                    },
                ),
                Showing::Changes => (
                    IconName::Diff,
                    if active {
                        theme.tab_active_foreground
                    } else {
                        muted
                    },
                ),
                Showing::Checks => checks,
            };
            h_flex()
                .id(("showing-segment", at))
                .items_center()
                .gap_1p5()
                .px_3()
                .py_1()
                .rounded_full()
                .text_xs()
                .font_medium()
                .when_else(
                    active,
                    |seg| {
                        seg.bg(theme.tab_active)
                            .text_color(theme.tab_active_foreground)
                            .border_1()
                            .border_color(shell::hairline(theme))
                            .shadow_xs()
                    },
                    |seg| {
                        seg.border_1()
                            .border_color(gpui_kit::transparent_black())
                            .text_color(muted)
                            .hover(|seg| seg.text_color(theme.foreground))
                    },
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show(each, window, cx);
                }))
                .child(Icon::new(icon).xsmall().text_color(color))
                .child(each.label())
                .when_some(files.filter(|_| each == Showing::Changes), |seg, count| {
                    seg.child(
                        div()
                            .text_xs()
                            .text_color(if active {
                                theme.tab_active_foreground.opacity(0.75)
                            } else {
                                muted
                            })
                            .child(count.to_string()),
                    )
                })
        });
        h_flex()
            .debug_selector(|| "switcher".into())
            .tour_target("switcher")
            .items_center()
            .p(px(3.))
            .gap_0p5()
            .rounded_full()
            .bg(theme.tab_bar_segmented)
            .border_1()
            .border_color(shell::hairline(theme))
            .children(segments)
            .into_any_element()
    }

    /// The checks on the pull request's head commit, each as its Forge reports it, failing ones first.
    fn checks_pane(&self, item: &Item, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let pull = &item.pull;
        let list = self
            .queue
            .as_ref()
            .and_then(|queue| queue.read(cx).checks(pull).cloned());
        let asking = list.as_ref().is_none_or(|list| list.asking);
        let got = list.and_then(|list| list.got);
        // Asked again each time they're shown, with what was had kept meanwhile, so a spinner beside it says so.
        let refreshing = asking && got.is_some();
        let body = match got {
            None => h_flex()
                .gap_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(Spinner::new().small())
                .child(t!("Asking for the checks…").into_owned())
                .into_any_element(),
            Some(Err(error)) => Alert::error("checks-failed", error)
                .title(t!("The checks couldn't be had").into_owned())
                .into_any_element(),
            // Nothing ran: said in the middle, with the commit it's about and where to look or ask again.
            Some(Ok(checks)) if checks.is_empty() => v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .pb_8()
                .child(
                    Empty::new()
                        .flex_none()
                        .border_0()
                        .header(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .with_variant(EmptyMediaVariant::Icon)
                                        .child(Icon::new(IconName::ListChecks)),
                                )
                                .title(EmptyTitle::new().child(t!("No checks").into_owned()))
                                .description(
                                    EmptyDescription::new().child(
                                        t!(
                                            "Nothing has run on its latest commit, %{head}.",
                                            head = short_head(&pull.head)
                                        )
                                        .into_owned(),
                                    ),
                                ),
                        )
                        .content(
                            EmptyContent::new().child(
                                h_flex()
                                    .gap_2()
                                    .child(command_button(
                                        "checks-again",
                                        t!("Check Again"),
                                        "queue.refresh",
                                    ))
                                    .child(command_button(
                                        "checks-browser",
                                        t!("Open in Browser"),
                                        "queue.open",
                                    )),
                            ),
                        ),
                )
                .into_any_element(),
            Some(Ok(checks)) => v_flex()
                .rounded_lg()
                .bg(shell::recessed_colour(theme))
                .border_1()
                .border_color(shell::hairline(theme))
                .children(checks.into_iter().enumerate().map(|(at, check)| {
                    let (icon, color) = match check.state {
                        Checks::Failing => (IconName::CircleX, theme.danger),
                        Checks::Pending => (IconName::Clock, theme.warning),
                        Checks::Passing | Checks::None => (IconName::CircleCheck, theme.success),
                    };
                    let output = check
                        .output
                        .lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                        .map(str::to_string);
                    h_flex()
                        .id(("check", at))
                        .items_start()
                        .gap_2p5()
                        .px_3p5()
                        .py_2p5()
                        .when(at > 0, |row| {
                            row.border_t_1().border_color(shell::hairline(theme))
                        })
                        .child(
                            Icon::new(icon)
                                .small()
                                .text_color(color)
                                .mt(rems(0.15))
                                .flex_none(),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .text_sm()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .font_medium()
                                                .child(check.name.clone()),
                                        )
                                        .child(
                                            match check.state {
                                                Checks::Failing => Tag::danger(),
                                                Checks::Pending => Tag::warning(),
                                                Checks::Passing => Tag::success(),
                                                Checks::None => Tag::secondary(),
                                            }
                                            .outline()
                                            .rounded_full()
                                            .flex_none()
                                            .child(check.said.replace('_', " ")),
                                        ),
                                )
                                .when_some(output, |text, output| {
                                    text.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .line_clamp(2)
                                            .child(output),
                                    )
                                }),
                        )
                        // Where it ran, on the Forge or its CI, as the pull request's own address opens it.
                        .when_some(check.url, |row, url| {
                            row.child(
                                div()
                                    .id(("check-link", at))
                                    .flex_none()
                                    .text_sm()
                                    .text_color(theme.link)
                                    .cursor_pointer()
                                    .hover(|link| link.underline())
                                    .on_click(move |_, _, cx| cx.open_url(&url))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(t!("Details").into_owned())
                                    .child(Icon::new(IconName::ExternalLink).xsmall()),
                            )
                        })
                }))
                .into_any_element(),
        };
        v_flex()
            .id("checks")
            .debug_selector(|| "checks".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .px_6()
            .py_5()
            .gap_3()
            .overflow_y_scroll()
            .track_scroll(&self.preview_scroll)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_lg()
                            .font_semibold()
                            .child(pull.title.clone()),
                    )
                    .when(refreshing, |heading| heading.child(Spinner::new().small())),
            )
            .child(
                div().text_sm().text_color(theme.muted_foreground).child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .flex_wrap()
                        .child(format!("{}#{} ·", pull.repo, pull.number))
                        // A commit is code, so it's set as the branch names are.
                        .child(shell::code_chip(short_head(&pull.head).to_string(), cx)),
                ),
            )
            .child(body)
            .into_any_element()
    }

    /// The selected pull request in full: who's said what, its checks, and its description.
    fn preview_pane(
        &self,
        item: &Item,
        full: bool,
        rem: Pixels,
        view: WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let pull = &item.pull;
        let fact_of = |label: String, value: AnyElement| {
            h_flex()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .w(rems(5.5))
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let fact = |label: String, value: String| fact_of(label, value.into_any_element());
        let reviews = if pull.reviews.is_empty() {
            t!("none yet").into_owned()
        } else {
            pull.reviews
                .iter()
                .map(|review| {
                    let verdict = match review.verdict {
                        Verdict::Approved => t!("approved"),
                        Verdict::ChangesRequested => t!("requested changes"),
                        Verdict::Commented => t!("commented"),
                    };
                    format!("{} {verdict}", review.author)
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let asked: Vec<String> = pull
            .requested
            .iter()
            .map(|reviewer| match reviewer {
                Reviewer::User(user) | Reviewer::Team(user) => user.clone(),
            })
            .collect();
        let checks = match pull.checks {
            Checks::Failing => t!("failing"),
            Checks::Pending => t!("running"),
            Checks::Passing => t!("passing"),
            Checks::None => t!("none"),
        };
        let tour = self
            .queue
            .as_ref()
            .and_then(|queue| queue.read(cx).tour_on(&pull.key(), &pull.head, cx));
        let body = pull.body.trim();
        v_flex()
            .id("preview")
            .debug_selector(|| "preview".into())
            .when_else(
                full,
                |pane| {
                    pane.size_full()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.border)
                        .shadow_lg()
                        .bg(theme.background)
                        .px_8()
                        .py_6()
                },
                |pane| pane.flex_1().min_w_0().h_full().px_6().py_5(),
            )
            .when(!full, |pane| pane.tour_target("preview"))
            .overflow_y_scroll()
            .track_scroll(&self.preview_scroll)
            .gap_3()
            .child(div().text_lg().font_semibold().child(pull.title.clone()))
            .child(
                h_flex()
                    .flex_wrap()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    // Where it is, in the link colour, opens it, as Open in Browser does.
                    .child(
                        div()
                            .id("preview-link")
                            .text_color(theme.link)
                            .cursor_pointer()
                            .hover(|link| link.underline())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(
                                    Box::new(RunAction { name: "queue.open" }),
                                    cx,
                                );
                            })
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(format!("{}#{}", pull.repo, pull.number))
                            .child(Icon::new(IconName::ExternalLink).xsmall()),
                    )
                    // Free to shrink, so a long status wraps in a narrow column rather than running off its edge.
                    .child(div().min_w_0().child(format!(" · {}", item.status()))),
            )
            .child(status_badges(pull, cx))
            .when(!item.changes.is_empty(), |pane| {
                pane.child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(theme.primary)
                        .child(format!(
                            "{} {}",
                            t!("Since you looked:"),
                            changes_said(item)
                        )),
                )
            })
            // What's done with it next, as its keys do: the changes, the agent, and the Forge's own page.
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(command_button(
                        "preview-changes",
                        t!("Review Changes"),
                        "queue.changes",
                    ))
                    .child(command_button(
                        "preview-agent",
                        t!("Ask the Agent"),
                        "agent.toggle",
                    ))
                    // The pull request's address above opens it in the browser, so it needs no button of its own.
                    .when(pull.conflicts, |row| {
                        row.child(
                            command_button(
                                "resolve-conflicts-pr",
                                t!("Resolve Conflicts…"),
                                "pull.resolve-conflicts",
                            )
                            .icon(IconName::GitMerge),
                        )
                    }),
            )
            .child(
                v_flex()
                    .max_w(rems(46.))
                    .px_4()
                    .py_3()
                    .gap_1p5()
                    .rounded_lg()
                    .bg(shell::recessed_colour(theme))
                    .border_1()
                    .border_color(shell::hairline(theme))
                    .child(fact(t!("Author").into_owned(), pull.author.clone()))
                    .child(fact(
                        t!("Opened").into_owned(),
                        t!("%{age} ago", age = age(pull.opened)).into_owned(),
                    ))
                    .child(fact_of(
                        t!("Checks").into_owned(),
                        // The shape as well as the word, as the queue's lane draws it.
                        h_flex()
                            .gap_1()
                            .items_center()
                            .when_some(
                                match pull.checks {
                                    Checks::Failing => Some((IconName::CircleX, theme.danger)),
                                    Checks::Pending => Some((IconName::Clock, theme.warning)),
                                    Checks::Passing => Some((IconName::CircleCheck, theme.success)),
                                    Checks::None => None,
                                },
                                |row, (icon, color)| {
                                    row.child(Icon::new(icon).xsmall().text_color(color))
                                },
                            )
                            .child(checks.into_owned())
                            .into_any_element(),
                    ))
                    .child(fact(t!("Reviews").into_owned(), reviews))
                    .when(!asked.is_empty(), |facts| {
                        facts.child(fact(t!("Asked").into_owned(), asked.join(", ")))
                    })
                    .when(!item.marks.is_empty(), |facts| {
                        facts.child(fact_of(
                            t!("Marked").into_owned(),
                            h_flex()
                                .flex_wrap()
                                .gap_1()
                                .children(item.marks.iter().map(|mark| mark_chip(mark, theme)))
                                .into_any_element(),
                        ))
                    })
                    .when_some(item.stack.as_ref(), |facts, stack| {
                        let order: Vec<String> = stack
                            .numbers
                            .iter()
                            .map(|number| {
                                if *number == pull.number {
                                    format!("#{number} (this)")
                                } else if stack.merged.contains(number) {
                                    format!("#{number} (merged)")
                                } else {
                                    format!("#{number}")
                                }
                            })
                            .collect();
                        let which = match &stack.github {
                            Some((number, _)) => format!("{} {number}: ", t!("GitHub's stack")),
                            None => String::new(),
                        };
                        facts.child(fact(
                            t!("Stack").into_owned(),
                            format!("{which}{}", order.join(" → ")),
                        ))
                    })
                    .when(!pull.labels.is_empty(), |facts| {
                        facts.child(
                            h_flex()
                                .gap_2()
                                .text_sm()
                                .child(
                                    div()
                                        .w(rems(5.5))
                                        .flex_none()
                                        .text_color(theme.muted_foreground)
                                        .child(t!("Labels").into_owned()),
                                )
                                .child(
                                    h_flex()
                                        .flex_wrap()
                                        .gap_1()
                                        .children(pull.labels.iter().map(label_chip)),
                                ),
                        )
                    })
                    // Topics as pills, quieter than the labels, which carry the forge's colours.
                    .when(!pull.topics.is_empty(), |facts| {
                        facts.child(
                            h_flex()
                                .gap_2()
                                .text_sm()
                                .child(
                                    div()
                                        .w(rems(5.5))
                                        .flex_none()
                                        .text_color(theme.muted_foreground)
                                        .child(t!("Topics").into_owned()),
                                )
                                .child(h_flex().flex_wrap().gap_1().children(
                                    pull.topics.iter().map(|topic| {
                                        Tag::secondary()
                                            .outline()
                                            .rounded_full()
                                            .flex_none()
                                            .child(topic.clone())
                                    }),
                                )),
                        )
                    }),
            )
            .when_some(tour, |pane, tour| {
                let stops = tour.stops.len();
                let watch_outs = tour.watch_out_count();
                pane.child(
                    v_flex()
                        .id("preview-tour-card")
                        .max_w(rems(46.))
                        .px_4()
                        .py_3()
                        .gap_1p5()
                        .rounded_lg()
                        .bg(shell::recessed_colour(theme))
                        .border_1()
                        .border_color(shell::hairline(theme))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Icon::new(IconName::Bot)
                                        .xsmall()
                                        .flex_none()
                                        .text_color(theme.primary),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_sm()
                                        .font_semibold()
                                        .child(t!("Tour").into_owned()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .child(tour.title.clone()),
                                )
                                .when(tour.diagram.is_none() && !self.examples(cx), |row| {
                                    let view = view.clone();
                                    row.child(
                                        Button::new("preview-generate-diagram")
                                            .outline()
                                            .small()
                                            .icon(IconName::Plus)
                                            .label(t!("Generate Diagram").into_owned())
                                            .on_click(move |_, window, cx| {
                                                let _ = view.update(cx, |this, cx| {
                                                    this.generate_pull_tour_diagram(window, cx);
                                                });
                                            }),
                                    )
                                })
                                .child(command_button(
                                    "preview-start-tour",
                                    t!("Start Tour"),
                                    "changes.tour",
                                )),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(t!("%{count} stops", count = stops).into_owned())
                                .when(watch_outs > 0, |row| {
                                    row.child("·").child(
                                        h_flex()
                                            .items_center()
                                            .gap_1()
                                            .text_color(theme.warning)
                                            .child(Icon::new(IconName::TriangleAlert).xsmall())
                                            .child(
                                                t!("%{count} to look out for", count = watch_outs)
                                                    .into_owned(),
                                            ),
                                    )
                                }),
                        )
                        .when(!tour.summary.is_empty(), |card| {
                            card.child(
                                div().text_sm().text_color(theme.foreground).child(
                                    TextView::markdown(
                                        SharedString::from(format!("preview-tour-{}", tour.id)),
                                        tour.summary.clone(),
                                    )
                                    .selectable(true),
                                ),
                            )
                        })
                        .when_some(tour.diagram.as_ref(), |card, diagram| {
                            let view = view.clone();
                            let stop_titles: Vec<String> =
                                tour.stops.iter().map(|stop| stop.title.clone()).collect();
                            let on_stop: crate::diagram::OnStop =
                                std::rc::Rc::new(move |index, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.start_pull_tour_at(index, window, cx);
                                    });
                                });
                            card.child(
                                div()
                                    .pt_2()
                                    .mt_1()
                                    .border_t_1()
                                    .border_color(shell::hairline(theme))
                                    .child(crate::diagram::render_diagram(
                                        "preview-tour-diagram",
                                        diagram,
                                        &stop_titles,
                                        None,
                                        rem,
                                        shell::recessed_colour(theme),
                                        None,
                                        on_stop,
                                        cx,
                                    )),
                            )
                        }),
                )
            })
            .child(div().mt_2().h(px(1.)).bg(shell::hairline(theme)))
            .child(if body.is_empty() {
                div()
                    .text_color(theme.muted_foreground)
                    .child(t!("No description.").into_owned())
                    .into_any_element()
            } else {
                // Lines kept to a length that's easy to read back along, with room between them.
                div()
                    .mt_2()
                    .max_w(rems(46.))
                    .child(
                        TextView::markdown(
                            SharedString::from(format!("{} body", pull.key())),
                            body.to_string(),
                        )
                        .line_height(relative(READING_LINE))
                        .selectable(true),
                    )
                    .into_any_element()
            })
            .child(div().h(px(1.)).bg(shell::hairline(theme)))
            .child(self.conversation(item, cx))
            .into_any_element()
    }

    /// One pull request in the lists, with `findings`, how many Findings on it are still open.
    /// The row of `item`, the `index`th in the lists, which a click selects and opens as Return does.
    fn row(
        &self,
        item: &Item,
        index: usize,
        selected: bool,
        findings: usize,
        view: WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let pull = &item.pull;
        // The checks on its head commit, by shape as well as colour, so they read without telling red from green.
        let checks = match pull.checks {
            Checks::Failing => Some((IconName::CircleX, theme.danger)),
            Checks::Pending => Some((IconName::Clock, theme.warning)),
            Checks::Passing => Some((IconName::CircleCheck, theme.success)),
            Checks::None => None,
        };
        let row_group = SharedString::from(format!("row-{}", pull.key()));
        let row_group_age = row_group.clone();
        let row_group_actions = row_group.clone();
        let changes_view = view.clone();
        let open_url = pull.url.clone();
        let hover_backdrop = theme.colors.list;
        h_flex()
            .id(SharedString::from(pull.key()))
            .group(row_group)
            .relative()
            .debug_selector({
                let key = pull.key();
                move || key
            })
            .w_full()
            .items_start()
            .gap_3()
            .px_3()
            .py_1p5()
            .rounded_md()
            .when(selected, |row| {
                row.bg(theme.list_active).tour_target("selected").child(
                    // A line down its left edge in the accent, since the fill alone is near the list's own colour.
                    div()
                        .debug_selector(|| "selected-bar".to_string())
                        .absolute()
                        .left(px(1.))
                        .top(px(6.))
                        .bottom(px(6.))
                        .w(px(3.))
                        .rounded_full()
                        .bg(theme.primary),
                )
            })
            .hover(|row| row.bg(theme.list_hover))
            .on_click({
                let view = view.clone();
                move |event, window, cx| {
                    // A double click or a ⌘-click opens it in a tab; a click only shows it.
                    let in_tab = event.click_count() == 2 || event.modifiers().platform;
                    let _ = view.update(cx, |this, cx| {
                        if in_tab {
                            this.open_row_in_tab(index, window, cx);
                        } else {
                            this.click_row(index, window, cx);
                        }
                    });
                }
            })
            .context_menu({
                let view = view.clone();
                move |menu, _, _| row_menu(menu, &view, index)
            })
            // A lane of its own, kept when there are no checks, so every title starts at the same place.
            .child(
                h_flex()
                    .id(SharedString::from(format!("{} checks", pull.key())))
                    .debug_selector({
                        let key = pull.key();
                        move || format!("{key} checks")
                    })
                    .flex_none()
                    .w(rems(1.25))
                    .h(rems(1.5))
                    .justify_center()
                    .when_some(checks_said(pull.checks), |lane, said| {
                        let tip = said.clone();
                        lane.aria_label(said)
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .when_some(checks, |lane, (icon, color)| {
                        lane.child(Icon::new(icon).small().text_color(color))
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    // The title has the line to itself but for the age, so a narrow queue still shows most of it.
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_medium()
                                    .child(pull.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .group_hover(row_group_age, |el| el.invisible())
                                    .child(age(pull.activity)),
                            ),
                    )
                    // Where it is, which is kept whole before the status gives way.
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.75))
                                    .truncate()
                                    .child(format!("{}#{}", pull.repo, pull.number)),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(item.status())),
                    )
                    // What's new, marks, findings and labels, wrapping onto lines of their own rather than squeezing
                    // the title.
                    .when(
                        !item.changes.is_empty()
                            || !item.marks.is_empty()
                            || findings > 0
                            || !pull.labels.is_empty(),
                        |lines| {
                            lines.child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_x_2()
                                    .gap_y_1()
                                    .pt_0p5()
                                    .text_sm()
                                    .when(!item.changes.is_empty(), |line| {
                                        line.child(
                                            // The dot and colour say it's new; weight as well would be one emphasis
                                            // too many beside the title.
                                            div()
                                                .text_color(theme.primary)
                                                .child(format!("● {}", changes_said(item))),
                                        )
                                    })
                                    .children(item.marks.iter().map(|mark| mark_chip(mark, theme)))
                                    .when(findings > 0, |line| {
                                        line.child(
                                            div().flex_none().text_color(theme.danger).child(
                                                if findings == 1 {
                                                    t!("1 Finding").into_owned()
                                                } else {
                                                    t!("%{count} Findings", count = findings)
                                                        .into_owned()
                                                },
                                            ),
                                        )
                                    })
                                    .children(pull.labels.iter().take(4).map(label_chip)),
                            )
                        },
                    ),
            )
            // Quiet OrbStack-style hover quick-actions painted over the top-right without shifting the title.
            .child(
                h_flex()
                    .absolute()
                    .top_1()
                    .right_1p5()
                    .items_center()
                    .gap_0p5()
                    .px_1()
                    .rounded_md()
                    .bg(hover_backdrop)
                    .invisible()
                    .group_hover(row_group_actions, |bar| bar.visible())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        gpui_kit::component::button::Button::new(SharedString::from(format!(
                            "row-changes-{}",
                            pull.key()
                        )))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Diff)
                        .accessibility_label(t!("Review Changes").into_owned())
                        .tooltip(t!("Review Changes").into_owned())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let _ = changes_view.update(cx, |this, cx| {
                                this.click_row(index, window, cx);
                                if this.changes.is_none() {
                                    this.run("queue.changes", window, cx);
                                }
                            });
                        }),
                    )
                    .when(!open_url.is_empty(), |bar| {
                        let url = open_url.clone();
                        bar.child(
                            gpui_kit::component::button::Button::new(SharedString::from(format!(
                                "row-open-{}",
                                pull.key()
                            )))
                            .ghost()
                            .xsmall()
                            .icon(IconName::ExternalLink)
                            .accessibility_label(t!("Open in Browser").into_owned())
                            .tooltip(t!("Open in Browser").into_owned())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.open_url(&url);
                            }),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The sidebar: traffic lights + sidebar toggle at top, Places and Saved Searches in the middle,
    /// and the sync/status footer pinned cleanly at the foot.
    fn sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let places: Vec<(Place, usize)> = self.queue.as_ref().map_or_else(
            || vec![(Place::All, 0), (Place::Review, 0), (Place::Mine, 0)],
            |queue| {
                let lists = &queue.read(cx).lists;
                Place::ALL
                    .into_iter()
                    .filter(|place| place.listed(lists))
                    .map(|place| (place, place.count(lists)))
                    .collect()
            },
        );
        let header = drag_bar("sidebar-toolbar", window, cx)
            .pl(traffic_light_pad(window))
            .pr_2()
            .child(
                div()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        crate::changes::Hinted {
                            button: gpui_kit::component::button::Button::new(
                                "sidebar-toggle-in-rail",
                            )
                            .ghost()
                            .small()
                            .icon(IconName::PanelLeft)
                            .accessibility_label(t!("Hide Sidebar").into_owned()),
                            id: ElementId::from("sidebar-toggle-hint"),
                            title: t!("Hide Sidebar").into_owned(),
                            detail: t!("Shows or hides the sidebar.").into_owned(),
                            key: Some("alt-cmd-s"),
                        }
                        .on_click(|_, window, cx| {
                            window.dispatch_action(
                                Box::new(RunAction {
                                    name: "view.sidebar",
                                }),
                                cx,
                            );
                        }),
                    ),
            );
        let here = Place::of(self.filter.read(cx).filters());
        let theme = cx.theme();
        let hairline = shell::hairline(theme);
        let rows = places.into_iter().map(|(place, count)| {
            let shown = here == Some(place);
            h_flex()
                .id(place.command())
                .debug_selector(move || format!("place {}", place.title()))
                .w_full()
                .flex_none()
                .items_center()
                .justify_between()
                .gap_2()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .text_sm()
                .when_else(
                    shown,
                    |row| {
                        row.bg(theme.primary)
                            .text_color(theme.primary_foreground)
                            .font_medium()
                    },
                    |row| {
                        row.text_color(theme.sidebar_foreground)
                            .hover(|row| row.bg(theme.sidebar_accent))
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(place.command(), window, cx);
                }))
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(place.icon()).small().text_color(if shown {
                            theme.primary_foreground
                        } else {
                            theme.muted_foreground
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(t!(place.title()).into_owned()),
                        ),
                )
                .when(count > 0, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(if shown {
                                theme.primary_foreground.opacity(0.85)
                            } else {
                                theme.muted_foreground
                            })
                            .child(count.to_string()),
                    )
                })
        });
        v_flex()
            .debug_selector(|| "sidebar".into())
            .w(rems(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .border_r_1()
            .border_color(hairline)
            .child(header)
            .child(
                // Scrolls when there are more Saved Searches than fit, above the footer.
                v_flex()
                    .id("places")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_2()
                    .gap_0p5()
                    .child(
                        div()
                            .px_2p5()
                            .pt_1()
                            .pb_1()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(t!("Places").into_owned()),
                    )
                    .children(rows)
                    // Typecase's list has its own heading, with + to save what's shown.
                    .child(div().pt_3())
                    .child(self.saved.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(hairline)
                    .child(self.footer(cx)),
            )
            .into_any_element()
    }

    fn footer(&self, cx: &App) -> impl IntoElement {
        let (refreshing, refreshed, errors, held, step, excluded, limited) = match &self.queue {
            Some(queue) => {
                let queue = queue.read(cx);
                (
                    queue.refreshing,
                    queue.refreshed,
                    queue.errors.clone(),
                    queue.lists.held,
                    queue.steps.last().cloned(),
                    queue.excluded,
                    queue.limited,
                )
            }
            None => (false, None, vec![], 0, None, 0, 0),
        };
        let mut said: Vec<String> = vec![];
        if let Some((pull, stopping)) = specialists::running(cx) {
            said.push(if stopping {
                t!("Stopping the specialists…").into_owned()
            } else {
                t!("Specialists are reviewing %{pull}…", pull = pull).into_owned()
            });
        }
        if refreshing {
            said.push(step.unwrap_or_else(|| t!("Refreshing…").into_owned()));
        } else if let Some(at) = refreshed {
            said.push(match age(at).as_str() {
                "now" => t!("Refreshed just now").into_owned(),
                ago => t!("Refreshed %{age} ago", age = ago).into_owned(),
            });
        }
        if held > 0 {
            // Short, to keep to one line in the sidebar: what's held back, and how to have it back.
            said.push(t!("%{count} hidden · u to undo", count = held).into_owned());
        }
        if excluded > 0 {
            said.push(t!("%{count} in excluded repositories", count = excluded).into_owned());
        }
        if limited > 0 {
            said.push(t!("%{count} outside your repositories", count = limited).into_owned());
        }
        // A line each, wrapping, since the sidebar is narrow and a run of them joined would be cut off; refreshing is
        // a wait, so it turns while the words say how far.
        let footer = said
            .into_iter()
            .fold(Footer::new().busy(refreshing), Footer::line);
        errors.into_iter().fold(footer, Footer::error)
    }
}

/// Placeholders shaped like the queue while it's first fetched: a section heading, then rows of a title and a line
/// under it, in varied widths so they read as text not as a table.
fn skeleton_rows() -> impl IntoElement {
    const ROWS: [(f32, f32); 4] = [(0.55, 0.35), (0.42, 0.45), (0.62, 0.3), (0.5, 0.4)];
    v_flex()
        .gap_4()
        .child(Skeleton::new().w(relative(0.15)).h_4().rounded_md())
        .children(ROWS.map(|(title, meta)| {
            v_flex()
                .gap_2()
                .child(Skeleton::new().w(relative(title)).h_4().rounded_md())
                .child(
                    Skeleton::new()
                        .secondary()
                        .w(relative(meta))
                        .h_3()
                        .rounded_md(),
                )
        }))
}

/// How long a pull request may be open before its age is worth a warning: a month, when most are merged or forgotten.
const STALE_DAYS: i64 = 30;

/// Under a pull request's title, what may stop it merging, as badges that stand out from the text around them, and
/// the branch it would merge into the one it would merge into, the first with a button to copy its name.
fn status_badges(pull: &redpen_core::Pull, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let badge = |tag: Tag, icon: IconName, said: String| {
        shell::badge(tag)
            .child(Icon::new(icon).xsmall())
            .child(said)
    };
    let days = (Timestamp::now().as_second() - pull.opened.as_second()) / 86_400;
    let branch = |name: &str| shell::code_chip(name.to_string(), cx);
    h_flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .text_sm()
        .when(pull.conflicts, |row| {
            row.child(badge(
                Tag::danger(),
                IconName::TriangleAlert,
                t!("Merge conflicts").into_owned(),
            ))
        })
        .when(pull.draft, |row| {
            row.child(badge(
                Tag::secondary(),
                IconName::FilePen,
                t!("Draft").into_owned(),
            ))
        })
        .when(days >= STALE_DAYS, |row| {
            row.child(badge(
                Tag::warning(),
                IconName::Clock,
                t!("Open %{count} days", count = days).into_owned(),
            ))
        })
        .child(
            h_flex()
                .min_w_0()
                .items_center()
                .gap_1()
                .text_color(theme.muted_foreground)
                .child(Icon::new(IconName::GitBranch).xsmall().flex_none())
                .child(branch(&pull.branch).text_color(theme.foreground))
                .child(
                    gpui_kit::component::button::Button::new("copy-branch")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Copy)
                        .accessibility_label(t!("Copy the Branch Name").into_owned())
                        .tooltip(t!("Copy the Branch Name").into_owned())
                        .on_click(|_, window, cx| {
                            window.dispatch_action(
                                Box::new(RunAction {
                                    name: "queue.copy-branch",
                                }),
                                cx,
                            );
                        }),
                )
                // Forgejo and Gitea pull requests saved before the base was kept have none.
                .when(!pull.base.is_empty(), |line| {
                    line.child(Icon::new(IconName::ArrowRight).xsmall().flex_none())
                        .child(branch(&pull.base))
                }),
        )
}

/// How many files a diff changes: one `diff --git` line each.
fn files_in(diff: &str) -> usize {
    diff.lines()
        .filter(|line| line.starts_with("diff --git "))
        .count()
}

/// A commit's name as a Forge shows it, short.
fn short_head(head: &str) -> &str {
    head.get(..7).unwrap_or(head)
}

/// What the checks on a pull request's head commit say, in words, for the icon's tooltip and accessible name.
fn checks_said(checks: Checks) -> Option<String> {
    match checks {
        Checks::Failing => Some(t!("Checks failing").into_owned()),
        Checks::Pending => Some(t!("Checks running").into_owned()),
        Checks::Passing => Some(t!("Checks passing").into_owned()),
        Checks::None => None,
    }
}

/// Your mark, drawn plainly so it doesn't pass for one of the Forge's labels.
fn mark_chip(mark: &str, theme: &gpui_kit::component::Theme) -> impl IntoElement {
    Tag::custom(
        theme.muted_foreground,
        theme.muted_foreground,
        theme.muted_foreground,
    )
    .outline()
    .rounded_full()
    .flex_none()
    .child(mark_said(mark))
}

/// A label, drawn neutral with a dot of its colour, so a row of them doesn't outshout the title and what's new. The
/// colour is the Forge's, which is data, so it stays.
fn label_chip(label: &Label) -> impl IntoElement {
    shell::label_chip(label.name.clone(), gpui_kit::rgb(label.rgb()).into())
}

/// What a time chosen in the date prompt is for.
#[derive(Clone, Copy)]
enum Until {
    Snooze,
    Exclude,
}

/// What the palette shows under the list for a pull request: whose it is, its branches, and your marks on it.
fn palette_preview(item: &Item) -> Vec<String> {
    let pull = &item.pull;
    let mut lines = vec![
        t!(
            "%{pull} by %{author}",
            pull = format!("{}#{}", pull.repo, pull.number),
            author = pull.author
        )
        .into_owned(),
        format!("{} → {}", pull.branch, pull.base),
    ];
    if !item.marks.is_empty() {
        lines.push(item.marks.join(", "));
    }
    lines
}

/// How many headings come before row `to` among the list's children: each section's, and each of `group`'s in it,
/// so scrolling to a row counts them.
fn headings_before(lists: &Lists, to: usize, group: Group) -> usize {
    let mut headings = 0;
    let mut row = 0;
    for section in Section::ALL {
        let items = lists.section(section);
        if items.is_empty() {
            continue;
        }
        if row > to {
            break;
        }
        headings += 1;
        let mut under: Option<String> = None;
        for item in items {
            if row > to {
                break;
            }
            let heading = group.of(item);
            if heading.is_some() && heading != under {
                under = heading;
                headings += 1;
            }
            row += 1;
        }
    }
    headings
}

/// What each filter can be: the repositories, authors and marks in `queue`'s lists, and the states.
fn filter_choices(queue: Option<&Entity<Queue>>, key: &str, cx: &App) -> Vec<Choice> {
    match key {
        "author" => std::iter::once(Choice::new(
            redpen_core::ME,
            t!("me — you, on each account").into_owned(),
        ))
        .chain(
            queue
                .map(|queue| queue.read(cx).lists.values(key))
                .unwrap_or_default()
                .into_iter()
                // A login that is `me` would be offered twice, and means the same either way.
                .filter(|author| !author.eq_ignore_ascii_case(redpen_core::ME))
                .map(Choice::plain),
        )
        .collect(),
        "repo" | "org" | "label" | "topic" => queue
            .map(|queue| queue.read(cx).lists.values(key))
            .unwrap_or_default()
            .into_iter()
            .map(Choice::plain)
            .collect(),
        "mark" => queue
            .map(|queue| queue.read(cx).lists.marks())
            .unwrap_or_else(|| Lists::default().marks())
            .into_iter()
            .map(|(value, said)| Choice::new(value, said))
            .collect(),
        "is" => IS
            .iter()
            .map(|(value, title)| Choice::new(*value, format!("{value} — {title}")))
            .collect(),
        "sort" => SORTS
            .iter()
            .flat_map(|(value, title)| {
                [
                    Choice::new(*value, format!("{value} — {}", t!(*title))),
                    Choice::new(
                        format!("-{value}"),
                        format!("-{value} — {}", t!("the other way round")),
                    ),
                ]
            })
            .collect(),
        "group" => GROUPS
            .iter()
            .map(|(value, title)| Choice::new(*value, format!("{value} — {}", t!(*title))))
            .collect(),
        _ => vec![],
    }
}

/// What's changed on `item` since you looked, shortly: the first two things, and how many more.
fn changes_said(item: &Item) -> String {
    let mut said: Vec<String> = item.changes.iter().take(2).map(Change::describe).collect();
    if item.changes.len() > 2 {
        said.push(format!("{} more", item.changes.len() - 2));
    }
    said.join(", ")
}

/// How far `j` and `k` scroll the preview, in points.
const PREVIEW_LINE: f32 = 60.;

/// How far `ctrl-d` and `ctrl-u` scroll the preview, in points.
const PREVIEW_STEP: f32 = 240.;

/// How long ago `at` was, shortly: `5m`, `3h`, `2d`.
pub(crate) fn age(at: Timestamp) -> String {
    let seconds = Timestamp::now().as_second() - at.as_second();
    match seconds.max(0) {
        s if s < 60 => "now".to_string(),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

/// A row's menu: what a click, a double click and the keys on it do, for the mouse.
fn row_menu(menu: PopupMenu, view: &WeakEntity<MainView>, index: usize) -> PopupMenu {
    let item = |label: String, command: &'static str| {
        let view = view.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| {
                this.click_row(index, window, cx);
                // The changes carry over to the row clicked, and their Command would put them away again.
                if command != "queue.changes" || this.changes.is_none() {
                    this.run(command, window, cx);
                }
            });
        })
    };
    menu.item(item(t!("Open in New Tab").into_owned(), "tab.keep"))
        .item(item(t!("Review Changes").into_owned(), "queue.changes"))
        .separator()
        .item(item(t!("Open in Browser").into_owned(), "queue.open"))
}

impl Render for MainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Whatever moved the selection, the tabs follow it before anything's drawn.
        self.follow_tab(None, window, cx);
        // What was said goes by in a Toast, not a line that stays in the footer.
        if self.said != self.toasted {
            if let Some(said) = self.said.clone() {
                let error = self.said_error;
                window.defer(cx, move |window, cx| {
                    let toast = if error {
                        typecase::Toast::error(said)
                    } else {
                        typecase::Toast::new(said)
                    };
                    toast.key("said").show(window, cx);
                });
            }
            self.toasted = self.said.clone();
        }
        // The Agent panel is drawn as the settings place it, floating or docked.
        let floating = self.agent_floats(cx);
        if let Some((panel, _)) = &self.agent {
            // Docked, it's in a rounded panel of its own, which is its edge.
            let place =
                typecase::agent::Place::new(typecase::agent::Side::Right, floating).edge(false);
            panel.update(cx, |panel, cx| panel.set_place(place, cx));
        }
        // Saved Searches kept from the menu's dialog, or changed in the settings file, reach the sidebar's list.
        let kept = sidebar::to_typecase(&settings::current(cx).searches);
        if self.saved.read(cx).searches() != kept.as_slice() {
            self.saved
                .update(cx, |saved, cx| saved.set_searches(kept, cx));
        }
        self.finish_reopening(window, cx);
        // Each tab remembers its pull request as last listed, to show if it leaves the lists.
        let listed: Vec<Option<Item>> = self
            .tabs
            .iter()
            .map(|tab| self.find_item(&tab.key, cx))
            .collect();
        for (tab, item) in self.tabs.iter_mut().zip(listed) {
            if item.is_some() {
                tab.item = item;
            }
        }
        // The Agent panel shows the selected pull request's conversation, told as the window draws.
        if let Some((panel, _)) = &self.agent {
            let selected = self.shown_item(cx).map(|item| item.pull.clone());
            // Its copy of the repository is made as it's looked at, for the agent to read by the time it's asked. Not
            // for the made-up examples, nor in a frame capture, which fetch nothing.
            if let Some(pull) = selected
                .as_ref()
                .filter(|_| !cfg!(feature = "screenshot") && !self.examples(cx))
            {
                crate::copies::prepare(pull, cx);
            }
            let looking_at = selected.map(|pull| format!("{}#{}", pull.repo, pull.number));
            panel.update(cx, |panel, cx| panel.look_at(looking_at, cx));
            // The panel no longer reads the agent as it draws, so it's told when the one in the settings changes.
            let settings = settings::current(cx);
            let agent = Some((settings.agent, settings.acp));
            if self.agent_told != agent {
                let told = self.agent_told.is_some();
                self.agent_told = agent;
                if told {
                    panel.update(cx, |panel, cx| panel.agent_changed(cx));
                }
            }
            let settings = settings::current(cx);
            let servers = Some((settings.mcp, settings.apps));
            if self.servers_told != servers {
                let told = self.servers_told.is_some();
                self.servers_told = servers;
                if told {
                    panel.update(cx, |panel, cx| panel.servers_changed(cx));
                }
            }
        }
        let lists = self.lists(cx);
        let at = self.selected.as_ref().and(self.position(&lists));
        let examples = self.examples(cx);
        let (accounts, asked, steps) = self.queue.as_ref().map_or((0, false, vec![]), |queue| {
            let queue = queue.read(cx);
            let steps = if queue.refreshing {
                queue.steps.clone()
            } else {
                vec![]
            };
            (queue.accounts.len(), queue.refreshed.is_some(), steps)
        });
        // Read once for every row.
        let findings = self
            .queue
            .as_ref()
            .map(|queue| queue.read(cx).open_findings(cx))
            .unwrap_or_default();
        let theme = cx.theme();
        let mut children: Vec<AnyElement> = vec![];
        let mut index = 0;
        let group = self.group(cx);
        for section in Section::ALL {
            let items = lists.section(section);
            if items.is_empty() {
                continue;
            }
            children.push(
                div()
                    .px_3()
                    .pt_4()
                    .pb_1()
                    .text_base()
                    .font_semibold()
                    .text_color(theme.muted_foreground)
                    .child(format!("{} · {}", t!(section.title()), items.len()))
                    .into_any_element(),
            );
            let mut under: Option<String> = None;
            for item in items {
                let heading = group.of(item);
                if let Some(said) = heading.clone().filter(|_| heading != under) {
                    under = heading;
                    children.push(
                        div()
                            .px_4()
                            .pt_2()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.muted_foreground)
                            .child(said)
                            .into_any_element(),
                    );
                }
                let findings = findings.get(&item.pull.key()).copied().unwrap_or(0);
                children.push(self.row(
                    item,
                    index,
                    at == Some(index),
                    findings,
                    cx.entity().downgrade(),
                    cx,
                ));
                index += 1;
            }
        }
        let empty = if children.is_empty() && !self.narrow.is_empty() {
            Some((
                IconName::Search,
                t!("Nothing matches the filter.").into_owned(),
            ))
        } else if accounts == 0 && children.is_empty() && !examples {
            Some((
                IconName::CircleUser,
                t!("No accounts yet. Sign in with `gh auth login`, then press r.").into_owned(),
            ))
        } else if children.is_empty() && !asked {
            // Nothing cached, and the forges haven't answered yet: it's too soon to say nothing's waiting.
            Some((
                IconName::Loader,
                t!("Asking for your pull requests…").into_owned(),
            ))
        } else if children.is_empty() {
            Some((
                IconName::Inbox,
                t!("Nothing's waiting on you.").into_owned(),
            ))
        } else {
            None
        };
        // While the first fetch is under way, each step so far, so a slow one is seen to be moving.
        let steps_view = (!steps.is_empty()).then(|| {
            let last = steps.len() - 1;
            v_flex().gap_1().items_center().text_sm().children(
                steps
                    .into_iter()
                    .enumerate()
                    .skip(last.saturating_sub(5))
                    .map(|(at, step)| {
                        div()
                            .when(at == last, |line| line.text_color(cx.theme().foreground))
                            .child(step)
                    }),
            )
        });
        // The showing tab's pull request, which is the selected row unless the tab is kept and the filter hides it:
        // its description, or its checks.
        let shown = (self.preview && !self.full)
            .then(|| self.active_item(cx))
            .flatten();
        let rem = window.rem_size();
        let self_weak = cx.entity().downgrade();
        let preview = shown.as_ref().map(|item| {
            if self.checks {
                self.checks_pane(item, cx)
            } else {
                self.preview_pane(item, false, rem, self_weak.clone(), cx)
            }
        });
        // Over a pull request's description, changes or checks, the switch between them; Local Changes have only
        // changes, so none.
        let switcher = shown
            .as_ref()
            .filter(|_| {
                self.changes
                    .as_ref()
                    .is_none_or(|changes| changes.read(cx).of_pull().is_some())
            })
            .map(|item| self.switcher(item, cx));
        let visible_count = index;
        let queue_refreshing = self
            .queue
            .as_ref()
            .is_some_and(|queue| queue.read(cx).refreshing);
        let sheet = self
            .full
            .then(|| self.active_item(cx).or_else(|| self.selected_item(cx)))
            .flatten()
            .map(|item| {
                let hairline = shell::hairline(cx.theme());
                v_flex()
                    .debug_selector(|| "sheet".into())
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    // Clicks stop here, so one on the sheet doesn't open the row under it.
                    .occlude()
                    // Opaque: rows showing through the margin round the sheet were only clutter.
                    .bg(cx.theme().background)
                    .child(
                        drag_bar("sheet-toolbar", window, cx)
                            .pl(traffic_light_pad(window))
                            .pr_3()
                            .gap_2()
                            .border_b_1()
                            .border_color(hairline)
                            .child(
                                div()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(
                                        gpui_kit::component::button::Button::new("sheet-close")
                                            .ghost()
                                            .small()
                                            .icon(IconName::ChevronLeft)
                                            .label(t!("Back").into_owned())
                                            .on_click(|_, window, cx| {
                                                window.dispatch_action(
                                                    Box::new(RunAction { name: "view.back" }),
                                                    cx,
                                                );
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_medium()
                                    .child(format!(
                                        "{}#{} · {}",
                                        item.pull.repo, item.pull.number, item.pull.title
                                    )),
                            ),
                    )
                    .child(div().flex_1().min_h_0().p_4().child(self.preview_pane(
                        &item,
                        true,
                        rem,
                        self_weak.clone(),
                        cx,
                    )))
            });
        let theme = cx.theme();
        let prompt = self.date_prompt.as_ref().map(|(prompt, _)| prompt.clone());
        // Floating, it's over the pull request, which keeps the width it would have taken, unless there's no pull
        // request to float over.
        let floating = self.agent_floats(cx);
        let agent = self
            .agent
            .as_ref()
            .filter(|_| self.show_agent || self.agent_leaving)
            .map(|(panel, _)| panel.clone());
        let rem = f32::from(window.rem_size());
        // Too narrow for the queue, the changes and the Agent panel side by side, the open changes take the queue's
        // place until they're put away, so the diff isn't squeezed to nothing.
        let agent_width = agent.as_ref().filter(|_| !floating).map_or(0., |_| {
            restore::agent_width(cx).unwrap_or(AGENT_WIDTH * rem)
        });
        let width = f32::from(window.viewport_size().width);
        let sidebar_room = SIDEBAR_WIDTH * rem;
        let cramped_by = |taken: f32| {
            self.changes.is_some()
                && width - agent_width - self.queue_width * rem - taken < CHANGES_LEAST * rem
        };
        // Reviewing, the changes have the window: the queue and sidebar step aside for them, unless the queue's been
        // asked for beside them (⌘B).
        let stepped_aside = self.changes.is_some() && !restore::queue_beside_changes(cx);
        // The sidebar gives way first: in a narrow window, or when keeping it would squeeze the open changes.
        let show_sidebar = !restore::sidebar_hidden(cx)
            && !self.examples(cx)
            && width >= SIDEBAR_LEAST * rem
            && !stepped_aside
            && !cramped_by(sidebar_room);
        let squeezed = cramped_by(if show_sidebar { sidebar_room } else { 0. });
        let cramped = squeezed || stepped_aside;
        // The middle column: the open changes, or the selected pull request, or a word on what goes there.
        // A pull request or its changes, which can stand in for the queue when it's put away; a word on what goes
        // there can't.
        let shows_pull = self.changes.is_some() || preview.is_some();
        let middle = match (&self.changes, preview) {
            (Some(changes), _) => Some(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(changes.clone())
                    .into_any_element(),
            ),
            (None, Some(preview)) => Some(preview),
            (None, None) if self.preview && !self.full && empty.is_none() => Some(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_semibold()
                            .text_color(theme.muted_foreground.opacity(0.65))
                            .child(t!("No Selection").into_owned()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground.opacity(0.65))
                            .child(t!("Select a pull request to read it here.").into_owned()),
                    )
                    .into_any_element(),
            ),
            (None, None) => None,
        };
        let rows = match empty {
            // Asking is a wait: rows' worth of placeholders hold the list's place, and the steps say how far.
            Some((IconName::Loader, empty)) => v_flex()
                .flex_1()
                .px_3()
                .pt_4()
                .gap_6()
                .text_color(theme.muted_foreground)
                .child(skeleton_rows())
                .child(
                    v_flex()
                        .items_start()
                        .gap_1p5()
                        .child(
                            h_flex()
                                .gap_2()
                                .text_sm()
                                .child(Spinner::new().small())
                                .child(empty),
                        )
                        .children(steps_view),
                )
                .into_any_element(),
            Some((icon, empty)) => v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_3()
                .text_color(theme.muted_foreground)
                .child(
                    Empty::new()
                        .flex_none()
                        // The kit draws a dashed box round it, which a whole list's worth of nothing doesn't need.
                        .border_0()
                        .child(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .with_variant(EmptyMediaVariant::Icon)
                                        .child(Icon::new(icon)),
                                )
                                .title(EmptyTitle::new().child(empty)),
                        ),
                )
                .children(steps_view)
                .into_any_element(),
            None => v_flex()
                .id("rows")
                .flex_1()
                .min_h_0()
                .px_2()
                .pb_2()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .tour_target("lists")
                .children(children)
                .into_any_element(),
        };
        let has_middle = middle.is_some();
        // Floating and put away, it leaves a small button in the corner to bring it back.
        let pill = (floating && has_middle && agent.is_none())
            .then_some(self.agent.as_ref())
            .flatten()
            .map(|(panel, _)| {
                panel.read(cx).pill(cx).on_click(|_, window, cx| {
                    window.dispatch_action(
                        Box::new(RunAction {
                            name: "agent.toggle",
                        }),
                        cx,
                    );
                })
            });
        let (floating_agent, docked_agent) = match agent {
            Some(agent) if floating && has_middle => (Some(agent), None),
            agent => (None, agent),
        };
        // With the changes open it floats over their diff, below their heading; otherwise over the column.
        let (floating_agent, in_changes) = match &self.changes {
            Some(_) => (None, floating_agent),
            None => (floating_agent, None),
        };
        if let Some(changes) = &self.changes {
            changes.update(cx, |changes, cx| changes.set_floating_agent(in_changes, cx));
        }
        let strip = (has_middle && self.tabs.iter().any(|tab| tab.kept)).then(|| {
            div()
                .debug_selector(|| "tabs".into())
                .w_full()
                .child(self.tab_strip(cx))
        });
        let (bg, fg, muted, sidebar_bg, list_bg, hairline) = {
            let theme = cx.theme();
            (
                theme.background,
                theme.foreground,
                theme.muted_foreground,
                theme.sidebar,
                theme.colors.list,
                shell::hairline(theme),
            )
        };
        // Put away with ⌘B, but only while a pull request is shown in its place: with nothing selected it stays.
        let queue_hidden = restore::queue_hidden(cx);
        let show_queue = !cramped && !self.full && (!queue_hidden || !shows_pull);

        let queue_title = if examples {
            t!("Made-Up Pull Requests").into_owned()
        } else if let Some(place) = Place::of(self.filter.read(cx).filters()) {
            t!(place.title()).into_owned()
        } else if let Some(saved) = settings::current(cx).searches.iter().find(|search| {
            sidebar::same(
                &Filters::from_query(&search.query, &redpen_core::filter_kinds()),
                self.filter.read(cx).filters(),
            )
        }) {
            saved.name.clone()
        } else {
            t!("Filtered").into_owned()
        };
        let queue_subtitle = if queue_refreshing {
            t!("Refreshing…").into_owned()
        } else if visible_count == 1 {
            t!("1 pull request").into_owned()
        } else {
            t!("%{count} pull requests", count = visible_count).into_owned()
        };
        // Stepped aside for the changes, the sidebar comes back with the queue (⌘B), not on its own.
        let can_show_sidebar = !examples && width >= SIDEBAR_LEAST * rem && !stepped_aside;
        let queue_header = drag_bar("queue-toolbar", window, cx)
            .when_else(
                !show_sidebar,
                |bar| bar.pl(traffic_light_pad(window)),
                |bar| bar.pl_3p5(),
            )
            .pr_2p5()
            .gap_2()
            .border_b_1()
            .border_color(hairline)
            .when(!show_sidebar && can_show_sidebar, |bar| {
                bar.child(
                    div()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            crate::changes::Hinted {
                                button: gpui_kit::component::button::Button::new(
                                    "sidebar-toggle-in-queue",
                                )
                                .ghost()
                                .small()
                                .icon(IconName::PanelLeftOpen)
                                .accessibility_label(t!("Show Sidebar").into_owned()),
                                id: ElementId::from("sidebar-open-hint"),
                                title: t!("Show Sidebar").into_owned(),
                                detail: t!("Shows or hides the sidebar.").into_owned(),
                                key: Some("alt-cmd-s"),
                            }
                            .on_click(|_, window, cx| {
                                window.dispatch_action(
                                    Box::new(RunAction {
                                        name: "view.sidebar",
                                    }),
                                    cx,
                                );
                            }),
                        ),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_semibold()
                            .line_height(rems(1.15))
                            .child(queue_title),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .line_height(rems(1.1))
                            .text_color(muted)
                            .child(queue_subtitle),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_0p5()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        crate::changes::Hinted {
                            button: gpui_kit::component::button::Button::new("queue-refresh-btn")
                                .ghost()
                                .small()
                                .icon(IconName::RefreshCw)
                                .accessibility_label(t!("Refresh").into_owned()),
                            id: ElementId::from("queue-refresh-hint"),
                            title: t!("Refresh").into_owned(),
                            detail: t!("Checks your forges for new pull requests.").into_owned(),
                            key: Some("r"),
                        }
                        .on_click(|_, window, cx| {
                            window.dispatch_action(
                                Box::new(RunAction {
                                    name: "queue.refresh",
                                }),
                                cx,
                            );
                        }),
                    )
                    .when(!examples, |row| {
                        row.child(
                            crate::changes::Hinted {
                                button: gpui_kit::component::button::Button::new("queue-pick-btn")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Plus)
                                    .accessibility_label(t!("Review a Pull Request…").into_owned()),
                                id: ElementId::from("queue-pick-hint"),
                                title: t!("Review a Pull Request…").into_owned(),
                                detail: t!(
                                    "Opens any pull request by address or owner/repo#number."
                                )
                                .into_owned(),
                                key: Some("cmd-shift-o"),
                            }
                            .on_click(|_, window, cx| {
                                window.dispatch_action(
                                    Box::new(RunAction { name: "queue.pick" }),
                                    cx,
                                );
                            }),
                        )
                    }),
            );
        let queue_column = v_flex()
            .relative()
            .h_full()
            .bg(list_bg)
            .when_else(
                has_middle,
                |column| {
                    column
                        .w(rems(self.queue_width))
                        .flex_none()
                        .border_r_1()
                        .border_color(hairline)
                },
                |column| column.flex_1(),
            )
            .child(queue_header)
            .when(examples, |col| {
                col.child(
                    div()
                        .px_3()
                        .py_1p5()
                        .text_xs()
                        .text_color(muted)
                        .border_b_1()
                        .border_color(hairline)
                        .child(
                            t!(
                                "None of these are real. Try any key on them: nothing you do here is kept, and no \
                                 hooks run."
                            )
                            .into_owned(),
                        ),
                )
            })
            .child(
                div()
                    .debug_selector(|| "filter".into())
                    .px_2p5()
                    .pt_2()
                    .pb_1()
                    .child(self.filter.clone())
                    .tour_target("filter"),
            )
            .child(rows)
            .when(has_middle, |column| {
                column.child(
                    resize_handle::<ResizeQueue, ResizeQueue>("queue-edge", Axis::Horizontal)
                        .inside(HandleEdge::Trailing)
                        .on_drag(ResizeQueue, |drag, _, _, cx| cx.new(|_| drag.clone()))
                        // A double click gives the queue back its own width.
                        .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                            if event.click_count() == 2 {
                                this.queue_width = QUEUE_WIDTH;
                                restore::set_queue_width(None, cx);
                                cx.notify();
                            }
                        })),
                )
            });

        let local_title = self
            .changes
            .as_ref()
            .filter(|changes| changes.read(cx).of_pull().is_none())
            .map(|changes| changes.read(cx).name().to_string());
        let detail_leading_traffic = !show_sidebar && !show_queue;
        let detail_header = drag_bar("detail-toolbar", window, cx)
            .when_else(
                detail_leading_traffic,
                |bar| bar.pl(traffic_light_pad(window)),
                |bar| bar.pl_3(),
            )
            .pr_3()
            .gap_2()
            .border_b_1()
            .border_color(hairline)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .when(detail_leading_traffic && can_show_sidebar, |row| {
                        row.child(
                            div()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    crate::changes::Hinted {
                                        button: gpui_kit::component::button::Button::new(
                                            "sidebar-toggle-in-detail",
                                        )
                                        .ghost()
                                        .small()
                                        .icon(IconName::PanelLeftOpen)
                                        .accessibility_label(t!("Show Sidebar").into_owned()),
                                        id: ElementId::from("sidebar-open-detail-hint"),
                                        title: t!("Show Sidebar").into_owned(),
                                        detail: t!("Shows or hides the sidebar.").into_owned(),
                                        key: Some("alt-cmd-s"),
                                    }
                                    .on_click(
                                        |_, window, cx| {
                                            window.dispatch_action(
                                                Box::new(RunAction {
                                                    name: "view.sidebar",
                                                }),
                                                cx,
                                            );
                                        },
                                    ),
                                ),
                        )
                    })
                    .when(
                        (queue_hidden && shows_pull && !cramped) || (stepped_aside && !squeezed),
                        |row| {
                            row.child(
                                div()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(
                                        crate::changes::Hinted {
                                            button: gpui_kit::component::button::Button::new(
                                                "queue-toggle-in-detail",
                                            )
                                            .ghost()
                                            .small()
                                            .icon(IconName::PanelLeft)
                                            .accessibility_label(t!("Show Queue").into_owned()),
                                            id: ElementId::from("queue-open-detail-hint"),
                                            title: t!("Show Queue").into_owned(),
                                            detail: t!("Shows or hides the pull request queue.")
                                                .into_owned(),
                                            key: Some("cmd-b"),
                                        }
                                        .on_click(
                                            |_, window, cx| {
                                                window.dispatch_action(
                                                    Box::new(RunAction {
                                                        name: "queue.toggle",
                                                    }),
                                                    cx,
                                                );
                                            },
                                        ),
                                    ),
                            )
                        },
                    )
                    .when_some(local_title, |row, name| {
                        row.child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_medium()
                                .text_color(fg)
                                .child(name),
                        )
                    }),
            )
            .child(h_flex().flex_none().items_center().children(switcher))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .justify_end()
                    .items_center()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(
                        shown.is_some()
                            && self
                                .changes
                                .as_ref()
                                .is_none_or(|c| c.read(cx).of_pull().is_some()),
                        |row| {
                            row.child(
                                crate::changes::Hinted {
                                    button: gpui_kit::component::button::Button::new(
                                        "detail-open-web",
                                    )
                                    .ghost()
                                    .small()
                                    .icon(IconName::ExternalLink)
                                    .accessibility_label(t!("Open in Browser").into_owned()),
                                    id: ElementId::from("detail-open-web-hint"),
                                    title: t!("Open in Browser").into_owned(),
                                    detail: t!("Opens the pull request on its forge.").into_owned(),
                                    key: Some("o"),
                                }
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(
                                        Box::new(RunAction { name: "queue.open" }),
                                        cx,
                                    );
                                }),
                            )
                        },
                    )
                    .when(shows_pull, |row| {
                        row.child(
                            crate::changes::Hinted {
                                button: gpui_kit::component::button::Button::new(
                                    "detail-agent-toggle",
                                )
                                .ghost()
                                .small()
                                .icon(IconName::Bot)
                                .selected(self.show_agent)
                                .toggled(self.show_agent)
                                .accessibility_label(t!("Agent").into_owned()),
                                id: ElementId::from("detail-agent-hint"),
                                title: t!("Agent").into_owned(),
                                detail: t!("Shows or hides the Agent panel.").into_owned(),
                                key: Some("cmd-shift-a"),
                            }
                            .on_click(|_, window, cx| {
                                window.dispatch_action(
                                    Box::new(RunAction {
                                        name: "agent.toggle",
                                    }),
                                    cx,
                                );
                            }),
                        )
                    }),
            );

        let sidebar_view = show_sidebar.then(|| self.sidebar(window, cx));
        let main = v_flex()
            .size_full()
            .track_focus(&self.focus)
            // With the leader menu open, the list's keys are off, so none waits for a second key of its own.
            .key_context(if self.leader.is_open() {
                "Leader"
            } else if self.tour.is_some() {
                // The lists' keys are off, or Return and Escape would do their work as well as the tour's.
                "Tour"
            } else {
                CONTEXT
            })
            // Before the bindings see a key, so the open leader menu has every one.
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.leader_key(event, window, cx);
            }))
            .on_action(cx.listener(|this, action: &RunAction, window, cx| {
                this.said = None;
                this.run(action.name, window, cx);
                this.follow_selection(Follow::Moved, window, cx);
            }))
            .bg(bg)
            .text_color(fg)
            .child(
                h_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    // Dragging the edge between the queue and the pull request sets the queue's width.
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<ResizeQueue>, window, cx| {
                            let rem = f32::from(window.rem_size());
                            let lead = if show_sidebar { sidebar_room } else { 0. };
                            let left = f32::from(event.bounds.left()) + lead;
                            let width = (f32::from(event.event.position.x) - left) / rem;
                            this.queue_width = width.clamp(QUEUE_LEAST, QUEUE_MOST);
                            restore::set_queue_width(Some(this.queue_width), cx);
                            cx.notify();
                        },
                    ))
                    .children(sidebar_view)
                    .when(show_queue, |body| body.child(queue_column))
                    .when(has_middle, |body| {
                        body.child(
                            v_flex()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .bg(bg)
                                .child(detail_header)
                                .children(strip)
                                .child(h_flex().flex_1().min_h_0().w_full().children(middle))
                                .children(pill.map(|pill| shell::corner().child(pill)))
                                // Floating, inset from the panel's edges so it reads as over it, not part of it.
                                .when_some(floating_agent, |column, agent| {
                                    column.child(shell::floating().child(agent))
                                }),
                        )
                    })
                    .when_some(docked_agent, |body, agent| {
                        body.child(
                            div()
                                .flex_none()
                                .h_full()
                                .bg(bg)
                                .border_l_1()
                                .border_color(hairline)
                                .child(h_flex().size_full().child(agent)),
                        )
                    })
                    .children(sheet),
            )
            .children(
                self.leader
                    .menu()
                    .map(|menu| which_key_for(leader::KEY, &menu, Placement::Bottom, cx)),
            )
            // With the sidebar, what the footer says is at its foot.
            .when(!show_sidebar, |main| {
                main.child(
                    div()
                        .flex_none()
                        .border_t_1()
                        .border_color(hairline)
                        .bg(sidebar_bg)
                        .child(self.footer(cx)),
                )
            })
            // Last, so it's over the rest, and inside `main` so the keys it doesn't use reach the lists' context.
            .children(self.tour.as_ref().map(|(tour, _)| tour.clone()));
        // The date prompt is beside the list, not in it, so the list's keys (f, s, Escape) don't reach past it.
        div()
            .size_full()
            .child(main)
            .when_some(prompt, |this, prompt| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .justify_center()
                        .items_start()
                        .pt(rems(4.5))
                        .child(prompt),
                )
            })
    }
}

/// A button that runs the Command `name`, as its key and its menu item do, so the mouse reaches the same things.
fn command_button(
    id: &'static str,
    label: std::borrow::Cow<'_, str>,
    name: &'static str,
) -> gpui_kit::component::button::Button {
    use gpui_kit::component::Sizable as _;
    gpui_kit::component::button::Button::new(id)
        .small()
        .label(label.into_owned())
        .on_click(move |_, window, cx| {
            window.dispatch_action(Box::new(RunAction { name }), cx);
        })
}
#[cfg(test)]
mod tests {
    // Not a glob: the kit's `test` macro would shadow the `#[test]` it expands to.
    use super::MainView;
    use crate::commands::COMMANDS;
    use crate::guides::Guide;
    use crate::shortcuts::SHORTCUTS;
    use crate::{database, palette, queue, settings, shortcuts, theme};
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext as _, Context, Entity, TestAppContext, VisualTestContext};
    use jiff::Timestamp;
    use redpen_core::{Checks, Pull, Reviewer};

    /// Opens a window under the Root the app runs in, whose own bindings are part of what keys do.
    fn open(cx: &mut TestAppContext) -> (Entity<MainView>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            cx.bind_keys(shortcuts::bindings());
        });
        let view = std::rc::Rc::new(std::cell::RefCell::new(None));
        let (_, cx) = cx.add_window_view(|window, cx: &mut Context<Root>| {
            let main = cx.new(|cx| MainView::new(window, cx));
            *view.borrow_mut() = Some(main.clone());
            Root::new(main, window, cx)
        });
        let view = view.borrow_mut().take().unwrap();
        (view, cx)
    }

    /// Someone else's pull request, number `number`, asking you to review it.
    fn asked(number: u64) -> Pull {
        let at: Timestamp = format!("2026-11-0{number}T09:00:00Z").parse().unwrap();
        Pull {
            account: 1,
            viewer: "me".to_string(),
            repo: "phin-tech/redpen".to_string(),
            number,
            title: format!("Pull {number}"),
            body: format!("Why pull {number} matters."),
            branch: format!("branch-{number}"),
            base: "main".to_string(),
            url: format!("https://github.com/phin-tech/redpen/pull/{number}"),
            author: "ana".to_string(),
            draft: false,
            opened: at,
            activity: at,
            head: "b".to_string(),
            last_commit_at: None,
            last_reply: None,
            requested: vec![Reviewer::User("me".to_string())],
            reviews: vec![],
            checks: Checks::Passing,
            conflicts: false,
            followed: false,
            picked: false,
            labels: vec![],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
            merge: redpen_core::Merge::Unknown,
        }
    }

    /// The window, showing three Direct Requests.
    fn showing_three(cx: &mut TestAppContext) -> (Entity<MainView>, &mut VisualTestContext) {
        cx.update(|cx| {
            database::init(cx);
            queue::init(cx);
            let queue = queue::get(cx).unwrap();
            queue.update(cx, |queue, cx| {
                queue.show(vec![asked(1), asked(2), asked(3)], cx)
            });
        });
        open(cx)
    }

    fn selected(view: &Entity<MainView>, cx: &mut VisualTestContext) -> Option<u64> {
        view.read_with(cx, |view, cx| {
            view.selected_item(cx).map(|item| item.pull.number)
        })
    }

    #[gpui_kit::test]
    fn pull_rows_leave_room_for_a_title_and_metadata_at_narrow_and_standard_widths(
        cx: &mut TestAppContext,
    ) {
        let (_view, cx) = showing_three(cx);
        for width in [480., 900.] {
            cx.simulate_window_resize(
                cx.windows()[0],
                gpui_kit::size(gpui_kit::px(width), gpui_kit::px(640.)),
            );
            let row = cx.debug_bounds("1:phin-tech/redpen#3").unwrap();
            assert!(
                row.size.height >= gpui_kit::px(48.),
                "rows need room for a title and metadata at {width} points: {row:?}"
            );
            assert!(row.left() >= gpui_kit::px(0.));
            assert!(row.right() <= gpui_kit::px(width));
        }
    }

    #[gpui_kit::test]
    fn the_checks_sit_in_a_lane_at_the_start_of_each_row_beside_the_title(cx: &mut TestAppContext) {
        let (_view, cx) = showing_three(cx);
        let lanes: Vec<_> = [
            ("1:phin-tech/redpen#1", "1:phin-tech/redpen#1 checks"),
            ("1:phin-tech/redpen#2", "1:phin-tech/redpen#2 checks"),
            ("1:phin-tech/redpen#3", "1:phin-tech/redpen#3 checks"),
        ]
        .into_iter()
        .map(|(row, lane)| {
            let row = cx.debug_bounds(row).unwrap();
            let lane = cx.debug_bounds(lane).unwrap();
            assert!(
                lane.left() - row.left() < gpui_kit::px(20.),
                "{lane:?} in {row:?}"
            );
            assert!(
                lane.top() - row.top() < gpui_kit::px(16.),
                "{lane:?} in {row:?}"
            );
            lane
        })
        .collect();
        assert!(
            lanes
                .iter()
                .all(|lane| lane.size.width == lanes[0].size.width),
            "the lane is as wide with checks as without, so titles line up: {lanes:?}"
        );
    }

    #[gpui_kit::test]
    fn the_selected_row_has_a_bar_down_its_left_edge(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j");
        cx.run_until_parked();
        let number = selected(&view, cx).expect("a row is selected");
        let key = match number {
            1 => "1:phin-tech/redpen#1",
            2 => "1:phin-tech/redpen#2",
            _ => "1:phin-tech/redpen#3",
        };
        let row = cx.debug_bounds(key).unwrap();
        let bar = cx.debug_bounds("selected-bar").expect("the bar is drawn");
        assert!(
            bar.left() - row.left() < gpui_kit::px(4.),
            "{bar:?} in {row:?}"
        );
        assert!(
            bar.size.width <= gpui_kit::px(4.),
            "a line, not a block: {bar:?}"
        );
        assert!(
            bar.size.height >= row.size.height / 2.,
            "most of the row's height: {bar:?} in {row:?}"
        );
    }

    #[test]
    fn the_checks_are_said_in_words_as_well_as_drawn() {
        assert_eq!(
            super::checks_said(Checks::Failing).as_deref(),
            Some("Checks failing")
        );
        assert_eq!(
            super::checks_said(Checks::Pending).as_deref(),
            Some("Checks running")
        );
        assert_eq!(
            super::checks_said(Checks::Passing).as_deref(),
            Some("Checks passing")
        );
        assert_eq!(super::checks_said(Checks::None), None);
    }

    #[gpui_kit::test]
    fn return_shows_the_selected_pull_beside_the_lists(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        assert!(cx.debug_bounds("preview").is_none());
        cx.simulate_keystrokes("enter");
        let preview = cx.debug_bounds("preview").expect("the preview is drawn");
        let row = cx.debug_bounds("1:phin-tech/redpen#1").unwrap();
        assert!(preview.left() >= row.right(), "{preview:?} beside {row:?}");
        assert_eq!(
            selected(&view, cx),
            Some(1),
            "opening it selects the first row"
        );
        cx.simulate_keystrokes("j ctrl-d ctrl-u enter");
        assert_eq!(selected(&view, cx), Some(2));
        assert!(cx.debug_bounds("preview").is_none());
    }

    fn step(view: &Entity<MainView>, cx: &mut VisualTestContext) -> Option<usize> {
        view.read_with(cx, |view, cx| {
            view.tour
                .as_ref()
                .and_then(|(tour, _)| tour.read(cx).step())
        })
    }

    #[gpui_kit::test]
    fn the_tour_keeps_return_and_escape_from_the_lists_and_shows_a_preview_to_point_at(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = showing_three(cx);
        view.update_in(cx, |view, window, cx| {
            view.begin_tour(Guide::Overview, window, cx)
        });
        cx.run_until_parked();
        assert_eq!(step(&view, cx), Some(0), "it starts by itself");
        cx.simulate_keystrokes("enter");
        assert_eq!(step(&view, cx), Some(1));
        assert!(
            cx.debug_bounds("preview").is_none(),
            "Return didn't reach the lists"
        );
        cx.simulate_keystrokes("right right");
        assert_eq!(step(&view, cx), Some(3));
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("preview").is_some(),
            "there's a preview to point at"
        );
        cx.simulate_keystrokes("escape");
        assert_eq!(
            step(&view, cx),
            None,
            "Escape ends it, and doesn't hide the window"
        );
        cx.simulate_keystrokes("j");
        assert!(
            selected(&view, cx).is_some(),
            "and the lists have their keys back"
        );
    }

    #[gpui_kit::test]
    fn the_review_guide_opens_the_changes_and_closes_them_when_it_ends(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        view.update_in(cx, |view, window, cx| {
            view.begin_tour(Guide::Review, window, cx)
        });
        cx.run_until_parked();
        let open = |view: &Entity<MainView>, cx: &mut VisualTestContext| {
            view.read_with(cx, |view, _| view.changes.is_some())
        };
        assert!(!open(&view, cx));
        cx.simulate_keystrokes("right right");
        cx.run_until_parked();
        assert_eq!(step(&view, cx), Some(2), "at the files");
        assert!(open(&view, cx), "the changes are open to point at");
        cx.simulate_keystrokes("right right right right");
        cx.run_until_parked();
        assert_eq!(step(&view, cx), Some(6), "at the last step, the review");
        cx.simulate_keystrokes("right");
        assert_eq!(step(&view, cx), None, "going on from the last step ends it");
        assert!(!open(&view, cx), "and puts the lists back");
    }

    #[gpui_kit::test]
    fn slash_filters_and_keys_in_the_bar_are_typing(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("/");
        cx.simulate_input("pull 2 j");
        let moved = view.read_with(cx, |view, _| view.selected.clone());
        assert_eq!(moved, None, "j typed, not moved");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let shown = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| {
                view.lists(cx)
                    .rows()
                    .map(|item| item.pull.number)
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(shown(cx), Vec::<u64>::new(), "no title has a j");
        cx.update(|window, cx| {
            let filter = view.read(cx).filter.clone();
            filter.update(cx, |bar, cx| bar.clear(window, cx));
        });
        assert_eq!(shown(cx), [1, 2, 3]);
        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input("pull 2");
        cx.simulate_keystrokes("enter escape");
        assert_eq!(shown(cx), [2]);
        cx.simulate_keystrokes("j");
        assert_eq!(selected(&view, cx), Some(2), "escape went back to the list");
    }

    #[gpui_kit::test]
    fn a_launch_shows_what_was_cached_before_the_forges_answer(cx: &mut TestAppContext) {
        cx.update(|cx| {
            database::init(cx);
            database::add_account(
                redpen_core::Forge::GitHub,
                "github.com",
                "me",
                redpen_core::TokenSource::Gh,
                cx,
            );
            let account = database::accounts(cx)[0].id;
            let cached: Vec<Pull> = [1, 2]
                .map(|number| Pull {
                    account,
                    ..asked(number)
                })
                .into();
            database::cache_pulls(account, &cached, cx);
            queue::init(cx);
        });
        let (view, cx) = open(cx);
        let shown = view.read_with(cx, |view, cx| {
            view.lists(cx)
                .rows()
                .map(|item| item.pull.number)
                .collect::<Vec<_>>()
        });
        assert_eq!(shown, [1, 2]);
    }

    #[gpui_kit::test]
    fn a_saved_search_comes_back_with_its_key(cx: &mut TestAppContext) {
        cx.update(settings::in_memory);
        let (view, cx) = showing_three(cx);
        let shown = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| {
                view.lists(cx)
                    .rows()
                    .map(|item| item.pull.number)
                    .collect::<Vec<_>>()
            })
        };
        cx.simulate_keystrokes("cmd-shift-s");
        cx.run_until_parked();
        assert!(
            cx.update(|_, cx| settings::current(cx).searches.is_empty()),
            "nothing to save"
        );
        cx.simulate_keystrokes("/");
        cx.simulate_input("pull 2");
        cx.simulate_keystrokes("enter escape cmd-shift-s");
        cx.run_until_parked();
        cx.simulate_input("Two");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let kept = cx.update(|_, cx| settings::current(cx).searches);
        assert_eq!(kept.len(), 1);
        assert_eq!(
            (kept[0].name.as_str(), kept[0].query.as_str()),
            ("Two", "pull 2")
        );
        cx.update(|window, cx| {
            let filter = view.read(cx).filter.clone();
            filter.update(cx, |bar, cx| bar.clear(window, cx));
        });
        assert_eq!(shown(cx), [1, 2, 3]);
        cx.simulate_keystrokes("cmd-1");
        assert_eq!(shown(cx), [2]);
        cx.simulate_keystrokes("j");
        assert_eq!(
            selected(&view, cx),
            Some(2),
            "back in the list, not the bar"
        );
    }

    #[gpui_kit::test]
    fn the_filter_bar_suggests_states(cx: &mut TestAppContext) {
        let (_, cx) = showing_three(cx);
        cx.simulate_keystrokes("/");
        cx.simulate_input("is:f");
        cx.run_until_parked();
        assert!(cx.debug_bounds("filter-suggestion-0").is_some());
    }

    #[gpui_kit::test]
    fn the_filter_bar_still_suggests_after_a_filter_is_set(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("/");
        cx.simulate_input("author:");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("ma");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("filter-suggestion-0").is_some(),
            "after a pill made in the bar"
        );
        let filters = super::Filters::from_query("author:me", &redpen_core::filter_kinds());
        view.update_in(cx, |view, window, cx| {
            view.show_filters(filters, window, cx)
        });
        cx.simulate_keystrokes("/");
        cx.simulate_input("ma");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("filter-suggestion-0").is_some(),
            "after a pill set from a Saved Search"
        );
    }

    #[gpui_kit::test]
    fn tab_moves_the_keys_into_the_preview_and_back(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("tab");
        let state = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, _| (view.preview, view.in_preview))
        };
        assert_eq!(state(cx), (true, true), "tab opens the preview and goes in");
        cx.simulate_keystrokes("j j");
        assert_eq!(
            selected(&view, cx),
            Some(1),
            "j scrolls the preview, not the list"
        );
        cx.simulate_keystrokes("shift-j");
        assert_eq!(selected(&view, cx), Some(2), "J goes on to the next");
        cx.simulate_keystrokes("tab");
        assert_eq!(state(cx), (true, false));
        cx.simulate_keystrokes("j");
        assert_eq!(selected(&view, cx), Some(3));
        cx.simulate_keystrokes("tab escape");
        assert_eq!(
            state(cx),
            (true, false),
            "escape steps out, and doesn't hide the app"
        );
    }

    #[gpui_kit::test]
    fn f_shows_the_pull_over_the_whole_window(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("f");
        cx.run_until_parked();
        let sheet = cx.debug_bounds("sheet").expect("the sheet is drawn");
        assert_eq!(
            sheet.left(),
            gpui_kit::px(0.),
            "{sheet:?} starts at the window's edge"
        );
        assert!(
            cx.debug_bounds("1:phin-tech/redpen#1").is_none(),
            "the queue isn't drawn under it"
        );
        cx.simulate_keystrokes("j shift-j");
        assert_eq!(selected(&view, cx), Some(2));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("sheet").is_none());
        assert!(!view.read_with(cx, |view, _| view.in_preview));
    }

    #[gpui_kit::test]
    fn the_filter_is_hidden_while_the_sheet_covers_the_lists_it_narrows(cx: &mut TestAppContext) {
        let (_view, cx) = showing_three(cx);
        assert!(cx.debug_bounds("filter").is_some());
        cx.simulate_keystrokes("f");
        cx.run_until_parked();
        assert!(cx.debug_bounds("filter").is_none());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("filter").is_some());
    }

    /// A scroll of `dy` points with the pointer `x` points from the window's left, halfway down, after a move there,
    /// as a trackpad sends.
    fn scroll_at(cx: &mut VisualTestContext, x: f32, dy: f32) {
        use gpui_kit::{Modifiers, ScrollDelta, ScrollEvent, TouchPhase, point, px};
        let at = point(px(x), px(320.));
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(-dy))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            ..ScrollEvent::default()
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_click_on_a_pull_request_selects_and_shows_it_beside_the_queue(cx: &mut TestAppContext) {
        let pulls: Vec<Pull> = (1..=3)
            .map(|number| Pull {
                number,
                title: format!("Pull {number}"),
                branch: format!("branch-{number}"),
                url: format!("https://github.com/phin-tech/redpen/pull/{number}"),
                ..asked(1)
            })
            .collect();
        // Leaked, as the inspector's names are kept for good, which a test that ends at once can afford.
        let second: &'static str = pulls[1].key().leak();
        cx.update(|cx| {
            database::init(cx);
            queue::init(cx);
            let queue = queue::get(cx).unwrap();
            queue.update(cx, |queue, cx| queue.show(pulls, cx));
        });
        let (view, cx) = open(cx);
        let click = |cx: &mut VisualTestContext| {
            let row = cx.debug_bounds(second).expect("its row");
            cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
            cx.run_until_parked();
        };
        click(cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.selected.as_deref(), Some(second));
            assert!(view.preview, "shown, not opened in the browser");
        });
        click(cx);
        assert!(
            view.read_with(cx, |view, _| view.preview),
            "a click on it again leaves it shown, as the middle column is where it's read"
        );
    }

    #[gpui_kit::test]
    fn a_click_on_another_pull_request_with_the_changes_open_shows_its_changes(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::restore::in_memory);
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.simulate_keystrokes("j c");
        run(&view, "queue.toggle", cx);
        cx.run_until_parked();
        let showing = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .and_then(|changes| changes.read(cx).pull_key())
            })
        };
        assert_eq!(showing(cx).as_deref(), Some("1:phin-tech/redpen#1"));
        let row = cx
            .debug_bounds("1:phin-tech/redpen#2")
            .expect("the queue is beside the changes");
        cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(showing(cx).as_deref(), Some("1:phin-tech/redpen#2"));
    }

    #[gpui_kit::test]
    fn the_switch_over_a_pull_request_shows_its_description_changes_or_checks(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        let showing = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.showing());
        cx.simulate_keystrokes("j");
        cx.run_until_parked();
        assert_eq!(showing(cx), super::Showing::Description);
        assert!(
            cx.debug_bounds("switcher").is_some(),
            "the switch is over the description"
        );
        cx.simulate_keystrokes("shift-c");
        cx.run_until_parked();
        assert_eq!(showing(cx), super::Showing::Checks);
        assert!(cx.debug_bounds("checks").is_some());
        let asked = view.read_with(cx, |view, cx| {
            let item = view.active_item(cx).expect("a pull request showing");
            view.queue
                .as_ref()
                .is_some_and(|queue| queue.read(cx).checks(&item.pull).is_some())
        });
        assert!(asked, "the checks are asked for as they're shown");
        cx.simulate_keystrokes("c");
        cx.run_until_parked();
        assert_eq!(showing(cx), super::Showing::Changes);
        assert!(
            cx.debug_bounds("switcher").is_some(),
            "the switch is over the changes too"
        );
        // Run as the menu runs it: with no diff fetched in a test, the changes' keys have nowhere drawn to start from.
        run(&view, "queue.description", cx);
        assert_eq!(showing(cx), super::Showing::Description);
        cx.simulate_keystrokes("shift-c i");
        cx.run_until_parked();
        assert_eq!(showing(cx), super::Showing::Description);
        cx.simulate_keystrokes("shift-c escape");
        cx.run_until_parked();
        assert_eq!(
            showing(cx),
            super::Showing::Description,
            "Escape steps back from the checks"
        );
    }

    #[gpui_kit::test]
    fn moving_through_the_queue_with_the_checks_showing_shows_each_ones_checks(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.simulate_keystrokes("j shift-c j");
        cx.run_until_parked();
        let (showing, key) = view.read_with(cx, |view, cx| {
            (
                view.showing(),
                view.active_item(cx).map(|item| item.pull.key()),
            )
        });
        assert_eq!(showing, super::Showing::Checks);
        assert_eq!(key.as_deref(), Some("1:phin-tech/redpen#2"));
    }

    /// Runs Command `name` in the view, as its menu item does.
    fn run(view: &Entity<MainView>, name: &'static str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| view.update(cx, |view, cx| view.run(name, window, cx)));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn the_filter_leaves_a_tabs_open_changes_on_their_own_pull_request(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.simulate_keystrokes("j cmd-enter c");
        // Run as the menu runs it: with no diff fetched in a test, the changes' keys have nowhere drawn to start from.
        run(&view, "queue.filter", cx);
        cx.simulate_input("\"pull 2\"");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let (showing, asked) = view.read_with(cx, |view, cx| {
            (
                view.changes
                    .as_ref()
                    .and_then(|changes| changes.read(cx).pull_key()),
                view.shown_item(cx).map(|item| item.pull.key()),
            )
        });
        assert_eq!(showing.as_deref(), Some("1:phin-tech/redpen#1"));
        assert_eq!(
            asked.as_deref(),
            Some("1:phin-tech/redpen#1"),
            "#1's tab is still the one showing, so it's what's asked about, though the filter hides its row"
        );
    }

    /// The tabs' pull requests' numbers, in order, with whether each is kept, and which one shows.
    fn tabs(
        view: &Entity<MainView>,
        cx: &mut VisualTestContext,
    ) -> (Vec<(u64, bool)>, Option<usize>) {
        view.read_with(cx, |view, cx| {
            let tabs = view
                .tabs
                .iter()
                .map(|tab| {
                    let number = view
                        .find_item(&tab.key, cx)
                        .map_or(0, |item| item.pull.number);
                    (number, tab.kept)
                })
                .collect();
            (tabs, view.active)
        })
    }

    #[gpui_kit::test]
    fn moving_through_the_queue_moves_one_tab_rather_than_opening_one_each(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j j j");
        cx.run_until_parked();
        assert_eq!(tabs(&view, cx), (vec![(3, false)], Some(0)));
    }

    #[gpui_kit::test]
    fn opening_the_changes_alone_opens_no_tab(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.simulate_keystrokes("j c");
        cx.run_until_parked();
        assert_eq!(tabs(&view, cx), (vec![(1, false)], Some(0)));
        assert!(
            cx.debug_bounds("tabs").is_none(),
            "the tab following the selection isn't drawn, so there's no strip"
        );
    }

    #[gpui_kit::test]
    fn a_cmd_click_on_a_row_opens_it_in_a_tab_and_a_click_only_shows_it(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        let row = cx.debug_bounds("1:phin-tech/redpen#1").expect("its row");
        cx.simulate_click(row.center(), gpui_kit::Modifiers::command());
        cx.run_until_parked();
        assert_eq!(tabs(&view, cx), (vec![(1, true)], Some(0)));
        assert!(
            cx.debug_bounds("tabs").is_some(),
            "a tab opened shows the strip"
        );
        let row = cx.debug_bounds("1:phin-tech/redpen#2").expect("its row");
        cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            tabs(&view, cx),
            (vec![(1, true), (2, false)], Some(1)),
            "a click only shows it"
        );
    }

    #[gpui_kit::test]
    fn each_tab_keeps_its_own_changes(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.simulate_keystrokes("j cmd-enter c");
        cx.run_until_parked();
        assert_eq!(tabs(&view, cx), (vec![(1, true)], Some(0)));
        // On to #2, as the palette's `#` or a link goes, which opens a tab of its own beside #1's, its description
        // showing.
        view.update_in(cx, |view, window, cx| {
            view.select_key("1:phin-tech/redpen#2", window, cx)
        });
        cx.run_until_parked();
        assert_eq!(tabs(&view, cx), (vec![(1, true), (2, false)], Some(1)));
        assert!(
            view.read_with(cx, |view, _| view.changes.is_none()),
            "#2 shows its description, as #1's changes were kept in #1's tab"
        );
        run(&view, "tab.previous", cx);
        let showing = view.read_with(cx, |view, cx| {
            view.changes
                .as_ref()
                .and_then(|changes| changes.read(cx).pull_key())
        });
        assert_eq!(
            showing.as_deref(),
            Some("1:phin-tech/redpen#1"),
            "#1's changes as they were left"
        );
        assert_eq!(selected(&view, cx), Some(1), "and its row selected again");
    }

    #[gpui_kit::test]
    fn closing_a_tab_shows_the_one_beside_it_and_the_last_leaves_nothing_selected(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j");
        run(&view, "tab.keep", cx);
        cx.simulate_keystrokes("j");
        cx.run_until_parked();
        assert_eq!(tabs(&view, cx), (vec![(1, true), (2, false)], Some(1)));
        run(&view, "tab.close", cx);
        assert_eq!(tabs(&view, cx), (vec![(1, true)], Some(0)));
        assert_eq!(selected(&view, cx), Some(1));
        run(&view, "tab.close", cx);
        assert_eq!(tabs(&view, cx), (vec![], None));
        assert!(view.read_with(cx, |view, _| view.selected.is_none()));
    }

    #[gpui_kit::test]
    fn a_kept_tab_the_filter_hides_is_still_what_commands_act_on(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.simulate_keystrokes("j cmd-enter c");
        run(&view, "queue.filter", cx);
        cx.simulate_input("\"pull 2\"");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        run(&view, "queue.copy", cx);
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(
            copied.as_deref(),
            Some("https://github.com/phin-tech/redpen/pull/1"),
            "#1's tab shows, so it's #1's address, not the first row's"
        );
    }

    #[gpui_kit::test]
    fn close_window_closes_the_window_though_tabs_are_open(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j");
        run(&view, "tab.keep", cx);
        let before = cx.windows().len();
        run(&view, "file.close", cx);
        assert_eq!(cx.windows().len(), before - 1);
    }

    #[gpui_kit::test]
    fn kept_tabs_come_back_as_they_were_left_the_one_showing_showing_again(
        cx: &mut TestAppContext,
    ) {
        use redpen_core::OpenTab;
        let pull = |number: u64, changes: bool| OpenTab::Pull {
            key: format!("1:phin-tech/redpen#{number}"),
            changes,
        };
        cx.update(crate::restore::in_memory);
        cx.update(|cx| crate::restore::set_tabs(vec![pull(3, false), pull(2, true)], Some(1), cx));
        let (view, cx) = showing_three(cx);
        view.update_in(cx, |view, window, cx| {
            view.keeps_tabs = true;
            view.reopen_tabs(window, cx);
        });
        cx.run_until_parked();
        assert_eq!(tabs(&view, cx), (vec![(3, true), (2, true)], Some(1)));
        assert_eq!(selected(&view, cx), Some(2), "its row selected");
        let showing = view.read_with(cx, |view, cx| {
            view.changes
                .as_ref()
                .and_then(|changes| changes.read(cx).pull_key())
        });
        assert_eq!(
            showing.as_deref(),
            Some("1:phin-tech/redpen#2"),
            "with its changes open, as they were"
        );

        run(&view, "tab.previous", cx);
        let kept = cx.update(|_, cx| crate::restore::tabs(cx));
        assert_eq!(kept, (vec![pull(3, false), pull(2, true)], Some(0)));
    }

    #[gpui_kit::test]
    fn writing_in_the_changes_keeps_their_tab(cx: &mut TestAppContext) {
        cx.update(crate::restore::in_memory);
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.simulate_keystrokes("j c");
        run(&view, "queue.toggle", cx);
        cx.run_until_parked();
        // A click on another row with the changes open shows its changes, in the tab that follows the selection.
        let row = cx.debug_bounds("1:phin-tech/redpen#2").expect("its row");
        cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(tabs(&view, cx), (vec![(2, false)], Some(0)));
        view.update(cx, |view, cx| {
            let changes = view.changes.clone().expect("#2's changes");
            changes.update(cx, |_, cx| cx.emit(crate::changes::Wrote));
        });
        cx.run_until_parked();
        assert_eq!(tabs(&view, cx), (vec![(2, true)], Some(0)));
    }

    #[gpui_kit::test]
    fn escape_with_nothing_open_leaves_the_window_as_it_is(cx: &mut TestAppContext) {
        let (_view, cx) = showing_three(cx);
        cx.simulate_keystrokes("escape q");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("filter").is_some(),
            "the window is still there, its queue showing"
        );
        let bound = SHORTCUTS
            .iter()
            .filter(|(key, _, _)| *key == "escape" || *key == "q")
            .all(|(_, name, _)| *name != "app.hide");
        assert!(bound, "neither hides the app; ⌘H does");
    }

    #[gpui_kit::test]
    fn cmd_b_puts_the_queue_away_while_a_pull_request_is_shown(cx: &mut TestAppContext) {
        cx.update(crate::restore::in_memory);
        let (_view, cx) = showing_three(cx);
        cx.simulate_keystrokes("cmd-b");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("filter").is_some(),
            "with nothing selected, the queue is all there is to show"
        );
        cx.simulate_keystrokes("j");
        cx.run_until_parked();
        assert!(cx.debug_bounds("filter").is_none(), "put away");
        assert!(
            cx.debug_bounds("preview").is_some(),
            "the pull request in its place"
        );
        cx.simulate_keystrokes("cmd-b");
        cx.run_until_parked();
        assert!(cx.debug_bounds("filter").is_some(), "back again");
    }

    #[gpui_kit::test]
    fn the_changes_have_the_window_until_the_queue_is_asked_for_beside_them(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::restore::in_memory);
        let (view, cx) = showing_three(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.simulate_keystrokes("j c");
        cx.run_until_parked();
        assert!(cx.debug_bounds("filter").is_none(), "the queue steps aside");
        run(&view, "queue.toggle", cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("filter").is_some(), "asked for beside them");
        run(&view, "view.back", cx);
        cx.simulate_keystrokes("c");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("filter").is_some(),
            "still beside the changes opened again"
        );
        run(&view, "queue.toggle", cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("filter").is_none(), "and away again");
        run(&view, "view.back", cx);
        assert!(
            cx.debug_bounds("filter").is_some(),
            "back once they're put away"
        );
    }

    #[gpui_kit::test]
    fn the_queue_makes_way_for_the_changes_in_a_narrow_window(cx: &mut TestAppContext) {
        cx.update(crate::restore::in_memory);
        cx.update(|cx| crate::restore::set_queue_beside_changes(true, cx));
        let (view, cx) = showing_three(cx);
        let width = |cx: &mut VisualTestContext, width: f32| {
            cx.simulate_window_resize(
                cx.windows()[0],
                gpui_kit::size(gpui_kit::px(width), gpui_kit::px(800.)),
            );
            cx.run_until_parked();
        };
        width(cx, 1280.);
        cx.simulate_keystrokes("j c");
        cx.run_until_parked();
        assert!(cx.debug_bounds("filter").is_some(), "beside the changes");
        width(cx, 700.);
        assert!(cx.debug_bounds("filter").is_none(), "under the changes");
        run(&view, "view.back", cx);
        assert!(
            cx.debug_bounds("filter").is_some(),
            "back once they're put away"
        );
    }

    #[gpui_kit::test]
    fn passing_over_a_pull_request_leaves_what_changed_on_it_marked(cx: &mut TestAppContext) {
        cx.update(|cx| {
            database::init(cx);
            queue::init(cx);
            let mut earlier = asked(1);
            earlier.comments = 0;
            database::look(&earlier, cx);
            let mut now = asked(1);
            now.comments = 2;
            let queue = queue::get(cx).unwrap();
            queue.update(cx, |queue, cx| queue.show(vec![now, asked(2)], cx));
        });
        let (view, cx) = open(cx);
        cx.simulate_keystrokes("j j");
        let changed = view.read_with(cx, |view, cx| {
            view.lists(cx)
                .rows()
                .filter(|item| !item.changes.is_empty())
                .map(|item| item.pull.number)
                .collect::<Vec<_>>()
        });
        assert_eq!(changed, [1], "shown in passing isn't read");
    }

    #[gpui_kit::test]
    fn a_scroll_over_the_changes_or_the_sheet_leaves_the_queue_where_it_was(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            database::init(cx);
            queue::init(cx);
            let pulls = (1..=200)
                .map(|number| Pull {
                    number,
                    title: format!("Pull {number}"),
                    branch: format!("branch-{number}"),
                    url: format!("https://github.com/phin-tech/redpen/pull/{number}"),
                    ..asked(1)
                })
                .collect();
            let queue = queue::get(cx).unwrap();
            queue.update(cx, |queue, cx| queue.show(pulls, cx));
        });
        let (view, cx) = open(cx);
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(640.)),
        );
        let rows = |view: &Entity<MainView>, cx: &mut VisualTestContext| {
            view.read_with(cx, |view, _| view.scroll.offset().y)
        };
        // Over the queue, which is the left column.
        scroll_at(cx, 150., 200.);
        assert!(
            rows(&view, cx) < gpui_kit::px(-100.),
            "the lists scroll by themselves"
        );
        cx.simulate_keystrokes("j");
        for (open, close) in [("c", "escape"), ("f", "escape")] {
            cx.simulate_keystrokes(open);
            cx.run_until_parked();
            let before = rows(&view, cx);
            // Over the middle column, where the changes are, or over the sheet.
            scroll_at(cx, 600., 200.);
            assert_eq!(rows(&view, cx), before, "after {open}, the lists moved");
            cx.simulate_keystrokes(close);
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn what_changed_shows_until_you_read_it_and_move_on(cx: &mut TestAppContext) {
        cx.update(|cx| {
            database::init(cx);
            queue::init(cx);
            let mut earlier = asked(1);
            earlier.comments = 0;
            database::look(&earlier, cx);
            let mut now = asked(1);
            now.comments = 2;
            let queue = queue::get(cx).unwrap();
            queue.update(cx, |queue, cx| queue.show(vec![now, asked(2)], cx));
        });
        let (view, cx) = open(cx);
        let changed = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| {
                view.lists(cx)
                    .rows()
                    .filter(|item| !item.changes.is_empty())
                    .map(|item| item.pull.number)
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(changed(cx), [1]);
        cx.simulate_keystrokes("enter");
        assert_eq!(changed(cx), [1], "still news while you read it");
        cx.simulate_keystrokes("j");
        assert_eq!(changed(cx), Vec::<u64>::new(), "seen once you move on");
    }

    #[gpui_kit::test]
    fn a_dash_in_the_filter_leaves_things_out(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("/");
        cx.simulate_input("-\"pull 2\"");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let shown = view.read_with(cx, |view, cx| {
            view.lists(cx)
                .rows()
                .map(|item| item.pull.number)
                .collect::<Vec<_>>()
        });
        assert_eq!(shown, [1, 3]);
    }

    #[gpui_kit::test]
    fn m_puts_marks_on_beside_one_another_again_takes_one_off_and_m_x_takes_all(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = showing_three(cx);
        let marks = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| {
                view.selected_item(cx)
                    .map(|item| item.marks)
                    .unwrap_or_default()
            })
        };
        cx.simulate_keystrokes("j m w");
        assert_eq!(marks(cx), ["waiting-for-author"]);
        cx.simulate_keystrokes("m b m r");
        assert_eq!(marks(cx), ["waiting-for-author", "blocked", "reviewed"]);
        cx.simulate_keystrokes("m b");
        assert_eq!(marks(cx), ["waiting-for-author", "reviewed"]);
        cx.simulate_keystrokes("m x");
        assert!(marks(cx).is_empty());
    }

    #[gpui_kit::test]
    fn the_examples_can_be_marked_and_snoozed_without_touching_your_own(cx: &mut TestAppContext) {
        let (_yours, cx) = showing_three(cx);
        let examples = cx.update(|_, cx| queue::examples(cx)).unwrap();
        let shown = examples.read_with(cx, |queue, _| queue.lists.rows().count());
        let (view, cx) = cx.add_window_view(|window, cx: &mut Context<Root>| {
            let shared = examples.clone();
            let main = cx.new(|cx| MainView::over(Some(shared), window, cx));
            Root::new(main, window, cx)
        });
        let _ = view;
        cx.simulate_keystrokes("j m r j d");
        let (marked, rows) = examples.read_with(cx, |queue, _| {
            let marked = queue
                .lists
                .rows()
                .filter(|item| item.marks.contains(&"reviewed".to_string()))
                .count();
            (marked, queue.lists.rows().count())
        });
        assert_eq!(marked, 1, "marked among the examples");
        assert_eq!(rows, shown - 1, "and one dismissed");
        let yours = cx.update(|_, cx| database::marks(cx));
        assert!(yours.is_empty(), "nothing kept in your database: {yours:?}");
        let held = cx.update(|_, cx| queue::get(cx).unwrap().read(cx).lists.held);
        assert_eq!(held, 0, "nothing of yours dismissed");
    }

    #[gpui_kit::test]
    fn x_w_excludes_the_repository_for_a_week_and_u_brings_it_back(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.update(|_, cx| settings::in_memory(cx));
        let rows = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| view.lists(cx).rows().count())
        };
        assert_eq!(rows(cx), 3);
        cx.simulate_keystrokes("j x w");
        assert_eq!(rows(cx), 0, "all three are in that repository");
        let excluded = cx.update(|_, cx| settings::current(cx).excluded);
        assert_eq!(excluded.len(), 1);
        assert_eq!(excluded[0].repo, "phin-tech/redpen");
        let week = excluded[0]
            .until
            .unwrap()
            .duration_since(jiff::Timestamp::now());
        assert!(
            week > jiff::SignedDuration::from_hours(24 * 6),
            "about a week: {week:?}"
        );
        let counted = cx.update(|_, cx| queue::get(cx).unwrap().read(cx).excluded);
        assert_eq!(counted, 3);
        cx.simulate_keystrokes("u");
        assert_eq!(rows(cx), 3);
        assert!(cx.update(|_, cx| settings::current(cx).excluded.is_empty()));
    }

    #[gpui_kit::test]
    fn excluding_among_the_examples_keeps_to_them(cx: &mut TestAppContext) {
        let (_yours, cx) = showing_three(cx);
        cx.update(|_, cx| settings::in_memory(cx));
        let examples = cx.update(|_, cx| queue::examples(cx)).unwrap();
        let (_, cx) = cx.add_window_view(|window, cx: &mut Context<Root>| {
            let main = cx.new(|cx| MainView::over(Some(examples.clone()), window, cx));
            Root::new(main, window, cx)
        });
        let before = examples.read_with(cx, |queue, _| queue.lists.rows().count());
        cx.simulate_keystrokes("j x x");
        let after = examples.read_with(cx, |queue, _| queue.lists.rows().count());
        assert!(after < before, "{before} then {after}");
        assert!(
            cx.update(|_, cx| settings::current(cx).excluded.is_empty()),
            "yours untouched"
        );
    }

    #[test]
    fn grouped_by_repository_each_repository_has_a_heading_to_scroll_past() {
        use super::headings_before;
        let pull = |number: u64, repo: &str| Pull {
            repo: repo.to_string(),
            ..asked(number)
        };
        let lists = redpen_core::Lists::make(
            vec![pull(1, "a/a"), pull(2, "a/a"), pull(3, "b/b")],
            &std::collections::HashMap::new(),
            Timestamp::now(),
        )
        .grouped_by_repo();
        use redpen_core::Group;
        assert_eq!(
            headings_before(&lists, 0, Group::Nothing),
            1,
            "the section's"
        );
        assert_eq!(headings_before(&lists, 2, Group::Nothing), 1);
        assert_eq!(headings_before(&lists, 0, Group::Repo), 2, "and a/a's");
        assert_eq!(headings_before(&lists, 1, Group::Repo), 2);
        assert_eq!(headings_before(&lists, 2, Group::Repo), 3, "and b/b's");
    }

    /// A clone of its own in the temporary folder, `main` committed and the branch `lease` off it, kept from the
    /// owner's own git settings.
    fn clone(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("redpen-view-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(root.join("pool.rs"), "fn run() {}\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "Start"]);
        git(&["switch", "--quiet", "-c", "lease"]);
        root
    }

    #[gpui_kit::test]
    fn a_file_marked_viewed_folds_until_its_changes_change(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        let root = clone("viewed");
        std::fs::write(root.join("lease.rs"), "pub fn lease() {}\n").unwrap();
        let checkout = redpen_core::local::Checkout::open(&root).unwrap();
        view.update_in(cx, |view, window, cx| view.open_local(checkout, window, cx));
        cx.run_until_parked();
        let state = |view: &Entity<MainView>, cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .viewed_and_folded("lease.rs", cx)
            })
        };
        assert_eq!(state(&view, cx), (false, false));
        run(&view, "changes.viewed", cx);
        cx.run_until_parked();
        assert_eq!(state(&view, cx), (true, true), "marked, it's folded away");

        // Changed again, it has something new to read.
        std::fs::write(root.join("lease.rs"), "pub fn lease() -> u8 { 1 }\n").unwrap();
        cx.simulate_keystrokes("cmd-r");
        cx.run_until_parked();
        assert_eq!(state(&view, cx), (false, false));
    }

    #[gpui_kit::test]
    fn local_changes_open_over_the_lists_read_again_on_refresh_and_send_rounds_to_the_agent(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = showing_three(cx);
        let root = clone("open");
        std::fs::write(root.join("lease.rs"), "pub fn lease() {}\n").unwrap();
        let checkout = redpen_core::local::Checkout::open(&root).unwrap();
        view.update_in(cx, |view, window, cx| view.open_local(checkout, window, cx));
        cx.run_until_parked();
        let shown = |view: &Entity<MainView>, cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| {
                view.changes.as_ref().unwrap().read(cx).shown()
            })
        };
        assert_eq!(shown(&view, cx).0, ["lease.rs"]);

        // Changed in an editor or by an agent, then refreshed.
        std::fs::write(root.join("pool.rs"), "fn run() {\n    lease();\n}\n").unwrap();
        cx.simulate_keystrokes("cmd-r");
        cx.run_until_parked();
        // In path order, as the file list groups them, not the order git gave them in.
        assert_eq!(shown(&view, cx).0, ["lease.rs", "pool.rs"]);

        // A round of feedback goes to the agent, for `redpen poll` to hand over, not to a forge.
        cx.simulate_keystrokes("cmd-enter");
        cx.run_until_parked();
        cx.simulate_input("Release the lease after every job.");
        cx.simulate_keystrokes("cmd-enter");
        cx.run_until_parked();
        let said = shown(&view, cx).1.unwrap_or_default();
        assert!(said.starts_with("Sent."), "{said}");
        let key = redpen_core::local::Checkout::open(&root).unwrap().key();
        let round = cx.update(|_, cx| {
            database::with_in(None, cx, "no round", |database| database.take_round(&key))
        });
        let round = round.expect("a round, kept for poll");
        assert!(
            round.text.contains("Release the lease after every job."),
            "{}",
            round.text
        );

        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |view, _| view.changes.is_none()));
    }

    #[gpui_kit::test]
    fn s_s_snoozes_until_a_time_typed_into_the_date_prompt(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j s s");
        cx.run_until_parked();
        // The prompt reads keys as they're pressed. "Next" keeps the day ahead of us whatever day the test runs, as
        // "fri" would not on a Friday evening.
        cx.simulate_keystrokes("n e x t space f r i space 3 p m enter");
        cx.run_until_parked();
        let (held, full) = view.read_with(cx, |view, cx| {
            (queue::get(cx).unwrap().read(cx).lists.held, view.full)
        });
        assert_eq!(held, 1, "snoozed");
        assert!(!full, "the f in fri was typed, not a key for the list");
        let open = cx.update(gpui_kit::component::WindowExt::has_active_dialog);
        assert!(!open, "the prompt closed");
    }

    #[gpui_kit::test]
    fn x_t_excludes_until_a_time_typed_and_escape_changes_nothing(cx: &mut TestAppContext) {
        let (_view, cx) = showing_three(cx);
        cx.update(|_, cx| settings::in_memory(cx));
        cx.simulate_keystrokes("j x t");
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.update(|_, cx| settings::current(cx).excluded.is_empty()));
        cx.simulate_keystrokes("x t");
        cx.run_until_parked();
        cx.simulate_keystrokes("+ 3 d enter");
        cx.run_until_parked();
        let excluded = cx.update(|_, cx| settings::current(cx).excluded);
        assert_eq!(excluded.len(), 1);
        let left = excluded[0].until.unwrap().duration_since(Timestamp::now());
        assert!(
            left > jiff::SignedDuration::from_hours(24 * 2),
            "about three days: {left:?}"
        );
    }

    #[gpui_kit::test]
    fn mark_asks_for_a_word_of_your_own(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j m m");
        // The box takes focus when the dialog's first drawn.
        cx.run_until_parked();
        cx.simulate_input("Follow up");
        cx.simulate_keystrokes("enter");
        let marks = view.read_with(cx, |view, cx| {
            view.selected_item(cx)
                .map(|item| item.marks)
                .unwrap_or_default()
        });
        assert_eq!(marks, ["follow-up"]);
        let open = cx.update(gpui_kit::component::WindowExt::has_active_dialog);
        assert!(!open, "Return closes it");
    }

    #[gpui_kit::test]
    fn the_leader_runs_a_command_and_escape_closes_it(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j , p m w");
        let marks = view.read_with(cx, |view, cx| {
            view.selected_item(cx)
                .map(|item| item.marks)
                .unwrap_or_default()
        });
        assert_eq!(marks, ["waiting-for-author"]);
        cx.simulate_keystrokes("space g");
        assert!(
            view.read_with(cx, |view, _| view.leader.menu().is_some()),
            "a group stays open"
        );
        cx.simulate_keystrokes("backspace escape");
        assert!(view.read_with(cx, |view, _| view.leader.menu().is_none()));
        cx.simulate_keystrokes("j");
        assert_eq!(selected(&view, cx), Some(2), "keys are the list's again");
    }

    #[gpui_kit::test]
    fn selecting_a_pull_keeps_every_row_in_place(cx: &mut TestAppContext) {
        let (_view, cx) = showing_three(cx);
        let rows = [
            "1:phin-tech/redpen#3",
            "1:phin-tech/redpen#2",
            "1:phin-tech/redpen#1",
        ];
        let before = rows.map(|row| cx.debug_bounds(row).unwrap());
        cx.simulate_keystrokes("j");
        let after = rows.map(|row| cx.debug_bounds(row).unwrap());
        assert_eq!(after, before, "selection should not shift or resize rows");
    }

    #[gpui_kit::test]
    fn j_and_k_move_and_gg_and_shift_g_jump(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j j");
        assert_eq!(selected(&view, cx), Some(2));
        cx.simulate_keystrokes("shift-g");
        assert_eq!(selected(&view, cx), Some(3));
        cx.simulate_keystrokes("j");
        assert_eq!(selected(&view, cx), Some(3), "the last row stays the last");
        cx.simulate_keystrokes("k g g");
        assert_eq!(selected(&view, cx), Some(1));
    }

    #[gpui_kit::test]
    fn d_dismisses_and_u_brings_it_back(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j j d");
        let held = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| queue::get(cx).unwrap().read(cx).lists.held)
        };
        assert_eq!(held(cx), 1);
        assert_eq!(
            selected(&view, cx),
            Some(3),
            "the selection stays where it was"
        );
        cx.simulate_keystrokes("s t");
        assert_eq!(held(cx), 2);
        cx.simulate_keystrokes("u u");
        assert_eq!(held(cx), 0);
    }

    #[gpui_kit::test]
    fn every_menu_item_and_shortcut_names_a_known_command(_: &mut TestAppContext) {
        for (_, name, _) in SHORTCUTS {
            assert!(COMMANDS.contains(name), "{name}");
        }
        for entry in palette::entries(&redpen_core::Settings::default()) {
            assert!(
                COMMANDS.contains(&entry.name),
                "{}: {}",
                entry.label,
                entry.name
            );
        }
    }

    #[gpui_kit::test]
    fn the_palette_lists_your_own_commands_by_their_names(_: &mut TestAppContext) {
        let settings = redpen_core::Settings {
            open_with: vec![
                redpen_core::open_with::OpenWith {
                    name: "Herdr".into(),
                    command: "herdr-app do space.new".into(),
                    login: false,
                },
                redpen_core::open_with::OpenWith {
                    name: "Zed".into(),
                    command: "zed .".into(),
                    login: false,
                },
            ],
            ..Default::default()
        };
        let listed: Vec<_> = palette::entries(&settings)
            .into_iter()
            .filter(|entry| entry.name.starts_with("open.with-"))
            .map(|entry| (entry.label, entry.name))
            .collect();
        assert_eq!(
            listed,
            [
                ("Herdr".to_string(), "open.with-1"),
                ("Zed".to_string(), "open.with-2")
            ]
        );
    }

    #[gpui_kit::test]
    fn every_command_runs_and_can_be_reached(_: &mut TestAppContext) {
        // A debug_assert in `run` only catches a missing case when it's tried; this catches it in `cargo test`.
        let source = [include_str!("view.rs"), include_str!("commands.rs")].concat();
        let in_menus: Vec<_> = palette::entries(&redpen_core::Settings::default())
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        for name in COMMANDS {
            assert!(
                source.contains(&format!("\"{name}\" =>")),
                "{name} has no case in run"
            );
            let keyed = SHORTCUTS.iter().any(|(_, bound, _)| bound == name);
            assert!(
                in_menus.contains(name) || keyed,
                "{name} is in no menu and has no key"
            );
        }
    }

    #[gpui_kit::test]
    fn the_palette_runs_a_command_in_the_main_view(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j cmd-k");
        cx.simulate_input("jump to bottom");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(selected(&view, cx), Some(3));
    }

    #[gpui_kit::test]
    fn hash_in_the_palette_finds_a_pull_request_and_selects_it(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j cmd-k");
        cx.simulate_input("#2");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(selected(&view, cx), Some(2));
    }

    #[gpui_kit::test]
    fn a_key_in_the_palette_dismisses_a_pull_request_without_moving_the_selection(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = showing_three(cx);
        cx.simulate_keystrokes("j cmd-k");
        cx.simulate_input("#3");
        cx.simulate_keystrokes("ctrl-d");
        cx.run_until_parked();
        let held = cx.update(|_, cx| queue::get(cx).unwrap().read(cx).lists.held);
        assert_eq!(held, 1);
        assert_eq!(
            selected(&view, cx),
            Some(1),
            "the selection stays where it was"
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(selected(&view, cx), Some(1));
    }

    #[gpui_kit::test]
    fn the_bundled_themes_load_as_light_and_dark(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
        });
    }

    #[gpui_kit::test]
    fn local_conflicts_enter_resolve_mode_accept_stage_and_continue(cx: &mut TestAppContext) {
        let (view, cx) = showing_three(cx);
        let root = std::env::temp_dir().join(format!("redpen-ui-conflicts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_EDITOR", "true")
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(git(&["init", "--quiet", "--initial-branch=main"]));
        std::fs::write(root.join("pool.rs"), "fn retry() -> u32 {\n    1\n}\n").unwrap();
        assert!(git(&["add", "."]));
        assert!(git(&["commit", "-qm", "init"]));
        assert!(git(&["switch", "-qc", "lease"]));
        std::fs::write(root.join("pool.rs"), "fn retry() -> u32 {\n    5\n}\n").unwrap();
        assert!(git(&["commit", "-qam", "lease retries"]));
        assert!(git(&["switch", "-q", "main"]));
        std::fs::write(root.join("pool.rs"), "fn retry() -> u32 {\n    3\n}\n").unwrap();
        assert!(git(&["commit", "-qam", "main retries"]));
        assert!(git(&["switch", "-q", "lease"]));
        assert!(!git(&["merge", "main"]), "merge should conflict");

        let checkout = redpen_core::local::Checkout::open(&root).unwrap();
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.open_local(checkout, window, cx));
        });
        // Wait for background conflict detection to populate ChangesView.
        for _ in 0..40 {
            cx.run_until_parked();
            let in_conflicts = view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .is_some_and(|c| c.read(cx).conflicts.is_some())
            });
            if in_conflicts {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let in_conflicts = view.read_with(cx, |view, cx| {
            view.changes
                .as_ref()
                .is_some_and(|c| c.read(cx).conflicts.is_some())
        });
        assert!(
            in_conflicts,
            "conflicted clone opens in Resolve Conflicts mode"
        );

        // Accept incoming change, save & stage, then continue the merge.
        run(&view, "conflicts.accept-incoming", cx);
        run(&view, "conflicts.stage-file", cx);
        for _ in 0..40 {
            cx.run_until_parked();
            let staged = view.read_with(cx, |view, cx| {
                view.changes.as_ref().is_some_and(|c| {
                    c.read(cx)
                        .conflicts
                        .as_ref()
                        .is_some_and(|m| m.ready_to_continue())
                })
            });
            if staged {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        run(&view, "conflicts.continue", cx);
        for _ in 0..40 {
            cx.run_until_parked();
            let done = view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .is_some_and(|c| c.read(cx).conflicts.is_none())
            });
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert_eq!(
            std::fs::read_to_string(root.join("pool.rs")).unwrap(),
            "fn retry() -> u32 {\n    3\n}\n"
        );
        assert_eq!(redpen_core::conflicts::detect(&root).unwrap(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn a_multi_commit_rebase_steps_conflict_by_conflict_and_commit_by_commit(
        cx: &mut TestAppContext,
    ) {
        let root = std::env::temp_dir().join(format!("redpen-rebase-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_EDITOR", "true")
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(git(&["init", "--quiet", "--initial-branch=main"]));
        std::fs::write(root.join("a.rs"), "const A: u32 = 1;\n").unwrap();
        std::fs::write(root.join("b.rs"), "const B: u32 = 1;\n").unwrap();
        assert!(git(&["add", "."]));
        assert!(git(&["commit", "-qm", "base"]));

        assert!(git(&["switch", "-qc", "work"]));
        std::fs::write(root.join("a.rs"), "const A: u32 = 2;\n").unwrap();
        assert!(git(&["commit", "-qam", "bump a"]));
        std::fs::write(root.join("b.rs"), "const B: u32 = 2;\n").unwrap();
        assert!(git(&["commit", "-qam", "bump b"]));

        assert!(git(&["switch", "-q", "main"]));
        std::fs::write(root.join("a.rs"), "const A: u32 = 3;\n").unwrap();
        std::fs::write(root.join("b.rs"), "const B: u32 = 3;\n").unwrap();
        assert!(git(&["commit", "-qam", "main updates"]));

        assert!(git(&["switch", "-q", "work"]));
        assert!(!git(&["rebase", "main"]));

        let (view, cx) = showing_three(cx);
        let checkout = redpen_core::local::Checkout::open(&root).unwrap();
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.open_local(checkout, window, cx));
        });
        for _ in 0..40 {
            cx.run_until_parked();
            let ready = view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .is_some_and(|c| c.read(cx).conflicts.is_some())
            });
            if ready {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        // Focused view starts on commit 1 of 2 with the commit queue populated.
        view.read_with(cx, |view, cx| {
            let mode = view
                .changes
                .as_ref()
                .unwrap()
                .read(cx)
                .conflicts
                .as_ref()
                .unwrap();
            assert!(!mode.file_view);
            assert_eq!(mode.state.commits.len(), 2);
            assert_eq!(mode.state.sides.current_title, "Onto main");
            assert!(!mode.commit_ready_screen);
        });

        // Toggle Base (b), toggle Commit Context (o), then pick Incoming (2) -> auto-advances to Commit Ready.
        run(&view, "conflicts.toggle-base", cx);
        run(&view, "conflicts.toggle-commit-diff", cx);
        run(&view, "conflicts.accept-incoming", cx);
        view.read_with(cx, |view, cx| {
            let mode = view
                .changes
                .as_ref()
                .unwrap()
                .read(cx)
                .conflicts
                .as_ref()
                .unwrap();
            assert!(mode.show_base, "sticky base toggle enabled");
            assert!(
                mode.commit_ready_screen,
                "auto-advances to Commit Ready after last conflict in commit 1"
            );
        });

        // Apply Commit & Continue (⌘↩) directly without manual per-file staging -> advances to commit 2 of 2!
        run(&view, "conflicts.continue", cx);
        for _ in 0..40 {
            cx.run_until_parked();
            let on_second = view.read_with(cx, |view, cx| {
                view.changes.as_ref().is_some_and(|c| {
                    c.read(cx)
                        .conflicts
                        .as_ref()
                        .is_some_and(|m| m.state.file("b.rs").is_some())
                })
            });
            if on_second {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        view.read_with(cx, |view, cx| {
            let mode = view
                .changes
                .as_ref()
                .unwrap()
                .read(cx)
                .conflicts
                .as_ref()
                .unwrap();
            assert!(mode.show_base, "sticky base toggle persists across commits");
            assert!(!mode.commit_ready_screen);
            assert!(mode.state.file("b.rs").is_some());
        });

        // Resolve commit 2 by keeping both and apply -> rebase completes cleanly.
        run(&view, "conflicts.accept-both", cx);
        run(&view, "conflicts.continue", cx);
        for _ in 0..40 {
            cx.run_until_parked();
            let done = view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .is_some_and(|c| c.read(cx).conflicts.is_none())
            });
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert_eq!(redpen_core::conflicts::detect(&root).unwrap(), None);
        assert_eq!(
            std::fs::read_to_string(root.join("a.rs")).unwrap(),
            "const A: u32 = 2;\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.rs")).unwrap(),
            "const B: u32 = 3;\nconst B: u32 = 2;\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn agent_plan_lists_all_proposals_and_applies_them_at_once(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!("redpen-plan-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_EDITOR", "true")
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(git(&["init", "--quiet", "--initial-branch=main"]));
        std::fs::write(root.join("a.rs"), "const A: u32 = 1;\n").unwrap();
        std::fs::write(root.join("b.rs"), "const B: u32 = 1;\n").unwrap();
        assert!(git(&["add", "."]));
        assert!(git(&["commit", "-qm", "base"]));

        assert!(git(&["switch", "-qc", "feat"]));
        std::fs::write(root.join("a.rs"), "const A: u32 = 2;\n").unwrap();
        std::fs::write(root.join("b.rs"), "const B: u32 = 2;\n").unwrap();
        assert!(git(&["commit", "-qam", "feat"]));

        assert!(git(&["switch", "-q", "main"]));
        std::fs::write(root.join("a.rs"), "const A: u32 = 3;\n").unwrap();
        std::fs::write(root.join("b.rs"), "const B: u32 = 3;\n").unwrap();
        assert!(git(&["commit", "-qam", "main"]));

        assert!(!git(&["merge", "feat"]));

        let (view, cx) = showing_three(cx);
        let checkout = redpen_core::local::Checkout::open(&root).unwrap();
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.open_local(checkout, window, cx));
        });
        for _ in 0..40 {
            cx.run_until_parked();
            let ready = view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .is_some_and(|c| c.read(cx).conflicts.is_some())
            });
            if ready {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        // Seed two Agent proposals matching both hunks and open the Agent Plan view.
        cx.update(|_, cx| {
            let changes = view.read(cx).changes.clone().unwrap();
            changes.update(cx, |changes, cx| {
                let subject = changes.conflict_subject_key();
                let mode = changes.conflicts.as_mut().unwrap();
                let ha = mode.state.file("a.rs").unwrap().hunks[0]
                    .fingerprint
                    .clone();
                let hb = mode.state.file("b.rs").unwrap().hunks[0]
                    .fingerprint
                    .clone();
                mode.proposals = vec![
                    redpen_core::conflicts::ConflictProposal {
                        id: 1,
                        subject: subject.clone(),
                        path: "a.rs".into(),
                        hunk_index: 0,
                        hunk_hash: ha,
                        choice: redpen_core::conflicts::ProposalChoice::Custom,
                        code: Some("const A: u32 = 23;\n".into()),
                        rationale: "Combine main and feat values.".into(),
                        by: "Claude Code".into(),
                        at: jiff::Timestamp::UNIX_EPOCH,
                        dismissed: false,
                    },
                    redpen_core::conflicts::ConflictProposal {
                        id: 2,
                        subject,
                        path: "b.rs".into(),
                        hunk_index: 0,
                        hunk_hash: hb,
                        choice: redpen_core::conflicts::ProposalChoice::Incoming,
                        code: None,
                        rationale: "Keep feat's B.".into(),
                        by: "Claude Code".into(),
                        at: jiff::Timestamp::UNIX_EPOCH,
                        dismissed: false,
                    },
                ];
                cx.notify();
            });
        });

        run(&view, "conflicts.plan", cx);
        view.read_with(cx, |view, cx| {
            let mode = view
                .changes
                .as_ref()
                .unwrap()
                .read(cx)
                .conflicts
                .as_ref()
                .unwrap();
            assert!(mode.plan_screen);
            assert_eq!(mode.active_proposals().len(), 2);
        });

        // Apply all proposals in one shot -> moves straight to Commit Ready.
        run(&view, "conflicts.apply-all-proposals", cx);
        view.read_with(cx, |view, cx| {
            let mode = view
                .changes
                .as_ref()
                .unwrap()
                .read(cx)
                .conflicts
                .as_ref()
                .unwrap();
            assert!(!mode.plan_screen);
            assert!(mode.commit_ready_screen);
        });

        // Finish Merge (⌘↩) applies both files and finishes cleanly.
        run(&view, "conflicts.continue", cx);
        for _ in 0..40 {
            cx.run_until_parked();
            let done = view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .is_some_and(|c| c.read(cx).conflicts.is_none())
            });
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert_eq!(
            std::fs::read_to_string(root.join("a.rs")).unwrap(),
            "const A: u32 = 23;\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.rs")).unwrap(),
            "const B: u32 = 2;\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn finishing_a_pr_merge_shows_ready_to_push_and_pushes_to_origin(cx: &mut TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("redpen-ready-to-push-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bare = root.join("origin.git");
        let clone = root.join("clone");
        let wt_parent = root.join("worktrees");
        std::fs::create_dir_all(&bare).unwrap();
        let git = |dir: &std::path::Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .env("GIT_AUTHOR_NAME", "Tester")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Tester")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&bare, &["init", "--bare", "-b", "main"]);
        git(
            &root,
            &["clone", bare.to_str().unwrap(), clone.to_str().unwrap()],
        );
        git(&clone, &["checkout", "-B", "main"]);
        std::fs::write(clone.join("app.rs"), "fn v() -> u32 { 1 }\n").unwrap();
        git(&clone, &["add", "."]);
        git(&clone, &["commit", "-m", "init"]);
        git(&clone, &["push", "-u", "origin", "main"]);

        git(&clone, &["checkout", "-b", "feat/push-me"]);
        std::fs::write(clone.join("app.rs"), "fn v() -> u32 { 2 }\n").unwrap();
        git(&clone, &["commit", "-am", "feat change"]);
        git(&clone, &["push", "-u", "origin", "feat/push-me"]);

        git(&clone, &["checkout", "main"]);
        std::fs::write(clone.join("app.rs"), "fn v() -> u32 { 3 }\n").unwrap();
        git(&clone, &["commit", "-am", "main change"]);
        git(&clone, &["push", "origin", "main"]);

        let outcome = redpen_core::conflicts::start_pr_resolution(
            &clone,
            &wt_parent,
            "owner/repo",
            42,
            "feat/push-me",
            "main",
            redpen_core::conflicts::ResolveStrategy::Merge,
            None,
        )
        .unwrap();
        let redpen_core::conflicts::StartOutcome::Conflicted { session, state } = outcome else {
            panic!("expected conflict");
        };
        let worktree = session.worktree.clone();

        let (view, cx) = showing_three(cx);
        run(&view, "queue.down", cx);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.show_changes(true, window, cx);
                let changes = view.changes.as_ref().unwrap().clone();
                changes.update(cx, |changes, cx| {
                    changes.enter_conflict_mode(*state, Some(session), cx);
                });
            });
        });
        cx.run_until_parked();

        // Pick Incoming -> Commit Ready -> Finish Merge -> Ready to Push screen.
        run(&view, "conflicts.accept-incoming", cx);
        run(&view, "conflicts.continue", cx);
        for _ in 0..40 {
            cx.run_until_parked();
            let ready = view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .and_then(|c| c.read(cx).conflicts.as_ref())
                    .is_some_and(|m| m.ready_to_push.is_some())
            });
            if ready {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        view.read_with(cx, |view, cx| {
            let mode = view
                .changes
                .as_ref()
                .unwrap()
                .read(cx)
                .conflicts
                .as_ref()
                .expect("still on Ready to Push screen");
            let ready = mode.ready_to_push.as_ref().expect("ready_to_push set");
            assert_eq!(ready.session.branch, "feat/push-me");
            assert!(!ready.clean);
        });

        // ⌘↩ (conflicts.continue) on Ready to Push pushes to origin and cleans up the worktree.
        run(&view, "conflicts.continue", cx);
        for _ in 0..40 {
            cx.run_until_parked();
            let exited = view.read_with(cx, |view, cx| {
                view.changes
                    .as_ref()
                    .is_some_and(|c| c.read(cx).conflicts.is_none())
            });
            if exited {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(
            !worktree.exists(),
            "managed worktree is cleaned up after push"
        );
        let remote_file = std::process::Command::new("git")
            .args(["show", "refs/heads/feat/push-me:app.rs"])
            .current_dir(&bare)
            .output()
            .unwrap();
        assert!(remote_file.status.success());
        assert_eq!(
            String::from_utf8_lossy(&remote_file.stdout),
            "fn v() -> u32 { 3 }\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn starting_a_tour_from_description_opens_the_tour_rail_without_opening_the_agent_panel(
        cx: &mut TestAppContext,
    ) {
        let (_yours, cx) = showing_three(cx);
        let examples = cx.update(|_, cx| queue::examples(cx)).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx: &mut Context<Root>| {
            let shared = examples.clone();
            let main = cx.new(|cx| MainView::over(Some(shared), window, cx));
            Root::new(main, window, cx)
        });
        let main = view.read_with(cx, |root, _| {
            root.view().clone().downcast::<MainView>().unwrap()
        });
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.run_until_parked();
        // Select the first example pull request, which carries the built-in guided tour.
        run(&main, "queue.down", cx);
        assert_eq!(
            main.read_with(cx, |view, _| view.showing()),
            super::Showing::Description
        );
        assert!(
            !main.read_with(cx, |view, _| view.show_agent),
            "agent panel starts closed"
        );
        // Running changes.tour from Description opens Changes straight into the Tour rail quietly.
        run(&main, "changes.tour", cx);
        assert_eq!(
            main.read_with(cx, |view, _| view.showing()),
            super::Showing::Changes
        );
        assert!(
            !main.read_with(cx, |view, _| view.show_agent),
            "starting a tour must not pop open the Agent panel"
        );
        assert!(
            cx.debug_bounds("tour-rail").is_some(),
            "the left rail switches to the Tour guide"
        );
        assert!(
            main.read_with(cx, |view, cx| view
                .changes
                .as_ref()
                .is_some_and(|c| c.read(cx).tour_shown())),
            "stop 1 is active"
        );
        // Step through all 4 stops to reach the wrap-up summary, then step back and check overview.
        for _ in 0..4 {
            run(&main, "changes.tour", cx);
        }
        assert!(
            !main.read_with(cx, |view, cx| view
                .changes
                .as_ref()
                .is_some_and(|c| c.read(cx).tour_shown())),
            "past the final stop, the diff stop card closes and wrap-up shows in the rail"
        );
        run(&main, "changes.tour-back", cx);
        assert!(
            main.read_with(cx, |view, cx| view
                .changes
                .as_ref()
                .is_some_and(|c| c.read(cx).tour_shown())),
            "going back from wrap-up returns to the last stop"
        );
        run(&main, "changes.tour-overview", cx);
        assert!(
            cx.debug_bounds("tour-rail").is_some(),
            "overview keeps the Tour rail visible"
        );
        // Pressing n while on a stop anchors a Note composer to that stop's lines.
        run(&main, "changes.note", cx);
        assert!(
            main.read_with(cx, |view, cx| view
                .changes
                .as_ref()
                .is_some_and(|c| c.read(cx).is_composing())),
            "n opens the note composer for the current stop"
        );
    }

    #[gpui_kit::test]
    fn a_note_goes_on_the_change_the_keys_moved_to(cx: &mut TestAppContext) {
        let (_yours, cx) = showing_three(cx);
        let examples = cx.update(|_, cx| queue::examples(cx)).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx: &mut Context<Root>| {
            let main = cx.new(|cx| MainView::over(Some(examples.clone()), window, cx));
            Root::new(main, window, cx)
        });
        let main = view.read_with(cx, |root, _| {
            root.view().clone().downcast::<MainView>().unwrap()
        });
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(800.)),
        );
        cx.run_until_parked();
        run(&main, "queue.down", cx);
        run(&main, "queue.changes", cx);
        cx.run_until_parked();
        // The tour isn't started, so n is about the change moved to and not a stop.
        run(&main, "queue.down", cx);
        cx.run_until_parked();
        run(&main, "queue.down", cx);
        cx.run_until_parked();
        run(&main, "changes.note", cx);
        let on = main.read_with(cx, |view, cx| {
            view.changes
                .as_ref()
                .and_then(|changes| changes.read(cx).composing_on())
        });
        let (path, start, end) = on.expect("a note being written");
        assert_ne!(
            path, "Cargo.toml",
            "not the first file, which the keys moved past"
        );
        assert!(
            start > 0 && start <= end,
            "on the change's lines, not the whole file"
        );
    }

    #[gpui_kit::test]
    fn the_change_keys_reach_every_change_in_turn_and_back(cx: &mut TestAppContext) {
        let (_yours, cx) = showing_three(cx);
        let examples = cx.update(|_, cx| queue::examples(cx)).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx: &mut Context<Root>| {
            let main = cx.new(|cx| MainView::over(Some(examples.clone()), window, cx));
            Root::new(main, window, cx)
        });
        let main = view.read_with(cx, |root, _| {
            root.view().clone().downcast::<MainView>().unwrap()
        });
        // Tall enough that the whole diff fits, so it can't scroll each change to the top.
        cx.simulate_window_resize(
            cx.windows()[0],
            gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(4000.)),
        );
        cx.run_until_parked();
        run(&main, "queue.down", cx);
        run(&main, "queue.changes", cx);
        cx.run_until_parked();
        let step = |name: &'static str, cx: &mut VisualTestContext| {
            run(&main, name, cx);
            cx.run_until_parked();
            main.read_with(cx, |view, cx| {
                let changes = view.changes.as_ref().expect("the changes");
                let range = changes.read(cx).state.read(cx).selected_lines();
                range.map(|range| (range.path().to_string(), range.start()))
            })
            .expect("a change selected")
        };
        let mut seen: Vec<(String, usize)> = vec![];
        loop {
            let at = step("queue.down", cx);
            if seen.first() == Some(&at) {
                break;
            }
            assert!(
                !seen.contains(&at),
                "{at:?} came round again before the rest"
            );
            seen.push(at);
            assert!(seen.len() < 50, "it never came back to the first");
        }
        assert!(
            seen.len() > 3,
            "each change, not the first and last only: {seen:?}"
        );
        assert_eq!(
            seen.last().map(|(path, _)| path.as_str()),
            Some("src/pool.rs")
        );
        // Now on the first again, k goes back round to the last, then the one before it.
        assert_eq!(step("queue.up", cx), seen[seen.len() - 1]);
        assert_eq!(step("queue.up", cx), seen[seen.len() - 2]);
    }
}
