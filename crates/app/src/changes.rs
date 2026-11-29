//! Changes: what a pull request changes, or Local Changes, as a diff over the window, with its files listed beside it,
//! and the notes on it in ink beneath their lines. The diff is the kit's, which scrolls, highlights and selects lines
//! itself; this lays it out, moves through it, and puts the notes on it.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffDecoration, DiffFile, DiffFileStatus, DiffGutterMarker,
    DiffLinePosition, DiffLineRange, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, Theme, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::diffs;
use redpen_core::house::{self, HouseNote};
use redpen_core::local::Checkout;
use redpen_core::notes::{
    self, Ink, Lines, NewNote, Note, Side, code_at, commented, find, lines_of, place, review,
};
use redpen_core::rounds;
use redpen_core::tours::{self, Tour};
use redpen_core::validate::Claim;
use redpen_core::{Cards, Comment, CommentKind, NoteFont, NoteSize, Pull, Verdict};
use rust_i18n::t;

use typecase::tour::TourTargetExt as _;

use crate::queue::{Patch, Queue, Talk};

/// What a note sent in a round of feedback keeps for where it went, with the round's id after it.
const ROUND_LINK: &str = "redpen:round/";

/// How often the notes are read again while the changes are open, to show an agent's as it writes them.
const READ_NOTES_EVERY: Duration = Duration::from_millis(1500);

/// What a note being written is on.
#[derive(Clone)]
enum Target {
    Lines(Lines, String),
    Reply(i64),
    /// New words, or a new ink, for the note with this id, yours or an agent's, which keeps who wrote it.
    Edit(i64),
    /// An answer to a review comment on the Forge, kept as a note of yours on its lines, since Red Pen doesn't post to
    /// the Forge; `about` says what it answers, to tell the agent.
    Answer {
        lines: Lines,
        path: String,
        about: String,
    },
    /// Your review on the Forge: its summary, with the promoted notes as its comments.
    Review,
}

/// A review or a round, as it stands when it's sent: what it says, its verdict, and the promoted notes in it, each on
/// its lines as the diff now has them, or none if it's on a whole file or its code has gone.
struct Writing {
    summary: String,
    verdict: Verdict,
    promoted: Vec<(Note, Option<Lines>)>,
}

/// A kind of thing shown on the diff, which can be hidden to see the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// Notes, yours and the agent's.
    Notes,
    /// The Forge's review comments, the remote ones.
    Forge,
    /// House notes, the team's and drafts.
    House,
    /// The pinned stop of the agent's tour.
    Tour,
}

/// Which kinds are shown: all, until you hide some.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Layers {
    notes: bool,
    forge: bool,
    house: bool,
    tour: bool,
}

impl Layers {
    const ALL: Layers = Layers {
        notes: true,
        forge: true,
        house: true,
        tour: true,
    };

    fn of(&mut self, layer: Layer) -> &mut bool {
        match layer {
            Layer::Notes => &mut self.notes,
            Layer::Forge => &mut self.forge,
            Layer::House => &mut self.house,
            Layer::Tour => &mut self.tour,
        }
    }

    fn hidden(self) -> usize {
        [self.notes, self.forge, self.house, self.tour]
            .iter()
            .filter(|shown| !**shown)
            .count()
    }
}

/// Which view the left rail of Changes is showing: the changed files tree, or the agent's guided tour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RailTab {
    Files,
    Tour,
}

/// A tour an agent made of these changes, and where in it you are: none while it's only offered or at the overview,
/// and the diff stop card up or put away.
struct TourView {
    tour: Tour,
    at: Option<usize>,
    /// Whether its stop card is up on the diff.
    shown: bool,
    /// Whether it's new to you, not yet opened, which the Tour button shows instead of a strip over the diff.
    fresh: bool,
    /// Whether the Overview briefing section at the top of the Tour rail is expanded.
    overview_open: bool,
    /// Whether the interactive flow diagram strip above the diff is shown (when the tour has one).
    diagram_open: bool,
    /// Stops visited in this session, by zero-based index.
    visited: HashSet<usize>,
    /// Whether the itinerary is filtered to stops carrying a `watch_out` callout.
    only_watch_out: bool,
    /// Whether you've stepped past the last stop and reached the wrap-up summary.
    finished: bool,
}

/// What dragging a floating card carries, drawn as nothing since the card itself follows the pointer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Floating {
    Tour,
    Mark,
}

impl Render for Floating {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The box in the tour's card to ask about a stop in, and what sends it.
struct TourInput {
    state: Entity<TextareaState>,
    _typed: Subscription,
}

/// A note being written, at the foot of the diff.
struct Composing {
    target: Target,
    ink: Ink,
    /// For a review: what it says of the pull request.
    verdict: Verdict,
    input: Entity<TextareaState>,
    _input: Subscription,
}

/// A note shown on the diff, with its replies, and whether its code has gone, so it shows on its file instead.
struct Shown {
    root: Note,
    replies: Vec<Note>,
    gone: bool,
    /// Where it is now, or none if it's on its file.
    at: Option<Lines>,
}

/// Review comments on the Forge about the same line: one and its replies, read-only.
struct Commented {
    path: String,
    /// Where they are now, or none if they're on the whole file or their code has gone.
    lines: Option<Lines>,
    comments: Vec<Comment>,
    gone: bool,
}

/// What's shown under a line: a note, or comments from the Forge.
enum Mark {
    Note(Box<Shown>),
    Comments(Commented),
    /// A House note from a file in the repository, where it's on its code, or its file.
    House(HouseNote, Option<Lines>),
}

impl Mark {
    fn path(&self) -> &str {
        match self {
            Mark::Note(shown) => &shown.root.path,
            Mark::Comments(said) => &said.path,
            Mark::House(note, _) => &note.path,
        }
    }

    fn lines(&self) -> Option<Lines> {
        match self {
            Mark::Note(shown) => shown.at,
            Mark::Comments(said) => said.lines,
            Mark::House(_, lines) => *lines,
        }
    }
}

/// One file in the list beside the diff.
struct File {
    path: SharedString,
    status: DiffFileStatus,
    added: usize,
    taken: usize,
}

/// Where the changes are in being fetched.
enum Showing {
    Loading,
    Files(Vec<File>),
    Failed(String),
}

/// What the changes are of: a pull request on a Forge, or Local Changes, a branch in a clone here, which no Forge has
/// seen, so nothing that posts to one, or reads from one, is offered on them.
pub enum Subject {
    Pull(Box<Pull>),
    Local(Checkout),
}

impl Subject {
    /// What the notes on these changes are kept under.
    fn key(&self) -> String {
        match self {
            Subject::Pull(pull) => pull.key(),
            Subject::Local(checkout) => checkout.key(),
        }
    }

    fn repo(&self) -> &str {
        match self {
            Subject::Pull(pull) => &pull.repo,
            Subject::Local(checkout) => &checkout.repo,
        }
    }

    fn head(&self) -> &str {
        match self {
            Subject::Pull(pull) => &pull.head,
            Subject::Local(checkout) => &checkout.head,
        }
    }

    /// For the heading: `owner/repo#number`, or the repository and branch.
    fn name(&self) -> String {
        match self {
            Subject::Pull(pull) => format!("{}#{}", pull.repo, pull.number),
            Subject::Local(checkout) => checkout.name(),
        }
    }

    fn title(&self) -> String {
        match self {
            Subject::Pull(pull) => pull.title.clone(),
            Subject::Local(checkout) => t!(
                "Local changes on %{branch}, against %{base}",
                branch = checkout.branch,
                base = checkout.base
            )
            .into_owned(),
        }
    }

    fn pull(&self) -> Option<&Pull> {
        match self {
            Subject::Pull(pull) => Some(pull),
            Subject::Local(_) => None,
        }
    }
}

/// You've replied to a note an agent wrote or answered, or asked the agent from the diff: the pull request's thread,
/// by `owner/repo#number`, what to tell it, and whether to open the Agent panel.
pub struct Replied {
    pub pull: String,
    pub message: String,
    /// Tours and stop-level questions run quietly in the background without popping open the Agent panel.
    pub show_panel: bool,
}

/// You've written in the changes: kept a note, edited one, promoted one or posted a review, so the tab they're in is
/// worth keeping open.
pub struct Wrote;

pub struct ChangesView {
    subject: Subject,
    /// `owner/repo#number`, or the repository and branch, for the heading.
    name: String,
    pub state: Entity<DiffState>,
    showing: Showing,
    /// The file last moved to, for stepping through them.
    file: usize,
    /// The diff as it came, which says what code each note is on.
    pub(crate) diff: Option<Arc<str>>,
    /// Where the notes are kept: the queue's database.
    pub(crate) queue: Entity<Queue>,
    notes: Vec<Note>,
    /// What [`Queue::notes_changed`] said when they were read.
    read: i64,
    composing: Option<Composing>,
    /// The tour an agent has made of them, offered or under way.
    tour: Option<TourView>,
    /// Which tab the left rail shows: Changed Files or the guided Tour.
    rail: RailTab,
    /// Waiting for the agent to build (or rebuild) a tour in the background.
    tour_loading: bool,
    /// Waiting for the agent to attach a flow diagram to the current tour in the background.
    diagram_loading: bool,
    /// The tour id that existed before Rebuild Tour was pressed, so we know when the new one arrives.
    tour_before_rebuild: Option<i64>,
    /// The stop index where you asked a question and are waiting for `tour_reply`.
    tour_waiting_stop: Option<usize>,
    /// Scroll state for the Tour rail.
    tour_rail_scroll: ScrollHandle,
    /// Which kinds of notes and comments are shown on the diff.
    layers: Layers,
    /// What's been said at the tour's stops, by you and the agent.
    tour_thread: Vec<tours::Said>,
    /// Where the tour's thread is scrolled to, kept so a new answer can be scrolled to.
    tour_thread_scroll: ScrollHandle,
    /// Where what the tour says at a stop is scrolled to.
    tour_body_scroll: ScrollHandle,
    /// The box in the tour's card to ask about a stop in, made when there's a tour.
    tour_input: Option<TourInput>,
    /// How far each floating card has been dragged from where it would be beside its lines, so it can be moved out of
    /// the way and still follow them.
    tour_offset: Point<Pixels>,
    mark_offset: Point<Pixels>,
    /// The size of a rem, as of the last time drawn, which the cards' widths are in.
    pub(crate) rem: Pixels,
    /// Where the pointer was at the last move of a drag, to know how far it's gone since.
    drag_from: Option<Point<Pixels>>,
    /// A note asked to be shown before the diff had arrived to show it in.
    revealing: Option<i64>,
    /// Lines of a file asked to be shown, likewise: the file and the lines, none for all of it.
    revealing_lines: Option<(String, Option<Lines>)>,
    /// The note or review comment moved to last, which the keys act on.
    current: Option<ElementId>,
    /// What happened to the last thing done that takes a while, such as posting a review.
    said: Option<String>,
    /// Whether `said` is a failure, so its Toast shows as an error.
    said_error: bool,
    /// What of `said` has gone by in a Toast, so a message is shown once and still there for tests to read.
    toasted: Option<String>,
    /// Posting a review, which isn't done twice at once.
    posting: bool,
    /// Whether the Agent panel is beside the changes, which the main view says, for the Agent button's state.
    agent_shown: bool,
    /// The head commit when the changes were last looked at, if there have been new commits since.
    since: Option<String>,
    /// Showing only what's changed since then.
    only_since: bool,
    /// The whole diff, to go back to from what's new.
    whole: Option<Arc<str>>,
    /// Local Changes' House note files, read from the clone with its diff.
    local_house: Vec<HouseNote>,
    /// Reading Local Changes again, which isn't done twice at once.
    rereading: Option<Task<()>>,
    /// The diff shown with the whole of each file around its changes, read from the head's files, once it's been made.
    wide: Option<Arc<str>>,
    /// Making `wide`, or having made it for the diff showing, so it's done once.
    widening: Option<Task<()>>,
    /// Files marked Viewed, by path, each with the fingerprint of its changes when it was.
    viewed: HashMap<String, String>,
    /// Each file's fingerprint in the whole diff now, by path, to tell whether it's still as it was when Viewed.
    fingerprints: HashMap<String, String>,
    /// Folders folded away in the file list.
    folded: HashSet<String>,
    /// Every unchanged line is shown, not only those around the changes.
    whole_files: bool,
    /// The Agent panel, when it floats: over the diff, below the heading, so the heading's buttons stay in reach.
    floating_agent: Option<Entity<typecase::agent::AgentPanel>>,
    /// Active Resolve Conflicts mode, if this clone or pull request is currently resolving merge/rebase conflicts.
    pub(crate) conflicts: Option<crate::conflicts::ConflictMode>,
    /// The branch beside its base as it is now, shown in place of the diff while it's on.
    pub(crate) base_compare: Option<crate::base_compare::BaseCompare>,
    /// Who last changed each line, beside the line numbers while it's on.
    pub(crate) annotate: Option<crate::annotate::Annotate>,
    /// The clone's commits, shown in place of the changes while it's on.
    pub(crate) log: Option<crate::history::Log>,
    _activation: Option<Subscription>,
    _reading: Task<()>,
}

impl EventEmitter<Replied> for ChangesView {}
impl EventEmitter<Wrote> for ChangesView {}

impl ChangesView {
    /// The changes of `pull`, with `since`, the head commit they were last looked at, if it's changed since.
    pub fn new(
        pull: &Pull,
        split: bool,
        since: Option<String>,
        queue: Entity<Queue>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::of(
            Subject::Pull(Box::new(pull.clone())),
            split,
            since,
            queue,
            cx,
        )
    }

    /// Local Changes in `checkout`, read from it at once.
    pub fn local(
        checkout: Checkout,
        split: bool,
        queue: Entity<Queue>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::of(Subject::Local(checkout), split, None, queue, cx);
        // Coming back from wherever they were being changed, an editor or an agent's terminal, they're read again.
        view._activation = Some(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.reread(cx);
            }
        }));
        view.reread(cx);
        view
    }

    fn of(
        subject: Subject,
        split: bool,
        since: Option<String>,
        queue: Entity<Queue>,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| DiffState::new(Vec::new(), cx).with_mode(mode(split)));
        // Notes come from the agent's process as well as this one, so they're read again now and then.
        let reading = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(READ_NOTES_EVERY).await;
                if this
                    .update(cx, |this, cx| this.read_notes(false, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        // The diff scrolling moves what's laid over it, such as the tour's card, which follows its lines.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        // The Forge's comments arrive in the queue, maybe after the diff.
        cx.observe(&queue, |_, _, cx| cx.notify()).detach();
        ChangesView {
            name: subject.name(),
            subject,
            state,
            showing: Showing::Loading,
            file: 0,
            diff: None,
            queue,
            notes: vec![],
            read: i64::MIN,
            composing: None,
            tour: None,
            rail: RailTab::Files,
            tour_loading: false,
            diagram_loading: false,
            tour_before_rebuild: None,
            tour_waiting_stop: None,
            tour_rail_scroll: ScrollHandle::new(),
            revealing_lines: None,
            layers: Layers::ALL,
            tour_thread: vec![],
            tour_thread_scroll: ScrollHandle::new(),
            tour_body_scroll: ScrollHandle::new(),
            tour_input: None,
            tour_offset: Point::default(),
            mark_offset: Point::default(),
            rem: px(16.),
            drag_from: None,
            revealing: None,
            current: None,
            said_error: false,
            toasted: None,
            said: since.as_ref().map(|base| {
                t!(
                    "New commits since you last looked, at %{commit}. ⇧S shows only what they change.",
                    commit = redpen_forges::short(base)
                )
                .into_owned()
            }),
            posting: false,
            agent_shown: false,
            since,
            only_since: false,
            whole: None,
            local_house: vec![],
            rereading: None,
            wide: None,
            widening: None,
            viewed: HashMap::new(),
            fingerprints: HashMap::new(),
            folded: HashSet::new(),
            whole_files: false,
            floating_agent: None,
            conflicts: None,
            base_compare: None,
            annotate: None,
            log: None,
            _activation: None,
            _reading: reading,
        }
    }

    /// Reads the notes again if any have changed, or with `anyway`, whether or not.
    fn read_notes(&mut self, anyway: bool, cx: &mut Context<Self>) {
        let queue = self.queue.read(cx);
        let changed = queue.notes_changed(cx);
        if !anyway && changed == self.read {
            return;
        }
        self.notes = queue.notes_on(&self.subject.key(), self.subject.repo(), cx);
        // A tour comes from the agent's process like the notes, and a new one starts over.
        let made = queue.tour_on(&self.subject.key(), self.subject.head(), cx);
        let mut jump_to_first = false;
        match (&mut self.tour, made) {
            (Some(shown), Some(made)) if shown.tour.id == made.id => {
                if shown.tour.diagram != made.diagram {
                    let has_now = made.diagram.is_some();
                    shown.tour.diagram = made.diagram;
                    if has_now {
                        shown.diagram_open = true;
                        self.diagram_loading = false;
                    }
                }
            }
            (_, Some(made)) => {
                let requested =
                    self.tour_loading && self.tour_before_rebuild.is_none_or(|old| old != made.id);
                if requested {
                    self.tour_loading = false;
                    self.diagram_loading = false;
                    self.tour_before_rebuild = None;
                    self.rail = RailTab::Tour;
                    let mut visited = HashSet::new();
                    if !made.stops.is_empty() {
                        visited.insert(0);
                    }
                    self.tour = Some(TourView {
                        shown: true,
                        fresh: false,
                        at: (!made.stops.is_empty()).then_some(0),
                        overview_open: true,
                        diagram_open: true,
                        visited,
                        only_watch_out: false,
                        finished: false,
                        tour: made,
                    });
                    jump_to_first = true;
                } else {
                    // Either waits for the Tour button, which stands out while you haven't opened the tour, so
                    // nothing is put over the diff or between you and it before you ask.
                    self.tour = Some(TourView {
                        shown: false,
                        fresh: !made.seen,
                        at: None,
                        overview_open: true,
                        diagram_open: true,
                        visited: HashSet::new(),
                        only_watch_out: false,
                        finished: false,
                        tour: made,
                    });
                }
            }
            (_, None) => {
                self.tour = None;
                if !self.tour_loading && self.rail == RailTab::Tour {
                    self.rail = RailTab::Files;
                }
            }
        }
        let thread = match &self.tour {
            Some(tour) => queue.tour_thread(tour.tour.id, cx),
            None => vec![],
        };
        // Something new said, a question or the agent's answer, is scrolled to, so it isn't left below the fold.
        if thread.len() > self.tour_thread.len() {
            if let Some(waiting) = self.tour_waiting_stop
                && thread
                    .iter()
                    .skip(self.tour_thread.len())
                    .any(|said| said.stop == waiting && said.by != "you")
            {
                self.tour_waiting_stop = None;
            }
            self.tour_thread_scroll.scroll_to_bottom();
        }
        self.tour_thread = thread;
        if let Some(mode) = &mut self.conflicts {
            mode.proposals = queue.conflict_proposals(&self.subject.key(), cx);
        }
        self.read = changed;
        if jump_to_first {
            self.tour_seen(cx);
            self.show_stop(cx);
        }
        cx.notify();
    }

    /// Where Compare with the Base reads from: Local Changes' clone as it is, or a pull request's head in a clone of
    /// yours, each against its base as that clone last fetched it.
    pub(crate) fn compare_source(
        &self,
        cx: &mut Context<Self>,
    ) -> Result<crate::base_compare::Source, String> {
        match &self.subject {
            Subject::Local(checkout) => Ok(crate::base_compare::Source {
                roots: vec![checkout.root.clone()],
                base_ref: checkout.base.clone(),
                head: None,
                branch: checkout.branch.clone(),
            }),
            Subject::Pull(_) if self.queue.read(cx).made_up() => {
                Err(t!("Made-up pull requests have no clone to compare in.").into_owned())
            }
            Subject::Pull(pull) => {
                // None while the folders are first looked through, which takes a moment.
                let roots = crate::clones::of(&pull.repo, cx).ok_or_else(|| {
                    t!("Still looking for your clones of this repository. Try again in a moment.")
                        .into_owned()
                })?;
                if roots.is_empty() {
                    return Err(t!(
                        "This needs a clone of %{repo} of yours, in a folder Settings › Reviewing looks in.",
                        repo = pull.repo.clone()
                    )
                    .into_owned());
                }
                Ok(crate::base_compare::Source {
                    roots,
                    base_ref: format!("origin/{}", pull.base),
                    head: Some(pull.head.clone()),
                    branch: pull.branch.clone(),
                })
            }
        }
    }

    pub(crate) fn subject_key(&self) -> String {
        self.subject.key()
    }

    pub(crate) fn showing_conflicts_ready(&mut self, cx: &mut Context<Self>) {
        // Cancel any in-flight PR diff widening so it cannot overwrite DiffState's conflict files.
        self.widening = None;
        self.showing = Showing::Files(vec![]);
        cx.notify();
    }

    /// Restores the pull request's normal diff in `DiffState` after leaving Resolve Conflicts mode.
    pub(crate) fn restore_pull_diff(&mut self, cx: &mut Context<Self>) {
        if self.subject.pull().is_some() && self.diff.is_some() {
            self.display(false, cx);
        }
    }

    /// Shows the kind `layer`, or hides it to see the others. Hidden, it's out of the way of the notes keys too.
    pub fn toggle_layer(&mut self, layer: Layer, cx: &mut Context<Self>) {
        let shown = self.layers.of(layer);
        *shown = !*shown;
        cx.notify();
    }

    /// `owner/repo#number`, or the repository and branch, for the title bar.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The pull request these are the changes of; none for Local Changes.
    pub fn of_pull(&self) -> Option<&Pull> {
        self.subject.pull()
    }

    /// The clone these Local Changes are in; none for a pull request's.
    pub fn checkout(&self) -> Option<&Checkout> {
        match &self.subject {
            Subject::Local(checkout) => Some(checkout),
            Subject::Pull(_) => None,
        }
    }

    /// The key of the pull request these are the changes of; none for Local Changes.
    pub fn pull_key(&self) -> Option<String> {
        self.subject.pull().map(Pull::key)
    }

    /// Whether a note, review, or inline conflict edit is being written, which replacing these changes would throw away.
    pub fn is_writing(&self) -> bool {
        self.composing.is_some() || self.is_editing_conflict()
    }

    /// Puts the changed files' list away, leaving the diff the whole width, or brings it back.
    pub fn toggle_files(&mut self, cx: &mut Context<Self>) {
        let hidden = crate::restore::files_hidden(cx);
        crate::restore::set_files_hidden(!hidden, cx);
        cx.notify();
    }

    /// Says whether the Agent panel is beside the changes, which the main view keeps.
    pub fn agent_changed(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.agent_shown != shown {
            self.agent_shown = shown;
            cx.notify();
        }
    }

    /// Shows every kind again.
    pub fn show_all_layers(&mut self, cx: &mut Context<Self>) {
        self.layers = Layers::ALL;
        cx.notify();
    }

    /// Whether a note or review composer is currently open.
    #[cfg(test)]
    pub fn is_composing(&self) -> bool {
        self.composing.is_some()
    }

    /// The file and lines the note being written is on, with 0 for the whole file.
    #[cfg(test)]
    pub fn composing_on(&self) -> Option<(String, u32, u32)> {
        match &self.composing.as_ref()?.target {
            Target::Lines(lines, path) => Some((path.clone(), lines.start, lines.end)),
            _ => None,
        }
    }

    /// Whether the tour's card is up, which Escape puts away before it closes the changes.
    pub fn tour_shown(&self) -> bool {
        self.tour
            .as_ref()
            .is_some_and(|tour| tour.shown && (tour.at.is_some() || self.rail != RailTab::Tour))
    }

    /// Opens the tour in the left rail at its current stop (or the first stop with the overview expanded), or asks the
    /// agent to build one if none exists yet.
    pub fn start_tour(&mut self, cx: &mut Context<Self>) {
        self.layers.tour = true;
        if self.tour.is_none() {
            return self.request_tour(cx);
        }
        crate::restore::set_files_hidden(false, cx);
        self.rail = RailTab::Tour;
        if let Some(view) = &mut self.tour {
            view.shown = true;
            if view.finished || view.at.is_none() {
                view.finished = false;
                view.overview_open = true;
                if !view.tour.stops.is_empty() {
                    view.at = Some(0);
                    view.visited.insert(0);
                }
            }
        }
        self.tour_seen(cx);
        self.show_stop(cx);
    }

    /// Jumps straight to stop `index` of the tour, opening the Tour rail and scrolling the diff there.
    pub fn jump_to_stop(&mut self, index: usize, cx: &mut Context<Self>) {
        self.layers.tour = true;
        crate::restore::set_files_hidden(false, cx);
        self.rail = RailTab::Tour;
        let Some(view) = &mut self.tour else {
            return;
        };
        if index >= view.tour.stops.len() {
            return;
        }
        view.shown = true;
        view.finished = false;
        view.at = Some(index);
        view.visited.insert(index);
        if index > 0 {
            view.overview_open = false;
        }
        self.tour_seen(cx);
        self.show_stop(cx);
    }

    /// Jumps to the Tour Overview briefing in the left rail.
    pub fn tour_overview(&mut self, cx: &mut Context<Self>) {
        if self.tour.is_none() && !self.tour_loading {
            return;
        }
        crate::restore::set_files_hidden(false, cx);
        self.rail = RailTab::Tour;
        if let Some(view) = &mut self.tour {
            view.overview_open = true;
        }
        self.tour_rail_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// What the tour does next. With none, it asks the agent for one quietly. If it's been put away, it brings it back
    /// where you were. Offered, it starts; under way, it goes on to the next stop, and after the last, shows wrap-up.
    pub fn tour_next(&mut self, cx: &mut Context<Self>) {
        // Asking for the tour is asking to see it, which a hidden one would answer with nothing.
        self.layers.tour = true;
        let Some(view) = &mut self.tour else {
            return self.request_tour(cx);
        };
        crate::restore::set_files_hidden(false, cx);
        self.rail = RailTab::Tour;
        let total = view.tour.stops.len();
        let next_matching =
            |from: usize, only_watch: bool, stops: &[tours::Stop]| -> Option<usize> {
                (from..stops.len()).find(|&idx| !only_watch || stops[idx].watch_out.is_some())
            };
        if !view.shown || view.finished {
            view.shown = true;
            view.finished = false;
            if view.at.is_none() {
                view.overview_open = true;
                if let Some(first) = next_matching(0, view.only_watch_out, &view.tour.stops) {
                    view.at = Some(first);
                    view.visited.insert(first);
                }
            }
        } else {
            match view.at {
                None => {
                    if let Some(first) = next_matching(0, view.only_watch_out, &view.tour.stops) {
                        view.at = Some(first);
                        view.visited.insert(first);
                    }
                }
                Some(stop) => {
                    if let Some(next) =
                        next_matching(stop + 1, view.only_watch_out, &view.tour.stops)
                    {
                        view.at = Some(next);
                        view.visited.insert(next);
                        view.overview_open = false;
                    } else if total > 0 {
                        // Past the last stop: return to the Tour rail wrap-up summary.
                        view.shown = false;
                        view.at = None;
                        view.finished = true;
                        view.overview_open = true;
                        self.tour_rail_scroll.set_offset(point(px(0.), px(0.)));
                        self.tour_seen(cx);
                        return cx.notify();
                    }
                }
            }
        }
        self.tour_seen(cx);
        self.show_stop(cx);
    }

    /// The Tour button: puts the tour away if its rail and card are active, otherwise starts or opens it.
    fn tour_button(&mut self, cx: &mut Context<Self>) {
        if self.tour_loading {
            crate::restore::set_files_hidden(false, cx);
            self.rail = RailTab::Tour;
            return cx.notify();
        }
        if self.rail == RailTab::Tour && self.tour_shown() {
            self.tour_hide(cx);
            self.rail = RailTab::Files;
            cx.notify();
        } else if self.tour.is_some() {
            self.start_tour(cx);
        } else {
            self.request_tour(cx);
        }
    }

    /// Goes back to the stop before, or to the Overview from Stop 1.
    pub fn tour_back(&mut self, cx: &mut Context<Self>) {
        let Some(view) = &mut self.tour else {
            return;
        };
        let prev_matching =
            |before: usize, only_watch: bool, stops: &[tours::Stop]| -> Option<usize> {
                (0..before)
                    .rev()
                    .find(|&idx| !only_watch || stops[idx].watch_out.is_some())
            };
        if view.finished {
            if let Some(last) =
                prev_matching(view.tour.stops.len(), view.only_watch_out, &view.tour.stops)
            {
                view.finished = false;
                view.shown = true;
                view.at = Some(last);
                view.visited.insert(last);
                self.rail = RailTab::Tour;
                self.show_stop(cx);
            }
            return;
        }
        if let Some(stop) = view.at
            && view.shown
        {
            if let Some(prev) = prev_matching(stop, view.only_watch_out, &view.tour.stops) {
                view.at = Some(prev);
                view.visited.insert(prev);
                if prev == 0 {
                    view.overview_open = true;
                }
                self.show_stop(cx);
            } else if view.tour.has_briefing() {
                view.overview_open = true;
                self.rail = RailTab::Tour;
                self.tour_rail_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
        }
    }

    /// Puts the tour's card away. The tour stays in the Tour rail as long as the head commit does.
    pub fn tour_hide(&mut self, cx: &mut Context<Self>) {
        if let Some(tour) = self.tour.as_mut().filter(|tour| tour.shown) {
            tour.shown = false;
            self.tour_seen(cx);
            cx.notify();
        }
    }

    /// Keeps that you've been shown the tour, so it isn't offered again when the changes are opened another time.
    fn tour_seen(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = &mut self.tour {
            view.fresh = false;
        }
        self.queue.read(cx).see_tour(&self.subject.key(), cx);
    }

    /// Asks the agent to build (or rebuild) a tour quietly in the background using your Settings defaults.
    pub fn request_tour(&mut self, cx: &mut Context<Self>) {
        let diagrams = crate::settings::current(cx).tour_diagrams;
        self.request_tour_with("", diagrams, cx);
    }

    /// Asks the agent to build (or rebuild) a tour quietly in the background with optional per-run focus instructions
    /// and diagram mode override.
    pub fn request_tour_with(
        &mut self,
        focus: &str,
        diagrams: redpen_core::TourDiagrams,
        cx: &mut Context<Self>,
    ) {
        if self.subject.pull().is_none() {
            self.said = Some(t!("The agent hasn't made a tour of these changes yet.").into_owned());
            return cx.notify();
        }
        if self.queue.read(cx).made_up() {
            self.said =
                Some(t!("The agent doesn't talk about made-up pull requests.").into_owned());
            return cx.notify();
        }
        self.tour_before_rebuild = self.tour.as_ref().map(|view| view.tour.id);
        self.tour_loading = true;
        self.diagram_loading = false;
        self.rail = RailTab::Tour;
        crate::restore::set_files_hidden(false, cx);
        let standing = crate::settings::current(cx).tour_instructions;
        cx.emit(Replied {
            pull: self.name.clone(),
            message: redpen_core::prompts::tour_for(diagrams, &standing, focus),
            show_panel: false,
        });
        cx.notify();
    }

    /// Opens the Build / Rebuild Tour… dialog so you can add per-run focus instructions or override the diagram mode.
    pub fn rebuild_tour_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.subject.pull().is_none() {
            self.said = Some(t!("The agent hasn't made a tour of these changes yet.").into_owned());
            return cx.notify();
        }
        if self.queue.read(cx).made_up() {
            self.said =
                Some(t!("The agent doesn't talk about made-up pull requests.").into_owned());
            return cx.notify();
        }
        let rebuilding = self.tour.is_some();
        let weak = cx.entity().downgrade();
        crate::tour_dialog::ask(rebuilding, window, cx, move |focus, diagrams, _, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.request_tour_with(&focus, diagrams, cx);
            });
        });
    }

    /// Toggles the tour diagram if one is attached, or quietly asks the agent to add one to the current tour.
    pub fn tour_diagram_action(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = &mut self.tour {
            if view.tour.diagram.is_some() {
                view.diagram_open = !view.diagram_open;
                if view.diagram_open {
                    self.rail = RailTab::Tour;
                    crate::restore::set_files_hidden(false, cx);
                }
                cx.notify();
                return;
            }
            self.request_tour_diagram(cx);
        } else {
            self.request_tour(cx);
        }
    }

    /// Quietly asks the agent to attach a flow diagram to the existing tour via `set_tour_diagram`.
    pub fn request_tour_diagram(&mut self, cx: &mut Context<Self>) {
        if self.subject.pull().is_none() {
            self.said =
                Some(t!("The agent hasn't made a diagram for these changes yet.").into_owned());
            return cx.notify();
        }
        if self.queue.read(cx).made_up() {
            self.said =
                Some(t!("The agent doesn't talk about made-up pull requests.").into_owned());
            return cx.notify();
        }
        if self.diagram_loading {
            return;
        }
        self.diagram_loading = true;
        cx.emit(Replied {
            pull: self.name.clone(),
            message: redpen_core::prompts::tour_diagram().to_string(),
            show_panel: false,
        });
        cx.notify();
    }

    /// Opens the Note composer anchored directly to stop `index`'s lines (or whole file), with `ink` pre-selected.
    fn note_on_stop(
        &mut self,
        index: usize,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(stop) = self
            .tour
            .as_ref()
            .and_then(|view| view.tour.stops.get(index))
            .cloned()
        else {
            return;
        };
        let lines = self
            .diff
            .as_deref()
            .and_then(|diff| tours::place(&stop, diff))
            .unwrap_or(Lines {
                side: Side::New,
                start: 0,
                end: 0,
            });
        self.compose(Target::Lines(lines, stop.path), window, cx);
        if let Some(composing) = &mut self.composing {
            composing.ink = ink;
        }
        cx.notify();
    }

    /// Makes the box in the tour's card to ask in, once there's a tour to ask about and an agent to ask: one that talks
    /// about pull requests, not the agent writing a branch.
    fn ensure_tour_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tour_input.is_some() || self.tour.is_none() || self.subject.pull().is_none() {
            return;
        }
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 4)
                .submit_on_enter(true)
                .placeholder(t!("Ask about this stop…").into_owned())
        });
        let typed = cx.subscribe_in(&state, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                this.ask_on_stop(window, cx);
            }
        });
        self.tour_input = Some(TourInput {
            state,
            _typed: typed,
        });
    }

    /// Asks the agent what's typed in the tour's card, about the stop it's at: kept in the thread under the stop, and
    /// told to the agent, which answers there.
    fn ask_on_stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.tour_input.as_ref().map(|input| input.state.clone()) else {
            return;
        };
        let text = input.read(cx).value().trim().to_string();
        let (
            Some(card),
            Some(TourView {
                tour, at: Some(at), ..
            }),
        ) = (self.stop_card(), &self.tour)
        else {
            return;
        };
        if text.is_empty() {
            return;
        }
        self.queue
            .read(cx)
            .add_tour_said(tour.id, *at, "you", &text, cx);
        self.tour_waiting_stop = Some(*at);
        input.update(cx, |input, cx| input.set_value("", window, cx));
        let quoted = match card.stop.code.trim_end() {
            "" => String::new(),
            code => format!("```\n{code}\n```\n"),
        };
        let message = format!(
            "About stop {n} of the tour “{title}”, {at}:\n{quoted}{text}\n\n(Answer with tour_reply, stop {n}.)",
            n = card.number,
            title = card.tour,
            at = card.stop.at(),
        );
        cx.emit(Replied {
            pull: self.name.clone(),
            message,
            show_panel: false,
        });
        self.read_notes(true, cx);
    }

    /// Scrolls the diff to the tour's current stop and selects its lines, where its code is now.
    fn show_stop(&mut self, cx: &mut Context<Self>) {
        let Some(TourView {
            tour,
            at: Some(stop),
            ..
        }) = &self.tour
        else {
            return;
        };
        let stop = tour.stops[*stop].clone();
        let Showing::Files(files) = &self.showing else {
            return cx.notify();
        };
        let index = files
            .iter()
            .position(|file| file.path.as_ref() == stop.path);
        let now = self
            .diff
            .as_deref()
            .and_then(|diff| tours::place(&stop, diff));
        match index {
            Some(index) => self.go_to_stop(index, &stop.path, now, cx),
            None => cx.notify(),
        }
        // The card floats beside lines that are only laid out once the diff has been drawn, so it's placed again soon.
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Where the tour's current stop is in the diff, if it's under way and its file is shown: the file, and the lines
    /// the stop is on now, none if it's on the whole file or its code has gone.
    fn tour_anchor(&self) -> Option<(String, Option<Lines>)> {
        if !self.layers.tour {
            return None;
        }
        let TourView {
            tour,
            at: Some(at),
            shown: true,
            ..
        } = self.tour.as_ref()?
        else {
            return None;
        };
        let stop = &tour.stops[*at];
        let Showing::Files(files) = &self.showing else {
            return None;
        };
        files
            .iter()
            .any(|file| file.path.as_ref() == stop.path)
            .then(|| {
                let now = self
                    .diff
                    .as_deref()
                    .and_then(|diff| tours::place(stop, diff));
                (stop.path.clone(), now)
            })
    }

    /// What the card says at the stop the tour is at, if it's under way and its card is up.
    fn stop_card(&self) -> Option<StopCard> {
        if !self.layers.tour {
            return None;
        }
        let TourView {
            tour,
            at: Some(at),
            shown: true,
            ..
        } = self.tour.as_ref()?
        else {
            return None;
        };
        let stop = tour.stops[*at].clone();
        let in_files = matches!(&self.showing, Showing::Files(files)
            if files.iter().any(|file| file.path.as_ref() == stop.path));
        let gone = !in_files
            || (stop.lines.is_some()
                && self
                    .diff
                    .as_deref()
                    .is_none_or(|diff| tours::place(&stop, diff).is_none()));
        let viewed = self.is_viewed(&stop.path);
        Some(StopCard {
            id: tour.id,
            index: *at,
            number: at + 1,
            total: tour.stops.len(),
            tour: tour.title.clone(),
            stop,
            gone,
            viewed,
            waiting: self.tour_waiting_stop == Some(*at),
            thread: self
                .tour_thread
                .iter()
                .filter(|said| said.stop == *at)
                .cloned()
                .collect(),
            input: self.tour_input.as_ref().map(|input| input.state.clone()),
            scroll: self.tour_thread_scroll.clone(),
            body_scroll: self.tour_body_scroll.clone(),
        })
    }

    /// The segmented switch at the top of the left rail (Files | Tour), shown whenever a tour exists or is building.
    fn render_rail_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.tour.is_none() && !self.tour_loading {
            return None;
        }
        let theme = cx.theme();
        let hairline = typecase::shell::hairline(theme);
        let tab = |id: &'static str, label: String, active: bool, target: RailTab| {
            h_flex()
                .id(id)
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .text_xs()
                .when_else(
                    active,
                    |el| {
                        el.bg(theme.background)
                            .text_color(theme.foreground)
                            .font_medium()
                    },
                    |el| {
                        el.text_color(theme.muted_foreground)
                            .hover(|el| el.text_color(theme.foreground))
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.rail = target;
                    // Opening the tour here is opening it, so the Tour button stops saying it's new.
                    if target == RailTab::Tour {
                        this.tour_seen(cx);
                    }
                    cx.notify();
                }))
                .child(label)
        };
        let tour_label = match &self.tour {
            Some(view) if !self.tour_loading => {
                t!("Tour (%{count})", count = view.tour.stops.len()).into_owned()
            }
            _ => t!("Tour").into_owned(),
        };
        Some(
            h_flex()
                .id("rail-tabs")
                .mx_2()
                .mb_2()
                .p_0p5()
                .gap_0p5()
                .rounded_lg()
                .bg(theme.muted)
                .border_1()
                .border_color(hairline)
                .child(tab(
                    "rail-tab-files",
                    t!("Files").into_owned(),
                    self.rail == RailTab::Files,
                    RailTab::Files,
                ))
                .child(tab(
                    "rail-tab-tour",
                    tour_label,
                    self.rail == RailTab::Tour,
                    RailTab::Tour,
                ))
                .into_any_element(),
        )
    }

    /// The guided Tour rail: Overview briefing, ordered itinerary with chapters & watch-out indicators, and progress.
    fn render_tour_rail(&self, files: &[File], cx: &mut Context<Self>) -> AnyElement {
        let tabs = self.render_rail_tabs(cx);
        let theme = cx.theme();
        let hairline = typecase::shell::hairline(theme);
        let container = v_flex()
            .id("tour-rail")
            .debug_selector(|| "tour-rail".into())
            .size_full()
            .bg(typecase::shell::recessed_colour(theme))
            .border_r_1()
            .border_color(hairline)
            .pt_2()
            .children(tabs);

        if self.tour_loading {
            return container
                .child(
                    v_flex()
                        .flex_1()
                        .px_3()
                        .py_6()
                        .gap_3()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .text_sm()
                                .font_semibold()
                                .child(Spinner::new().small())
                                .child(t!("Building a tour…").into_owned()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(
                                    t!("Reading the diff and callers to map out what changes and what to look out for.")
                                        .into_owned(),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1p5()
                                .child(
                                    Button::new("tour-loading-agent")
                                        .outline()
                                        .xsmall()
                                        .label(t!("Open Agent").into_owned())
                                        .on_click(|_, window, cx| {
                                            window.dispatch_action(
                                                Box::new(crate::shortcuts::RunAction {
                                                    name: "agent.toggle",
                                                }),
                                                cx,
                                            );
                                        }),
                                )
                                .child(
                                    Button::new("tour-loading-cancel")
                                        .ghost()
                                        .xsmall()
                                        .label(t!("Cancel").into_owned())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.tour_loading = false;
                                            this.tour_before_rebuild = None;
                                            if this.tour.is_none() {
                                                this.rail = RailTab::Files;
                                            }
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .into_any_element();
        }

        let Some(view) = &self.tour else {
            return container
                .child(
                    div()
                        .px_3()
                        .py_4()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t!("No tour for these changes yet.").into_owned()),
                )
                .into_any_element();
        };

        let tour = &view.tour;
        let total = tour.stops.len();
        let visited_count = view.visited.len().min(total);
        let watch_stops = tour.watch_out_stops();
        let watch_total = tour.watch_out_count();
        let only_watch = view.only_watch_out && watch_stops > 0;
        let overview_open = view.overview_open;
        let active_stop = view.at;
        let finished = view.finished;

        let has_diagram = tour.diagram.is_some();
        let can_add_diagram = !has_diagram && self.subject.pull().is_some();
        let diagram_loading = self.diagram_loading;
        let diagram_open = view.diagram_open;
        let (title_size, body_size, meta_size) = match crate::settings::current(cx).note_size {
            NoteSize::Smaller => (rems(0.875), rems(0.8125), rems(0.75)),
            NoteSize::Same => (rems(1.0), rems(0.9375), rems(0.8125)),
            NoteSize::Larger => (rems(1.125), rems(1.0625), rems(0.875)),
        };

        // Count how many changed files aren't covered by any stop in the tour, for the wrap-up summary.
        let tour_paths: HashSet<&str> = tour.stops.iter().map(|stop| stop.path.as_str()).collect();
        let uncovered_files = files
            .iter()
            .filter(|file| !tour_paths.contains(file.path.as_ref()))
            .count();

        let header = v_flex()
            .px_3()
            .pb_2()
            .gap_1()
            .border_b_1()
            .border_color(hairline)
            .child(
                h_flex()
                    .items_start()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(title_size)
                            .font_semibold()
                            .text_color(theme.foreground)
                            .line_clamp(2)
                            .child(tour.title.clone()),
                    )
                    .when(self.subject.pull().is_some(), |row| {
                        row.child(
                            Button::new("tour-rail-rebuild")
                                .ghost()
                                .xsmall()
                                .flex_none()
                                .icon(IconName::RefreshCw)
                                .accessibility_label(t!("Rebuild Tour…").into_owned())
                                .tooltip(t!("Rebuild Tour…").into_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.rebuild_tour_prompt(window, cx);
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .text_size(meta_size)
                    .text_color(theme.muted_foreground)
                    .child(tour.by.clone())
                    .child("·")
                    .child(t!("%{count} stops", count = total).into_owned())
                    .when(watch_total > 0, |row| {
                        row.child("·").child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .text_color(theme.warning)
                                .child(Icon::new(IconName::TriangleAlert).xsmall())
                                .child(
                                    t!("%{count} to look out for", count = watch_total)
                                        .into_owned(),
                                ),
                        )
                    }),
            )
            .when(watch_stops > 0 || has_diagram || can_add_diagram, |head| {
                head.child(
                    h_flex()
                        .flex_wrap()
                        .pt_1()
                        .gap_1()
                        .when(watch_stops > 0, |row| {
                            row.child(
                                Button::new("tour-filter-all")
                                    .xsmall()
                                    .when_else(
                                        !only_watch,
                                        |b| b.outline().selected(true).toggled(true),
                                        |b| b.ghost(),
                                    )
                                    .label(t!("All (%{count})", count = total).into_owned())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(view) = &mut this.tour {
                                            view.only_watch_out = false;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("tour-filter-watch")
                                    .xsmall()
                                    .when_else(
                                        only_watch,
                                        |b| b.outline().selected(true).toggled(true),
                                        |b| b.ghost(),
                                    )
                                    .icon(IconName::TriangleAlert)
                                    .label(
                                        t!("Look out (%{count})", count = watch_stops).into_owned(),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(view) = &mut this.tour {
                                            view.only_watch_out = true;
                                            cx.notify();
                                        }
                                    })),
                            )
                        })
                        .when(has_diagram, |row| {
                            row.child(
                                Button::new("tour-toggle-diagram")
                                    .xsmall()
                                    .when_else(
                                        diagram_open,
                                        |b| b.outline().selected(true).toggled(true),
                                        |b| b.ghost(),
                                    )
                                    .label(t!("Diagram").into_owned())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(view) = &mut this.tour {
                                            view.diagram_open = !view.diagram_open;
                                            cx.notify();
                                        }
                                    })),
                            )
                        })
                        .when(can_add_diagram && diagram_loading, |row| {
                            row.child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .px_1p5()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(Spinner::new().xsmall())
                                    .child(t!("Generating diagram…").into_owned()),
                            )
                        })
                        .when(can_add_diagram && !diagram_loading, |row| {
                            row.child(
                                Button::new("tour-add-diagram")
                                    .outline()
                                    .xsmall()
                                    .icon(IconName::Plus)
                                    .label(t!("Generate Diagram").into_owned())
                                    .tooltip(
                                        t!("Asks the agent to generate a flow diagram for this tour.")
                                            .into_owned(),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.request_tour_diagram(cx);
                                    })),
                            )
                        }),
                )
            });

        let wrap_up = finished.then(|| {
            v_flex()
                .id("tour-wrap-up")
                .mx_2()
                .mt_2()
                .p_2p5()
                .gap_1p5()
                .rounded_lg()
                .border_1()
                .border_color(theme.success.opacity(0.35))
                .bg(theme.success.opacity(0.08))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(meta_size)
                        .font_semibold()
                        .text_color(theme.success)
                        .child(Icon::new(IconName::CircleCheck).xsmall())
                        .child(t!("Tour complete").into_owned()),
                )
                .child(
                    div()
                        .text_size(body_size)
                        .text_color(theme.foreground)
                        .child(if uncovered_files > 0 {
                            t!(
                                "Visited %{visited} of %{total} stops. %{more} other changed files aren't on this tour.",
                                visited = visited_count,
                                total = total,
                                more = uncovered_files
                            )
                            .into_owned()
                        } else {
                            t!(
                                "Visited %{visited} of %{total} stops across all changed files.",
                                visited = visited_count,
                                total = total
                            )
                            .into_owned()
                        }),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .child(
                            Button::new("tour-wrap-review")
                                .outline()
                                .xsmall()
                                .label(t!("Review…").into_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.review(window, cx);
                                })),
                        )
                        .when(uncovered_files > 0, |row| {
                            row.child(
                                Button::new("tour-wrap-files")
                                    .ghost()
                                    .xsmall()
                                    .label(t!("Show All Files").into_owned())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rail = RailTab::Files;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
        });

        let overview = tour.has_briefing().then(|| {
            v_flex()
                .id("tour-overview")
                .border_b_1()
                .border_color(hairline)
                .child(
                    h_flex()
                        .id("tour-overview-toggle")
                        .px_3()
                        .py_2()
                        .gap_1p5()
                        .items_center()
                        .text_size(meta_size)
                        .font_semibold()
                        .text_color(theme.foreground)
                        .hover(|row| row.bg(theme.list_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(view) = &mut this.tour {
                                view.overview_open = !view.overview_open;
                                cx.notify();
                            }
                        }))
                        .child(
                            Icon::new(if overview_open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .flex_none()
                            .text_color(theme.muted_foreground),
                        )
                        .child(div().flex_1().child(t!("Overview").into_owned()))
                        .child(
                            div()
                                .text_size(meta_size)
                                .font_family(theme.mono_font_family.clone())
                                .text_color(theme.muted_foreground)
                                .child("0"),
                        ),
                )
                .when(overview_open, |section| {
                    section.child(
                        v_flex()
                            .px_3()
                            .pb_3()
                            .gap_2()
                            .when(!tour.summary.is_empty(), |body| {
                                body.child(
                                    div()
                                        .text_size(body_size)
                                        .text_color(theme.foreground)
                                        .child(
                                            TextView::markdown(
                                                SharedString::from(format!(
                                                    "tour-summary-{}",
                                                    tour.id
                                                )),
                                                tour.summary.clone(),
                                            )
                                            .selectable(true),
                                        ),
                                )
                            })
                            .when(!tour.changes.is_empty(), |body| {
                                body.child(
                                    v_flex()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_size(meta_size)
                                                .font_semibold()
                                                .text_color(theme.muted_foreground)
                                                .child(t!("How it changes things").into_owned()),
                                        )
                                        .children(tour.changes.iter().enumerate().map(
                                            |(idx, change)| {
                                                h_flex()
                                                    .items_start()
                                                    .gap_1p5()
                                                    .text_size(body_size)
                                                    .text_color(theme.foreground)
                                                    .child(
                                                        div()
                                                            .flex_none()
                                                            .text_color(theme.muted_foreground)
                                                            .child("•"),
                                                    )
                                                    .child(
                                                        div().flex_1().min_w_0().child(
                                                            TextView::markdown(
                                                                SharedString::from(format!(
                                                                    "tour-change-{}-{idx}",
                                                                    tour.id
                                                                )),
                                                                change.clone(),
                                                            )
                                                            .selectable(true),
                                                        ),
                                                    )
                                            },
                                        )),
                                )
                            })
                            .when(!tour.watch_out.is_empty(), |body| {
                                body.child(
                                    v_flex()
                                        .p_2()
                                        .gap_1()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(theme.warning.opacity(0.35))
                                        .bg(theme.warning.opacity(0.08))
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap_1()
                                                .text_size(meta_size)
                                                .font_semibold()
                                                .text_color(theme.warning)
                                                .child(Icon::new(IconName::TriangleAlert).xsmall())
                                                .child(t!("Look out for").into_owned()),
                                        )
                                        .children(tour.watch_out.iter().enumerate().map(
                                            |(idx, item)| {
                                                h_flex()
                                                    .items_start()
                                                    .gap_1p5()
                                                    .text_size(body_size)
                                                    .text_color(theme.foreground)
                                                    .child(
                                                        div()
                                                            .flex_none()
                                                            .text_color(theme.warning)
                                                            .child("•"),
                                                    )
                                                    .child(
                                                        div().flex_1().min_w_0().child(
                                                            TextView::markdown(
                                                                SharedString::from(format!(
                                                                    "tour-watch-{}-{idx}",
                                                                    tour.id
                                                                )),
                                                                item.clone(),
                                                            )
                                                            .selectable(true),
                                                        ),
                                                    )
                                            },
                                        )),
                                )
                            }),
                    )
                })
        });

        let mut itinerary_rows: Vec<AnyElement> = Vec::new();
        let mut last_chapter: Option<&str> = None;
        for (index, stop) in tour.stops.iter().enumerate() {
            if only_watch && stop.watch_out.is_none() {
                continue;
            }
            if let Some(chapter) = stop.chapter.as_deref()
                && last_chapter != Some(chapter)
            {
                last_chapter = Some(chapter);
                itinerary_rows.push(
                    div()
                        .px_3()
                        .pt_2()
                        .pb_0p5()
                        .text_size(meta_size)
                        .font_semibold()
                        .text_color(theme.muted_foreground)
                        .child(chapter.to_string())
                        .into_any_element(),
                );
            }
            let active = active_stop == Some(index) && view.shown;
            let visited = view.visited.contains(&index);
            let has_watch = stop.watch_out.is_some();
            let replies = self
                .tour_thread
                .iter()
                .filter(|said| said.stop == index)
                .count();
            let badge = div()
                .w(rems(1.35))
                .h(rems(1.35))
                .mt(rems(0.1))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .text_size(rems(0.72))
                .font_semibold()
                .when_else(
                    active,
                    |b| {
                        b.bg(theme.primary)
                            .text_color(theme.primary_foreground)
                            .child((index + 1).to_string())
                    },
                    |b| {
                        if visited {
                            b.bg(theme.success.opacity(0.15))
                                .text_color(theme.success)
                                .child(Icon::new(IconName::Check).xsmall())
                        } else {
                            b.bg(theme.muted)
                                .text_color(theme.muted_foreground)
                                .child((index + 1).to_string())
                        }
                    },
                );
            itinerary_rows.push(
                h_flex()
                    .id(("tour-itinerary-stop", index))
                    .mx_1p5()
                    .px_2()
                    .py_1p5()
                    .gap_2()
                    .items_start()
                    .rounded_md()
                    .when(active, |row| row.bg(theme.list_active))
                    .hover(|row| row.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.jump_to_stop(index, cx)))
                    .child(badge)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(body_size)
                                    .when_else(
                                        active,
                                        |t| t.font_semibold().text_color(theme.foreground),
                                        |t| t.text_color(theme.foreground),
                                    )
                                    .line_clamp(2)
                                    .child(stop.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(meta_size)
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(stop.at()),
                            ),
                    )
                    .when(has_watch || replies > 0, |row| {
                        row.child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap_1()
                                .pt(rems(0.15))
                                .when(has_watch, |trail| {
                                    trail.child(
                                        Icon::new(IconName::TriangleAlert)
                                            .xsmall()
                                            .text_color(theme.warning),
                                    )
                                })
                                .when(replies > 0, |trail| {
                                    trail.child(
                                        div()
                                            .px_1()
                                            .rounded_full()
                                            .bg(theme.muted)
                                            .text_size(rems(0.65))
                                            .text_color(theme.muted_foreground)
                                            .child(replies.to_string()),
                                    )
                                }),
                        )
                    })
                    .into_any_element(),
            );
        }

        let ratio = if total == 0 {
            0.0
        } else {
            visited_count as f32 / total as f32
        };
        let footer = v_flex()
            .px_3()
            .py_2()
            .gap_1p5()
            .border_t_1()
            .border_color(hairline)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(meta_size)
                            .text_color(theme.muted_foreground)
                            .child(
                                t!(
                                    "%{visited} of %{total} stops visited",
                                    visited = visited_count,
                                    total = total
                                )
                                .into_owned(),
                            ),
                    )
                    .child(
                        div()
                            .h(px(3.))
                            .w_full()
                            .rounded_full()
                            .bg(theme.muted)
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(if visited_count == total && total > 0 {
                                        theme.success
                                    } else {
                                        theme.primary
                                    })
                                    .w(relative(ratio)),
                            ),
                    ),
            )
            .when_some(tour.skipped.clone(), |foot, skipped| {
                foot.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t!("Skipped: %{what}", what = skipped).into_owned()),
                )
            })
            .child(
                h_flex().child(
                    Button::new("tour-rail-all-files")
                        .ghost()
                        .xsmall()
                        .label(t!("Show All Files").into_owned())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.rail = RailTab::Files;
                            cx.notify();
                        })),
                ),
            );

        container
            .child(header)
            .child(
                div()
                    .id("tour-rail-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.tour_rail_scroll)
                    .vertical_scrollbar(&self.tour_rail_scroll)
                    .child(
                        v_flex()
                            .children(wrap_up)
                            .children(overview)
                            .child(v_flex().py_1p5().gap_0p5().children(itinerary_rows)),
                    ),
            )
            .child(footer)
            .into_any_element()
    }

    /// The Ask menu in the heading: the prompts about a pull request, Red Pen's and yours, each sent to the agent at
    /// once, as their Commands send them from the menu bar.
    fn ask_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let prompts: Vec<redpen_core::prompts::Prompt> =
            redpen_core::prompts::all(&crate::settings::current(cx).prompts)
                .into_iter()
                .filter(|prompt| prompt.about == redpen_core::prompts::About::Pull)
                .collect();
        Button::new("ask")
            .ghost()
            .small()
            .dropdown_caret(true)
            .label(t!("Ask").into_owned())
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let run = |name: &'static str| {
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        window.dispatch_action(Box::new(crate::shortcuts::RunAction { name }), cx);
                    }
                };
                prompts
                    .iter()
                    .fold(menu, |menu, prompt| {
                        let name = prompt.command;
                        let label = if name.starts_with("ask.own-") {
                            prompt.name.clone()
                        } else {
                            t!(prompt.name.as_str()).into_owned()
                        };
                        menu.item(PopupMenuItem::new(label).on_click(run(name)))
                    })
                    .separator()
                    .item(
                        PopupMenuItem::new(t!("Review It with Specialists").into_owned())
                            .on_click(run("ask.specialists")),
                    )
            })
    }

    /// The Show menu in the heading: which kinds of notes and comments are on the diff, to tick or untick. It says
    /// how many are hidden, so a diff with a quiet corner isn't a mystery.
    /// How the diff is shown, in one menu so the heading stays short: side by side or not, whitespace, and which
    /// kinds of thing are on it.
    fn show_menu(
        &self,
        split: bool,
        whitespace_hidden: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (layers, view) = (self.layers, cx.entity());
        let comparing = self.base_compare.is_some();
        let annotating = self.annotate.is_some();
        let logging = self.log.is_some();
        // Whitespace left out is lines left out, so it counts as hidden too.
        let hidden = layers.hidden() + usize::from(whitespace_hidden);
        let command = |label: String, checked: bool, name: &'static str| {
            PopupMenuItem::new(label)
                .checked(checked)
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(crate::shortcuts::RunAction { name }), cx);
                })
        };
        Button::new("show")
            .ghost()
            .small()
            .dropdown_caret(true)
            .selected(hidden > 0)
            .toggled(hidden > 0)
            .label(if hidden == 0 {
                t!("On the Diff").into_owned()
            } else {
                t!("On the Diff (%{count} hidden)", count = hidden).into_owned()
            })
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let item = |label: String, shown: bool, layer: Layer| {
                    let view = view.clone();
                    PopupMenuItem::new(label)
                        .checked(shown)
                        .on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| this.toggle_layer(layer, cx));
                        })
                };
                let all = view.clone();
                menu.item(command(
                    t!("Side by Side").into_owned(),
                    split,
                    "changes.split",
                ))
                .item(command(
                    t!("Hide Whitespace Changes").into_owned(),
                    whitespace_hidden,
                    "changes.whitespace",
                ))
                .item(command(
                    t!("Compare with the Base as It Is Now").into_owned(),
                    comparing,
                    "changes.compare-base",
                ))
                .item(command(
                    t!("Annotate: Who Changed Each Line").into_owned(),
                    annotating,
                    "changes.annotate",
                ))
                .item(command(t!("Log").into_owned(), logging, "changes.log"))
                .separator()
                .item(item(t!("Notes").into_owned(), layers.notes, Layer::Notes))
                .item(item(
                    t!("Forge Comments").into_owned(),
                    layers.forge,
                    Layer::Forge,
                ))
                .item(item(
                    t!("House Notes").into_owned(),
                    layers.house,
                    Layer::House,
                ))
                .item(item(t!("Tour").into_owned(), layers.tour, Layer::Tour))
                .separator()
                .item(
                    PopupMenuItem::new(t!("Show All").into_owned()).on_click(move |_, _, cx| {
                        all.update(cx, |this, cx| this.show_all_layers(cx));
                    }),
                )
            })
    }

    /// The tour's card floating beside the stop's lines: under them, or over them if there's more room there, on the
    /// right of the diff. It follows them as the diff scrolls, and when they scroll out of view it stays at the top or
    /// the bottom, on the side they went. None until the diff has been laid out, which a moment later it has.
    fn anchored_stop(
        &self,
        card: &StopCard,
        path: &str,
        lines: Lines,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let edge = px(16.);
        let (corner, at, width) = self.card_place(
            path,
            &card.stop.code,
            lines,
            STOP_TALL,
            self.rem * STOP_WIDE,
            px(0.),
            cx,
        )?;
        let at = point(at.x + self.tour_offset.x, at.y + self.tour_offset.y);
        let grip = self.grip(Floating::Tour, cx);
        let theme = cx.theme();
        let content = v_flex()
            .id("tour-card")
            .occlude()
            .w(width)
            .px_4()
            .pb_4()
            .pt_1()
            .gap_1()
            .rounded_xl()
            .border_2()
            .border_color(theme.primary)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_lg()
            .relative()
            .child(grip)
            .child(stop_content(card, false, &cx.entity().downgrade(), cx))
            .child(scroll_catcher(vec![
                card.body_scroll.clone(),
                card.scroll.clone(),
            ]));
        Some(
            deferred(
                anchored()
                    .anchor(corner)
                    .position(at)
                    .snap_to_window_with_margin(edge)
                    .child(content),
            )
            .into_any_element(),
        )
    }

    /// Moves a floating card with the pointer, while it's dragged by its grip.
    fn drag_card(&mut self, event: &DragMoveEvent<Floating>, cx: &mut Context<Self>) {
        let which = *event.drag(cx);
        let here = event.event.position;
        if let Some(from) = self.drag_from {
            let moved = |offset: Point<Pixels>| {
                point(offset.x + here.x - from.x, offset.y + here.y - from.y)
            };
            match which {
                Floating::Tour => self.tour_offset = moved(self.tour_offset),
                Floating::Mark => self.mark_offset = moved(self.mark_offset),
            }
        }
        self.drag_from = Some(here);
        cx.notify();
    }

    /// The grip at the top of a floating card, to drag it out of the way by, or to double-click to put it back.
    fn grip(&self, which: Floating, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        div()
            .id(match which {
                Floating::Tour => "tour-grip",
                Floating::Mark => "mark-grip",
            })
            .h(px(14.))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag_from = None),
            )
            .on_drag(which, |drag, _, _, cx| cx.new(|_| *drag))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    match which {
                        Floating::Tour => this.tour_offset = Point::default(),
                        Floating::Mark => this.mark_offset = Point::default(),
                    }
                    cx.notify();
                }
            }))
            .child(
                div()
                    .w(px(36.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme.muted_foreground.opacity(0.5)),
            )
    }

    /// Where a card goes beside lines of the diff, and how wide: at the right of it, level with their first line, and
    /// scrolling off with them, so none when they're out of view. A card too wide to leave the lines' code uncovered
    /// is narrowed, down to a point, and past it goes under the lines instead. `full` is its width if there's room,
    /// `tall` about how tall it is, `shift` how far in from the right edge, to make room for another card, and `code`
    /// the code on the lines. None until the diff has been laid out, which a moment later it has.
    #[allow(clippy::too_many_arguments)]
    fn card_place(
        &self,
        path: &str,
        code: &str,
        lines: Lines,
        tall: f32,
        full: Pixels,
        shift: Pixels,
        cx: &App,
    ) -> Option<(Anchor, Point<Pixels>, Pixels)> {
        let (gap, edge, rem) = (px(10.), px(16.), self.rem);
        let state = self.state.read(cx);
        let viewport = state.viewport_bounds();
        if viewport.size.height <= px(0.) {
            return None;
        }
        let at = |line: u32| {
            state.line_bounds(&DiffLinePosition::new(
                path.to_string(),
                side(lines.side),
                line as usize,
            ))
        };
        // The first line is out of view, above or below, so the card is, with it.
        let start = at(lines.start).filter(|start| {
            start.top() < viewport.bottom() && start.top() > viewport.top() - px(1.)
        })?;
        // How far right code runs, by its longest line, from the diff's left edge, past the numbers.
        let widest = |code: &str| {
            code.lines()
                .map(|line| line.replace('\t', "    ").chars().count())
                .max()
                .unwrap_or(0)
        };
        let room_beside = |chars: usize| {
            let text_right = viewport.left() + rem * 9. + rem * 0.46 * chars as f32 + px(12.);
            viewport.right() - edge - shift - text_right
        };
        let narrowest = (rem * 20.).min(full);
        // Level with the first line, the card hangs down over the lines after them too, so it keeps right of those
        // as well if it can, and of the lines' own code if not.
        let below = self.diff.as_deref().map_or(String::new(), |diff| {
            let rows = (tall / f32::from(rem * 1.7)).ceil() as usize;
            notes::rows_from(diff, path, lines.side, lines.start, rows).join("\n")
        });
        let chars = widest(code);
        let (width, under) = [widest(&below).max(chars), chars]
            .into_iter()
            .map(room_beside)
            .find_map(|room| {
                if chars == 0 || room >= full {
                    Some((full, false))
                } else if room >= narrowest {
                    Some((room, false))
                } else {
                    None
                }
            })
            .unwrap_or((full, true));
        // Level with the first line, since a line's row has any notes under it in it, which would put the card below
        // them, away from the lines; or, if the code is too long for any width, under its last line.
        let top = if under {
            at(lines.end).map_or(start.top(), |end| end.top()) + rem * 1.1 + gap
        } else {
            start.top()
        };
        let needs = px(tall) + gap;
        let y = top
            .min(viewport.bottom() - edge - needs)
            .max(viewport.top() + edge);
        Some((
            Anchor::TopRight,
            point(viewport.right() - edge - shift, y),
            width,
        ))
    }

    /// The note or comment moved to, floating beside its lines when notes float, as the tour's card does. It keeps
    /// clear of the tour's card if that's up.
    fn mark_card(
        &self,
        marks: &Rc<HashMap<ElementId, Mark>>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = self.current.as_ref()?;
        let mark = marks.get(id)?;
        let (path, lines) = (mark.path().to_string(), mark.lines()?);
        if self.mark_dropped(id, &path, lines, cx) {
            return None;
        }
        let shift = self.mark_shift(cx);
        let code = match mark {
            Mark::Note(shown) => shown.root.code.clone(),
            Mark::House(note, _) => note.code.clone(),
            Mark::Comments(_) => String::new(),
        };
        let (corner, at, width) = self.card_place(
            &path,
            &code,
            lines,
            MARK_TALL,
            self.rem * MARK_WIDE,
            shift,
            cx,
        )?;
        let at = point(at.x + self.mark_offset.x, at.y + self.mark_offset.y);
        let grip = self.grip(Floating::Mark, cx);
        let (view, forge) = (cx.entity().downgrade(), self.subject.pull().is_some());
        let theme = cx.theme();
        let (color, body) = match mark {
            Mark::Note(shown) => (
                ink(shown.root.ink, theme),
                thread(shown, true, true, forge, view, cx),
            ),
            Mark::Comments(said) => (
                theme.muted_foreground,
                forge_thread(id.clone(), said, true, true, marks.clone(), view, cx),
            ),
            Mark::House(note, _) => (theme.info, house_thread(note, true, true, cx)),
        };
        let card = v_flex()
            .id("mark-card")
            .occlude()
            .w(width)
            .max_w_full()
            .max_h(rems(24.))
            .overflow_y_scroll()
            .px_3()
            .pb_3()
            .pt_1()
            .rounded_xl()
            .border_2()
            .border_color(color)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_lg()
            .child(grip)
            .child(body);
        Some(
            deferred(
                anchored()
                    .anchor(corner)
                    .position(at)
                    .snap_to_window_with_margin(px(16.))
                    .child(card),
            )
            .into_any_element(),
        )
    }

    /// Opens the note or comment a marker in the gutter is for, which floats beside its lines.
    fn open_mark(&mut self, id: ElementId, cx: &mut Context<Self>) {
        // Another click on the open one puts it away.
        self.current = if self.current.as_ref() == Some(&id) {
            None
        } else {
            Some(id)
        };
        cx.notify();
    }

    /// Whether a note's floating card is open, which Escape puts away before it closes the changes.
    pub fn card_open(&self, cx: &App) -> bool {
        crate::settings::current(cx).cards != Cards::Blocks && self.current.is_some()
    }

    /// Whether a card on `lines` of `path` goes under them in the diff rather than floating: always with Blocks, never
    /// with Floating, and where there's room, when beside the code it would hang over there isn't room for one
    /// `width` wide, narrowed down to a point, `shift` in from the right. `tall` is about how tall it is. It doesn't
    /// hang on where the diff is scrolled to, only on its width, so a card doesn't go back and forth while scrolling.
    fn drops_in(
        &self,
        path: &str,
        lines: Lines,
        tall: f32,
        width: Pixels,
        shift: Pixels,
        cx: &App,
    ) -> bool {
        match crate::settings::current(cx).cards {
            Cards::Blocks => return true,
            Cards::Floating => return false,
            Cards::FloatingWithRoom => {}
        }
        let viewport = self.state.read(cx).viewport_bounds();
        // Not laid out yet: floating, as it most often is, so it doesn't jump in a moment.
        let Some(diff) = self
            .diff
            .as_deref()
            .filter(|_| viewport.size.width > px(0.))
        else {
            return false;
        };
        let rem = self.rem;
        let rows = (tall / f32::from(rem * 1.7)).ceil() as usize;
        let chars = notes::rows_from(diff, path, lines.side, lines.start, rows)
            .iter()
            .map(|row| row.replace('\t', "    ").chars().count())
            .max()
            .unwrap_or(0);
        let text_right = rem * 9. + rem * 0.46 * chars as f32 + px(12.);
        let room = viewport.size.width - px(16.) - shift - text_right;
        room < (rem * 20.).min(width)
    }

    /// Whether the tour's stop goes under its lines in the diff rather than floating beside them.
    /// Defaults to inline pinned under its lines so explanations, watch-outs, and Q&A have full reading width;
    /// floats only when the user explicitly picked Floating in Settings.
    fn stop_dropped(&self, cx: &App) -> bool {
        crate::settings::current(cx).cards != Cards::Floating
    }

    /// How far in from the right a note's card keeps, to leave the tour's floating card room.
    fn mark_shift(&self, cx: &App) -> Pixels {
        if self.tour_anchor().is_some() && !self.stop_dropped(cx) {
            self.rem * STOP_WIDE + px(12.)
        } else {
            px(0.)
        }
    }

    /// Whether the note or comment `id`, on `lines` of `path`, goes under its lines rather than being a marker in the
    /// gutter. Only the one moved to is ever a card, so only it can need to.
    fn mark_dropped(&self, id: &ElementId, path: &str, lines: Lines, cx: &App) -> bool {
        let cards = crate::settings::current(cx).cards;
        cards == Cards::Blocks
            || (self.current.as_ref() == Some(id)
                && self.drops_in(
                    path,
                    lines,
                    MARK_TALL,
                    self.rem * MARK_WIDE,
                    self.mark_shift(cx),
                    cx,
                ))
    }

    /// Puts the floating card away.
    pub fn close_card(&mut self, cx: &mut Context<Self>) {
        self.current = None;
        cx.notify();
    }

    /// The Tour button in the heading: shows the tour, or puts it away, or asks the agent for one.
    fn tour_button_element(&self, cx: &mut Context<Self>) -> Option<Hinted> {
        // Local Changes' agent is the one writing them, so there's no one to ask for a tour of them.
        if self.tour.is_none() && self.subject.pull().is_none() {
            return None;
        }
        let active = self.rail == RailTab::Tour || self.tour_shown() || self.tour_loading;
        let detail = if self.tour_loading {
            t!("Building a guided tour of these changes.")
        } else {
            match &self.tour {
                Some(_) if active => t!("Puts the tour away. This button brings it back."),
                Some(_) => t!("Shows the agent's tour of these changes, where you left off."),
                None => t!("Asks the agent to walk you through these changes."),
            }
        }
        .into_owned();
        // A tour you haven't opened is the one place it's offered, so the button says so and how long it is.
        let fresh = self
            .tour
            .as_ref()
            .filter(|view| view.fresh && !active)
            .map(|view| view.tour.stops.len());
        let label = match fresh {
            Some(stops) => t!("Tour (%{count})", count = stops).into_owned(),
            None => t!("Tour").into_owned(),
        };
        Some(Hinted {
            button: Button::new("tour")
                .small()
                .when_else(
                    fresh.is_some(),
                    |button| button.outline(),
                    |button| button.ghost(),
                )
                .when_some(fresh, |button, _| button.icon(IconName::Bot))
                .selected(active)
                .toggled(active)
                .label(label)
                .on_click(cx.listener(|this, _, _, cx| this.tour_button(cx))),
            id: ElementId::from("tour-hint"),
            title: t!("Tour").into_owned(),
            detail,
            key: Some("t"),
        })
    }

    /// Collapsible interactive flow diagram strip above the diff when the active tour includes a diagram.
    fn tour_diagram_strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.layers.tour {
            return None;
        }
        let view = self.tour.as_ref()?;
        if !view.diagram_open || (self.rail != RailTab::Tour && !view.shown) {
            return None;
        }
        let active_stop = view.shown.then_some(view.at).flatten().map(|idx| idx + 1);
        let diagram = view.tour.diagram.clone()?;
        let stop_titles: Vec<String> = view
            .tour
            .stops
            .iter()
            .map(|stop| stop.title.clone())
            .collect();
        let weak = cx.entity().downgrade();
        let on_stop: crate::diagram::OnStop = Rc::new(move |index, _, cx| {
            let _ = weak.update(cx, |this, cx| this.jump_to_stop(index, cx));
        });
        let hide = Button::new("tour-diagram-hide")
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .accessibility_label(t!("Hide Diagram").into_owned())
            .tooltip(t!("Hide Diagram").into_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(view) = &mut this.tour {
                    view.diagram_open = false;
                    cx.notify();
                }
            }))
            .into_any_element();
        let theme = cx.theme();
        let surface = typecase::shell::recessed_colour(theme);
        let hairline = typecase::shell::hairline(theme);
        Some(
            div()
                .id("tour-diagram-strip")
                .debug_selector(|| "tour-diagram-strip".into())
                .flex_none()
                .px_4()
                .py_2p5()
                .bg(surface)
                .border_b_1()
                .border_color(hairline)
                .child(crate::diagram::render_diagram(
                    "changes-tour-diagram",
                    &diagram,
                    &stop_titles,
                    active_stop,
                    self.rem,
                    surface,
                    Some(hide),
                    on_stop,
                    cx,
                ))
                .into_any_element(),
        )
    }

    /// The card over the diff at the stop the tour is at.
    fn tour_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let TourView { at, shown, .. } = self.tour.as_ref()?;
        if !shown || !self.layers.tour {
            return None;
        }
        let theme = cx.theme();
        let card = v_flex()
            .id("tour-card")
            .occlude()
            .absolute()
            .right_6()
            .bottom_6()
            .w(rems(27.))
            .max_w_full()
            .p_4()
            .gap_2()
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_lg();
        let card = match at {
            // Not started, there's no stop to show; the Tour button says there's a tour.
            None => return None,
            Some(_) => {
                let stop_card = self.stop_card()?;
                let pinned = self.stop_dropped(cx);
                match self.tour_anchor() {
                    // Pinned under its lines in the diff, where it scrolls with the code.
                    Some(_) if pinned => return None,
                    // Floating beside them, following them as the diff scrolls.
                    Some((path, Some(lines))) => {
                        return self.anchored_stop(&stop_card, &path, lines, cx);
                    }
                    // With no lines to follow, in the corner.
                    _ => card.child(stop_content(
                        &stop_card,
                        false,
                        &cx.entity().downgrade(),
                        cx,
                    )),
                }
            }
        };
        Some(card.into_any_element())
    }

    /// Starts a note on the selected lines, or on the active tour stop's lines, or on the whole file last moved to.
    pub fn note_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A selection scrolled out of sight isn't what you're looking at, so it's passed over for the file you are.
        let state = self.state.read(cx);
        if let Some(range) = state.selected_lines().filter(|range| {
            let start = DiffLinePosition::new(range.path().clone(), range.side(), range.start());
            state.line_bounds(&start).is_some()
        }) {
            return self.compose_on(&range, window, cx);
        }
        if let Some(TourView {
            at: Some(index),
            shown: true,
            ..
        }) = &self.tour
        {
            return self.note_on_stop(*index, Ink::Consider, window, cx);
        }
        // With none selected, a note on the whole of the file being read: the one at the top of the diff, which
        // scrolling or the change keys may have moved past the file last picked from the list.
        let file = match &self.showing {
            Showing::Files(files) => self
                .state
                .read(cx)
                .top_file()
                .map(|path| path.to_string())
                .or_else(|| files.get(self.file).map(|file| file.path.to_string())),
            _ => None,
        };
        if let Some(path) = file {
            self.compose(
                Target::Lines(
                    Lines {
                        side: Side::New,
                        start: 0,
                        end: 0,
                    },
                    path,
                ),
                window,
                cx,
            );
        }
    }

    /// Starts a note on `range`, as the kit's add button gives it.
    fn compose_on(&mut self, range: &DiffLineRange, window: &mut Window, cx: &mut Context<Self>) {
        let side = match range.side() {
            DiffSide::Original => Side::Old,
            DiffSide::Modified => Side::New,
        };
        // A selection that runs from the old side into the new keeps to the side it began on.
        let end = if range.end_side() == range.side() {
            range.end()
        } else {
            range.start()
        };
        let lines = Lines {
            side,
            start: range.start().min(end) as u32,
            end: range.start().max(end) as u32,
        };
        self.compose(Target::Lines(lines, range.path().to_string()), window, cx);
    }

    fn compose(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder(
                    match target {
                        Target::Review if self.subject.pull().is_none() => {
                            t!("What should the agent do first?")
                        }
                        Target::Review => t!("What should the author read first?"),
                        _ => t!("What about these lines?"),
                    }
                    .into_owned(),
                )
        });
        let editing = match target {
            Target::Edit(id) => self.notes.iter().find(|note| note.id == id).cloned(),
            _ => None,
        };
        if let Some(note) = &editing {
            input.update(cx, |input, cx| {
                input.set_value(note.body.clone(), window, cx)
            });
        }
        let typed = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                this.keep(window, cx);
            }
        });
        // A reply is in pencil; a new note starts as a Finding to consider, the commonest; an edited one keeps its own.
        let ink = match target {
            Target::Edit(_) => editing.map_or(Ink::Note, |note| note.ink),
            Target::Reply(_) | Target::Answer { .. } | Target::Review => Ink::Note,
            Target::Lines(..) => Ink::Consider,
        };
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.composing = Some(Composing {
            target,
            ink,
            verdict: Verdict::Commented,
            input,
            _input: typed,
        });
        cx.notify();
    }

    /// Moves the note being written to the next ink.
    pub fn next_ink(&mut self, cx: &mut Context<Self>) {
        if let Some(composing) = &mut self.composing
            && matches!(composing.target, Target::Review)
        {
            let at = VERDICTS
                .iter()
                .position(|verdict| *verdict == composing.verdict)
                .unwrap_or(0);
            composing.verdict = VERDICTS[(at + 1) % VERDICTS.len()];
            cx.notify();
            return;
        }
        if let Some(composing) = &mut self.composing {
            let at = Ink::ALL
                .iter()
                .position(|ink| *ink == composing.ink)
                .unwrap_or(0);
            composing.ink = Ink::ALL[(at + 1) % Ink::ALL.len()];
            cx.notify();
        }
    }

    /// Puts the note being written away unkept.
    pub fn cancel_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composing = None;
        self.state.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Keeps the note being written, with the code on its lines, so it's found again after new commits.
    fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composing) = &self.composing else {
            return;
        };
        if matches!(composing.target, Target::Review) {
            cx.emit(Wrote);
            return self.post(window, cx);
        }
        let body = composing.input.read(cx).value().trim().to_string();
        if body.is_empty() {
            return;
        }
        cx.emit(Wrote);
        if let Target::Edit(id) = composing.target {
            let ink = composing.ink;
            self.queue
                .read(cx)
                .edit_note(id, &body, ink, &self.subject.key(), cx);
            self.cancel_note(window, cx);
            self.read_notes(true, cx);
            return;
        }
        let (path, lines, code, reply_to) = match &composing.target {
            Target::Lines(lines, path) | Target::Answer { lines, path, .. } => {
                let lines = (lines.start > 0).then_some(*lines);
                let code = match (&self.diff, lines) {
                    (Some(diff), Some(lines)) => {
                        code_at(&lines_of(diff, path, lines.side), lines.start, lines.end)
                    }
                    _ => String::new(),
                };
                (path.clone(), lines, code, None)
            }
            Target::Reply(id) => (String::new(), None, String::new(), Some(*id)),
            Target::Edit(_) | Target::Review => return,
        };
        let ink = composing.ink;
        let note = NewNote {
            repo: self.subject.repo().to_string(),
            pull: (ink != Ink::House).then(|| self.subject.key()),
            head: self.subject.head().to_string(),
            path,
            lines,
            code,
            ink,
            body,
            by: "you".to_string(),
            reply_to,
            suggestion: None,
            answers: None,
        };
        // The Agent panel talks about pull requests; Local Changes' agent is the one writing them.
        let told = match &composing.target {
            _ if self.subject.pull().is_none() => None,
            Target::Answer { about, .. } => Some(format!("{about}\n\n{}", note.body)),
            _ => reply_to.and_then(|root| self.telling(root, &note.body)),
        };
        self.queue.read(cx).add_note(&note, cx);
        self.cancel_note(window, cx);
        self.read_notes(true, cx);
        if let Some(message) = told {
            cx.emit(Replied {
                pull: self.name.clone(),
                message,
                show_panel: true,
            });
        }
    }

    /// What to tell the agent of `body`, a reply to note `root`, if an agent wrote or answered that note.
    fn telling(&self, root: i64, body: &str) -> Option<String> {
        let note = self.notes.iter().find(|note| note.id == root)?;
        let agents = self
            .notes
            .iter()
            .any(|other| (other.id == root || other.reply_to == Some(root)) && other.by != "you");
        if !agents {
            return None;
        }
        let at = match note.lines {
            Some(lines) if lines.start == lines.end => format!("{}:{}", note.path, lines.start),
            Some(lines) => format!("{}:{}-{}", note.path, lines.start, lines.end),
            None => note.path.clone(),
        };
        Some(format!(
            "{} {body}",
            t!("Replying to note #%{id} on %{at}:", id = root, at = at)
        ))
    }

    fn resolve(&mut self, id: i64, resolved: bool, cx: &mut Context<Self>) {
        self.queue.read(cx).resolve_note(id, resolved, cx);
        self.read_notes(true, cx);
    }

    fn delete(&mut self, id: i64, cx: &mut Context<Self>) {
        self.queue.read(cx).delete_note(id, cx);
        self.read_notes(true, cx);
    }

    /// The notes placed on the diff: where each shows, and the lines it tints.
    fn marks(
        &self,
        cx: &App,
    ) -> (
        Vec<DiffAnnotation>,
        Vec<DiffDecoration>,
        HashMap<ElementId, Mark>,
        usize,
    ) {
        let (Some(diff), Showing::Files(files)) = (&self.diff, &self.showing) else {
            return (vec![], vec![], HashMap::new(), 0);
        };
        let theme = cx.theme();
        // Floating, a mark with lines gets a marker in the gutter and its block floats when it's the current one, so
        // it has no row under its lines. One on a whole file has no line to float beside, and keeps its row.
        let floating = |id: &ElementId, path: &str, lines: Option<Lines>| {
            lines.is_some_and(|lines| !self.mark_dropped(id, path, lines, cx))
        };
        let (mut annotations, mut decorations, mut shown, mut elsewhere) =
            (vec![], vec![], HashMap::new(), 0);
        for root in self.notes.iter().filter(|note| {
            note.reply_to.is_none()
                && if note.ink == Ink::House {
                    self.layers.house
                } else {
                    self.layers.notes
                }
        }) {
            if !files.iter().any(|file| file.path.as_ref() == root.path) {
                // A House note on a file this pull request doesn't touch isn't about it; a note of its own is counted.
                if root.ink != Ink::House {
                    elsewhere += 1;
                }
                continue;
            }
            let now = root
                .lines
                .and_then(|lines| place(root, &lines_of(diff, &root.path, lines.side)));
            let id = note_id(root.id);
            let annotation = match now {
                Some(lines) => {
                    if root.resolved.is_none() {
                        let range = DiffLineRange::new(
                            root.path.clone(),
                            side(lines.side),
                            lines.start as usize,
                            lines.end as usize,
                        );
                        decorations.push(
                            DiffDecoration::new(range)
                                .with_background(ink(root.ink, theme).opacity(0.07)),
                        );
                    }
                    DiffAnnotation::line(
                        id.clone(),
                        DiffLinePosition::new(
                            root.path.clone(),
                            side(lines.side),
                            lines.end as usize,
                        ),
                    )
                }
                None => DiffAnnotation::file(id.clone(), root.path.clone()),
            };
            if !floating(&id, &root.path, now) {
                annotations.push(annotation);
            }
            shown.insert(
                id,
                Mark::Note(Box::new(Shown {
                    root: root.clone(),
                    replies: self
                        .notes
                        .iter()
                        .filter(|reply| reply.reply_to == Some(root.id))
                        .cloned()
                        .collect(),
                    gone: root.lines.is_some() && now.is_none(),
                    at: now,
                })),
            );
        }
        // House note files: only those on code this diff shows, or on a whole file it changes, are about it.
        let house = match &self.subject {
            Subject::Pull(pull) => self.queue.read(cx).house(pull),
            Subject::Local(_) => &self.local_house,
        };
        for (index, note) in house.iter().enumerate().filter(|_| self.layers.house) {
            if !files.iter().any(|file| file.path.as_ref() == note.path) {
                continue;
            }
            let lines = find(
                &note.code,
                None,
                Side::New,
                &lines_of(diff, &note.path, Side::New),
            );
            if lines.is_none() && !note.code.trim().is_empty() {
                continue;
            }
            let id = ElementId::from(SharedString::from(format!("house-{index}")));
            if let Some(lines) = lines {
                let range = DiffLineRange::new(
                    note.path.clone(),
                    side(lines.side),
                    lines.start as usize,
                    lines.end as usize,
                );
                decorations
                    .push(DiffDecoration::new(range).with_background(theme.info.opacity(0.07)));
            }
            if !floating(&id, &note.path, lines) {
                annotations.push(match lines {
                    Some(lines) => DiffAnnotation::line(
                        id.clone(),
                        DiffLinePosition::new(
                            note.path.clone(),
                            side(lines.side),
                            lines.end as usize,
                        ),
                    ),
                    None => DiffAnnotation::file(id.clone(), note.path.clone()),
                });
            }
            shown.insert(id, Mark::House(note.clone(), lines));
        }
        let commented = if self.layers.forge {
            self.commented(diff, files, cx)
        } else {
            vec![]
        };
        for (index, said) in commented.into_iter().enumerate() {
            let id = ElementId::from(SharedString::from(format!("forge-{index}")));
            if !floating(&id, &said.path, said.lines) {
                annotations.push(match said.lines {
                    Some(lines) => DiffAnnotation::line(
                        id.clone(),
                        DiffLinePosition::new(
                            said.path.clone(),
                            side(lines.side),
                            lines.end as usize,
                        ),
                    ),
                    None => DiffAnnotation::file(id.clone(), said.path.clone()),
                });
            }
            shown.insert(id, Mark::Comments(said));
        }
        // The tour's stop is pinned under its lines, which are tinted hard so it's plain what it's about.
        if let Some((path, now)) = self.tour_anchor() {
            let id = ElementId::from("tour-stop");
            // Pinned, the card is a row under the lines; floating, it's laid over the diff and the lines are only tinted.
            let pinned = self.stop_dropped(cx);
            match now {
                Some(lines) => {
                    if pinned {
                        annotations.push(DiffAnnotation::line(
                            id,
                            DiffLinePosition::new(
                                path.clone(),
                                side(lines.side),
                                lines.end as usize,
                            ),
                        ));
                    }
                    decorations.push(
                        DiffDecoration::new(DiffLineRange::new(
                            path,
                            side(lines.side),
                            lines.start as usize,
                            lines.end as usize,
                        ))
                        .with_background(theme.primary.opacity(0.20)),
                    );
                }
                None => annotations.push(DiffAnnotation::file(id, path)),
            }
        }
        (annotations, decorations, shown, elsewhere)
    }

    /// The Forge's review comments on the files this diff shows, those on one line together, each found by its code.
    fn commented(&self, diff: &str, files: &[File], cx: &App) -> Vec<Commented> {
        let Some(pull) = self.subject.pull() else {
            return vec![];
        };
        let Some(Talk::Loaded(comments)) = self.queue.read(cx).talk(pull) else {
            return vec![];
        };
        let mut said: Vec<(String, Option<u32>, String, Vec<Comment>)> = vec![];
        for comment in comments {
            let CommentKind::Inline {
                path, line, code, ..
            } = &comment.kind
            else {
                continue;
            };
            if !files.iter().any(|file| file.path.as_ref() == path) {
                continue;
            }
            match said
                .iter_mut()
                .find(|(at, on, with, _)| at == path && on == line && with == code)
            {
                Some((.., comments)) => comments.push(comment.clone()),
                None => said.push((path.clone(), *line, code.clone(), vec![comment.clone()])),
            }
        }
        said.into_iter()
            .map(|(path, line, code, comments)| {
                let (side, text) = commented(&code);
                let shown = lines_of(diff, &path, side);
                let near = line.map(|line| Lines {
                    side,
                    start: line,
                    end: line,
                });
                // A line the diff doesn't show can't hold it, so it goes on its file.
                let lines = find(text, near, side, &shown)
                    .filter(|lines| shown.iter().any(|(number, _)| *number == lines.start));
                Commented {
                    gone: lines.is_none() && line.is_some(),
                    path,
                    lines,
                    comments,
                }
            })
            .collect()
    }

    /// Starts an answer to `said`'s comments, on their lines.
    fn answer(&mut self, said: &Commented, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = said.comments.first() else {
            return;
        };
        let at = match said.lines {
            Some(lines) => format!("{}:{}", said.path, lines.start),
            None => said.path.clone(),
        };
        let quoted: String = said
            .comments
            .iter()
            .map(|comment| {
                format!(
                    "> {}: {}\n",
                    comment.author,
                    comment.body.trim().replace('\n', "\n> ")
                )
            })
            .collect();
        let about = format!(
            "{}\n{quoted}",
            t!(
                "Answering %{author}'s review comment on %{at}:",
                author = first.author,
                at = at
            )
        );
        self.compose(
            Target::Answer {
                lines: said.lines.unwrap_or(Lines {
                    side: Side::New,
                    start: 0,
                    end: 0,
                }),
                path: said.path.clone(),
                about,
            },
            window,
            cx,
        );
    }

    /// Shows `patch`, once it's arrived. A diff the kit can't read says why rather than showing nothing.
    pub fn fill(&mut self, patch: Option<&Patch>, cx: &mut Context<Self>) {
        // Local Changes are read from the clone, not handed over by the queue.
        if self.conflicts.is_some()
            || !matches!(self.showing, Showing::Loading)
            || self.subject.pull().is_none()
        {
            return;
        }
        match patch {
            None | Some(Patch::Loading) => return,
            Some(Patch::Failed(why)) => self.showing = Showing::Failed(why.clone()),
            Some(Patch::Loaded(text)) => {
                self.whole = Some(text.clone());
                self.show(text.clone(), cx);
            }
        }
        cx.notify();
    }

    /// Shows `text`, a diff: the pull request's, or what's changed in it since it was last looked at.
    fn show(&mut self, text: Arc<str>, cx: &mut Context<Self>) {
        self.diff = Some(text);
        self.wide = None;
        self.widening = None;
        self.file = 0;
        if self.display(false, cx) {
            self.read_viewed(cx);
            self.read_notes(true, cx);
            self.show_revealing(cx);
            if self.revealing.is_none()
                && self
                    .tour
                    .as_ref()
                    .is_some_and(|view| view.shown && view.at.is_some())
            {
                self.show_stop(cx);
            }
            self.widen(cx);
        }
        cx.notify();
    }

    /// Lays out the diff showing: with the whole files once they've been read, and without changes to whitespace
    /// alone if they're hidden. `in_place` keeps the line at the top where it is, for the same diff shown another way.
    /// False if it couldn't be read.
    fn display(&mut self, in_place: bool, cx: &mut Context<Self>) -> bool {
        if self.conflicts.is_some() {
            return false;
        }
        let Some(diff) = self.diff.clone() else {
            return false;
        };
        let text = self.wide.clone().unwrap_or(diff);
        let text: Arc<str> = if crate::restore::whitespace_hidden(cx) {
            diffs::ignore_whitespace(&text).into()
        } else {
            text
        };
        match DiffFile::parse(&text) {
            Ok(mut files) => {
                // By folder, so the list shows each folder once, and the diff in the same order as the list.
                files.sort_by(|a, b| {
                    (folder_of(a.path()), a.path()).cmp(&(folder_of(b.path()), b.path()))
                });
                self.showing = Showing::Files(
                    files
                        .iter()
                        .map(|file| File {
                            path: file.path().clone(),
                            status: file.status(),
                            added: file.additions(),
                            taken: file.deletions(),
                        })
                        .collect(),
                );
                self.file = self.file.min(files.len().saturating_sub(1));
                // Laid out again, each file shows only what's around its changes.
                self.whole_files = false;
                self.state.update(cx, |state, cx| {
                    if in_place {
                        state.replace_files_in_place(files, cx);
                    } else {
                        state.set_files(files, cx);
                    }
                });
                true
            }
            // Widened wrongly, it's shown as it came.
            Err(_) if self.wide.is_some() => {
                self.wide = None;
                self.display(in_place, cx)
            }
            Err(error) => {
                self.showing =
                    Showing::Failed(format!("{}: {error}", t!("The diff couldn't be read")));
                false
            }
        }
    }

    /// Lays the diff out again, keeping your place, as whitespace is hidden or shown.
    pub fn redisplay(&mut self, cx: &mut Context<Self>) {
        if self.display(true, cx) {
            cx.notify();
        }
    }

    /// Reads the whole of each changed file as it is at the head, to show more of it around the changes: Local
    /// Changes' from their clone, a pull request's from a clone of yours with its head commit. Nothing is fetched, so
    /// without such a clone the diff stays as the Forge gave it.
    fn widen(&mut self, cx: &mut Context<Self>) {
        if self.conflicts.is_some() || self.wide.is_some() || self.widening.is_some() {
            return;
        }
        let Some(diff) = self.diff.clone() else {
            return;
        };
        // Where to read the files from, and the commit to read them at: Local Changes' clone as it is on the disk, or
        // a clone of yours that has the pull request's head commit, so nothing need be fetched.
        let (roots, head) = match &self.subject {
            Subject::Local(checkout) => (vec![checkout.root.clone()], None),
            // Neither the made-up pull requests nor tests have clones to read.
            Subject::Pull(_)
                if self.queue.read(cx).made_up() || cfg!(feature = "screenshot") || cfg!(test) =>
            {
                return;
            }
            Subject::Pull(pull) => {
                // Asked again as the changes draw, since the clones are found in the background.
                let Some(roots) =
                    crate::clones::of(&pull.repo, cx).filter(|roots| !roots.is_empty())
                else {
                    return;
                };
                (roots, Some(pull.head.clone()))
            }
        };
        let read = diff.clone();
        let wide = cx.background_spawn(async move {
            match head {
                None => diffs::widen(&read, |path| read_head_file(&roots[0], path)),
                Some(head) => {
                    let Some(root) = roots
                        .iter()
                        .find(|root| redpen_core::clones::has_commit(root, &head))
                    else {
                        return read.to_string();
                    };
                    diffs::widen(&read, |path| {
                        let inside = Path::new(path)
                            .components()
                            .all(|part| matches!(part, Component::Normal(_)));
                        inside
                            .then(|| redpen_core::clones::read_at(root, &head, path))
                            .flatten()
                            .filter(|text| text.len() as u64 <= WHOLE_FILE_MOST)
                    })
                }
            }
        });
        self.widening = Some(cx.spawn(async move |this, cx| {
            let wide = wide.await;
            let _ = this.update(cx, |this, cx| {
                // Another diff came while it was read, or Resolve Conflicts took over DiffState.
                if this.conflicts.is_some() || this.diff.as_ref() != Some(&diff) {
                    return;
                }
                if wide.as_str() != &*diff {
                    this.wide = Some(wide.into());
                    this.display(true, cx);
                    cx.notify();
                }
            });
        }));
    }

    /// Floats `agent` over the diff, or none.
    pub fn set_floating_agent(
        &mut self,
        agent: Option<Entity<typecase::agent::AgentPanel>>,
        cx: &mut Context<Self>,
    ) {
        if self.floating_agent != agent {
            self.floating_agent = agent;
            cx.notify();
        }
    }

    /// Shows the whole of every file, or only the lines around the changes again.
    pub fn toggle_whole_files(&mut self, cx: &mut Context<Self>) {
        if self.wide.is_none() {
            return self.tell(
                t!("The whole files aren't here yet: they're read from a copy of the repository.")
                    .into_owned(),
                cx,
            );
        }
        self.whole_files = !self.whole_files;
        let whole = self.whole_files;
        self.state.update(cx, |state, cx| {
            if whole {
                state.expand_unchanged(cx);
            } else {
                state.collapse_unchanged(cx);
            }
        });
    }

    /// Says `said` over the changes.
    pub(crate) fn tell(&mut self, said: String, cx: &mut Context<Self>) {
        self.said = Some(said);
        cx.notify();
    }

    /// Reads which files are marked Viewed and, of them, folds away those whose changes are as they were.
    fn read_viewed(&mut self, cx: &mut Context<Self>) {
        let whole = self.whole.clone().or_else(|| self.diff.clone());
        self.fingerprints = whole
            .map(|whole| {
                diffs::sections(&whole)
                    .into_iter()
                    .map(|section| (section.path, diffs::fingerprint(section.text)))
                    .collect()
            })
            .unwrap_or_default();
        self.viewed = self.queue.read(cx).viewed(&self.subject.key(), cx);
        // Those whose changes have changed since are unfolded, as they've something new to read.
        let folds: Vec<(String, bool)> = self
            .fingerprints
            .keys()
            .filter(|path| self.viewed.contains_key(*path))
            .map(|path| (path.clone(), self.is_viewed(path)))
            .collect();
        self.state.update(cx, |state, cx| {
            for (path, viewed) in &folds {
                state.set_file_collapsed(path, *viewed, cx);
            }
        });
    }

    /// Whether `path` is marked Viewed now, and folded in the diff: for tests.
    #[cfg(test)]
    pub fn viewed_and_folded(&self, path: &str, cx: &App) -> (bool, bool) {
        (
            self.is_viewed(path),
            self.state.read(cx).is_file_collapsed(path),
        )
    }

    /// Whether `path` is marked Viewed and its changes are still the ones it was marked with.
    fn is_viewed(&self, path: &str) -> bool {
        self.fingerprints
            .get(path)
            .is_some_and(|now| self.viewed.get(path) == Some(now))
    }

    /// The file being read, by its index in the list: the one at the top of the diff, which may have been scrolled
    /// to since the last moved to with the list or the keys.
    fn on_screen(&self, cx: &App) -> Option<usize> {
        let Showing::Files(files) = &self.showing else {
            return None;
        };
        let top = self.state.read(cx).top_file();
        top.and_then(|top| files.iter().position(|file| file.path == top))
            .or_else(|| (self.file < files.len()).then_some(self.file))
    }

    /// The path of the file being read.
    fn current_path(&self, cx: &App) -> Option<String> {
        match &self.showing {
            Showing::Files(files) => self
                .on_screen(cx)
                .and_then(|at| files.get(at))
                .map(|file| file.path.to_string()),
            _ => None,
        }
    }

    /// Marks `path`, or the file last moved to, Viewed and folds it away, or marks it not and unfolds it. Marking the
    /// file you're on moves on to the next, as you'd read on.
    pub fn toggle_viewed(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let on_screen = self.on_screen(cx);
        let current = self.current_path(cx);
        let Some(path) = path.or_else(|| current.clone()) else {
            return;
        };
        let viewed = !self.is_viewed(&path);
        let fingerprint = self.fingerprints.get(&path).cloned();
        if viewed && fingerprint.is_none() {
            return;
        }
        let fingerprint = fingerprint.filter(|_| viewed);
        self.queue
            .read(cx)
            .set_viewed(&self.subject.key(), &path, fingerprint.as_deref(), cx);
        match fingerprint {
            Some(fingerprint) => self.viewed.insert(path.clone(), fingerprint),
            None => self.viewed.remove(&path),
        };
        self.state
            .update(cx, |state, cx| state.set_file_collapsed(&path, viewed, cx));
        if viewed && current.as_deref() == Some(path.as_str()) {
            let count = match &self.showing {
                Showing::Files(files) => files.len(),
                _ => 0,
            };
            if let Some(at) = on_screen.filter(|at| at + 1 < count) {
                self.show_file(at + 1, cx);
            }
        }
        cx.notify();
    }

    /// Folds the folder of the file last moved to away in the list, or unfolds it.
    pub fn fold_current(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.current_path(cx) {
            self.toggle_folder(folder_of(&path).to_string(), cx);
        }
    }

    fn toggle_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        if !self.folded.remove(&folder) {
            self.folded.insert(folder);
        }
        cx.notify();
    }

    /// Copies `path`, or the path of the file last moved to.
    pub fn copy_path(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if let Some(path) = path.or_else(|| self.current_path(cx)) {
            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
            self.tell(t!("Copied “%{path}”.", path = path).into_owned(), cx);
        }
    }

    /// Shows only what's changed since the changes were last looked at, or everything again.
    pub fn toggle_since(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(base) = self.since.clone() else {
            self.said =
                Some(t!("Nothing's new since you last looked at these changes.").into_owned());
            cx.notify();
            return;
        };
        if self.only_since {
            self.only_since = false;
            if let Some(whole) = self.whole.clone() {
                self.show(whole, cx);
            }
            self.said = None;
            return;
        }
        let Some(pull) = self.subject.pull() else {
            return;
        };
        let task = self.queue.read(cx).compare(pull, &base, cx);
        self.said = Some(t!("Asking for what's new…").into_owned());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let compared = task.await;
            let _ = this.update(cx, |this, cx| {
                match compared {
                    Ok(text) => {
                        this.only_since = true;
                        this.said = Some(
                            t!(
                                "Only what's new since %{commit}. ⇧S shows everything.",
                                commit = redpen_forges::short(&base)
                            )
                            .into_owned(),
                        );
                        this.show(text.into(), cx);
                    }
                    Err(error) => {
                        this.said = Some(format!("{error:#}"));
                        this.said_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether these are `pull`'s changes.
    pub fn is_of(&self, pull: &Pull) -> bool {
        self.subject.key() == pull.key()
    }

    /// The files shown, in order, and what was said last, for tests to read.
    #[cfg(test)]
    pub fn shown(&self) -> (Vec<String>, Option<String>) {
        let paths = match &self.showing {
            Showing::Files(files) => files.iter().map(|file| file.path.to_string()).collect(),
            _ => vec![],
        };
        (paths, self.said.clone())
    }

    /// What the notes on these changes are kept under, to tell whether a note is on them.
    pub fn key(&self) -> String {
        self.subject.key()
    }

    /// Reads Local Changes from the clone again: the diff, the House note files and the branch, which may have
    /// changed under it. A pull request's changes come from the queue instead, so this leaves them be.
    pub fn reread(&mut self, cx: &mut Context<Self>) {
        // When resolving a PR in a worktree, refresh its conflict state from the worktree.
        if let Some(root) = self
            .conflicts
            .as_ref()
            .filter(|mode| self.subject.pull().is_some() && mode.ready_to_push.is_none())
            .map(|mode| mode.state.root.clone())
        {
            if self.rereading.is_some() {
                return;
            }
            let read = cx.background_spawn(async move { redpen_core::conflicts::detect(&root) });
            self.rereading = Some(cx.spawn(async move |this, cx| {
                let read = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.rereading = None;
                    if let Ok(Some(next)) = read
                        && let Some(mode) = &mut this.conflicts
                    {
                        mode.refresh_from(next, &this.state, cx);
                    }
                    this.read_notes(true, cx);
                    cx.notify();
                });
            }));
            return;
        }
        let Subject::Local(checkout) = &self.subject else {
            return;
        };
        if self.rereading.is_some() {
            return;
        }
        let root = checkout.root.clone();
        let read = cx.background_spawn(async move {
            let detected_conflicts = redpen_core::conflicts::detect(&root).ok().flatten();
            let checkout = Checkout::open(&root)?;
            let diff = if detected_conflicts.is_some() {
                String::new()
            } else {
                checkout.diff()?
            };
            let house = checkout.house_notes();
            anyhow::Ok((checkout, diff, house, detected_conflicts))
        });
        self.rereading = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.rereading = None;
                match read {
                    Ok((checkout, diff, house, detected_conflicts)) => {
                        this.name = checkout.name();
                        this.subject = Subject::Local(checkout);
                        this.local_house = house;
                        if let Some(conflict_state) = detected_conflicts {
                            if let Some(mode) = &mut this.conflicts {
                                mode.refresh_from(conflict_state, &this.state, cx);
                            } else {
                                this.enter_conflict_mode(conflict_state, None, cx);
                            }
                        } else {
                            if this.conflicts.take().is_some() {
                                let topic = this.conflict_topic();
                                crate::copies::set_conflict_folder(topic, None, cx);
                                this.diff = None;
                            }
                            // The same diff again keeps your place in it; a changed one starts it over.
                            if this.diff.as_deref() != Some(diff.as_str()) {
                                this.whole = Some(diff.clone().into());
                                this.show(diff.into(), cx);
                            }
                        }
                        // The branch may be another now, with notes of its own.
                        this.read_notes(true, cx);
                    }
                    Err(error) => {
                        let why =
                            format!("{}: {error:#}", t!("The local changes couldn't be read"));
                        // Shown in place of the diff the first time, and over the last one read after that.
                        if this.diff.is_none() {
                            this.showing = Showing::Failed(why);
                        } else {
                            this.said = Some(why);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Says that what was asked needs a pull request, which Local Changes aren't yet.
    fn needs_pull(&mut self, cx: &mut Context<Self>) -> bool {
        if self.subject.pull().is_some() {
            return false;
        }
        self.said = Some(
            t!("Local changes stay here: a House note is proposed through a pull request, which these aren't yet.")
                .into_owned(),
        );
        cx.notify();
        true
    }

    /// Scrolls to note `id` and selects its lines, or its file's header if its code has gone; a reply shows the note
    /// it answers. Until the diff arrives, it waits.
    pub fn reveal(&mut self, id: i64, cx: &mut Context<Self>) {
        self.revealing = Some(id);
        // An agent's note can be newer than the last reading.
        self.read_notes(false, cx);
        self.show_revealing(cx);
    }

    /// Scrolls to `lines` of `path`, which a link from the agent named, and selects them; with none, to the file.
    /// Until the diff has arrived, it waits.
    pub fn reveal_lines(&mut self, path: &str, lines: Option<Lines>, cx: &mut Context<Self>) {
        self.revealing_lines = Some((path.to_string(), lines));
        self.show_revealing(cx);
    }

    fn show_revealing(&mut self, cx: &mut Context<Self>) {
        if let Some((path, lines)) = self.revealing_lines.clone() {
            let (Some(_), Showing::Files(files)) = (&self.diff, &self.showing) else {
                return;
            };
            let index = files.iter().position(|file| file.path.as_ref() == path);
            self.revealing_lines = None;
            if let Some(index) = index {
                self.current = None;
                self.go_to(index, &path, lines, cx);
            }
            return;
        }
        let (Some(id), Some(diff), Showing::Files(files)) =
            (self.revealing, self.diff.clone(), &self.showing)
        else {
            return;
        };
        self.revealing = None;
        let Some(note) = self.notes.iter().find(|note| note.id == id) else {
            return;
        };
        let root = note
            .reply_to
            .and_then(|parent| self.notes.iter().find(|note| note.id == parent))
            .unwrap_or(note)
            .clone();
        let Some(index) = files
            .iter()
            .position(|file| file.path.as_ref() == root.path)
        else {
            return;
        };
        let now = root
            .lines
            .and_then(|lines| place(&root, &lines_of(&diff, &root.path, lines.side)));
        self.current = Some(note_id(root.id));
        self.go_to(index, &root.path, now, cx);
    }

    /// Scrolls to `lines` of `path`, the `index`th file, and selects them; with none, to the file.
    fn go_to(&mut self, index: usize, path: &str, lines: Option<Lines>, cx: &mut Context<Self>) {
        let Some(lines) = lines else {
            self.show_file(index, cx);
            return;
        };
        self.file = index;
        let path = SharedString::from(path.to_string());
        self.state.update(cx, |state, cx| {
            state.scroll_to_line(
                DiffLinePosition::new(path.clone(), side(lines.side), lines.start as usize),
                cx,
            );
            state.set_selected_lines(
                Some(DiffLineRange::new(
                    path,
                    side(lines.side),
                    lines.start as usize,
                    lines.end as usize,
                )),
                cx,
            );
        });
        cx.notify();
    }

    /// Scrolls to a tour's stop without selecting its lines: a selection is painted over anything else, and only while the
    /// diff has the focus, which the card's buttons take, so the stop's lines are tinted by the tour instead.
    fn go_to_stop(
        &mut self,
        index: usize,
        path: &str,
        lines: Option<Lines>,
        cx: &mut Context<Self>,
    ) {
        let Some(lines) = lines else {
            return self.show_file(index, cx);
        };
        self.file = index;
        let path = SharedString::from(path.to_string());
        self.state.update(cx, |state, cx| {
            state.set_selected_lines(None, cx);
            state.scroll_to_line(
                DiffLinePosition::new(path, side(lines.side), lines.start as usize),
                cx,
            );
        });
        cx.notify();
    }

    /// The notes and review comments in the order they're shown: by file, then line, those on a whole file first.
    fn in_order(&self, cx: &App) -> (Vec<ElementId>, HashMap<ElementId, Mark>) {
        let (_, _, marks, _) = self.marks(cx);
        let Showing::Files(files) = &self.showing else {
            return (vec![], marks);
        };
        let file_of = |path: &str| files.iter().position(|file| file.path.as_ref() == path);
        let mut order: Vec<ElementId> = marks.keys().cloned().collect();
        order.sort_by_key(|id| {
            let mark = &marks[id];
            (
                file_of(mark.path()),
                mark.lines().map_or(0, |lines| lines.start),
                id.to_string(),
            )
        });
        (order, marks)
    }

    /// Moves to the next note or review comment, or with `forward` false the one before, and selects its lines.
    pub fn step_note(&mut self, forward: bool, cx: &mut Context<Self>) {
        let (order, marks) = self.in_order(cx);
        if order.is_empty() {
            return;
        }
        let at = self
            .current
            .as_ref()
            .and_then(|current| order.iter().position(|id| id == current));
        let to = match (at, forward) {
            (None, true) => 0,
            (None, false) => order.len() - 1,
            (Some(at), true) => (at + 1).min(order.len() - 1),
            (Some(at), false) => at.saturating_sub(1),
        };
        let id = order[to].clone();
        let mark = &marks[&id];
        let (path, lines) = (mark.path().to_string(), mark.lines());
        let Showing::Files(files) = &self.showing else {
            return;
        };
        let Some(index) = files.iter().position(|file| file.path.as_ref() == path) else {
            return;
        };
        self.current = Some(id);
        self.go_to(index, &path, lines, cx);
    }

    /// Makes the note or review comment `id` the current one, and validates it, as `⇧V` does there.
    fn validate_mark(&mut self, id: ElementId, window: &mut Window, cx: &mut Context<Self>) {
        self.current = Some(id);
        cx.notify();
        let name = "changes.validate";
        window.dispatch_action(Box::new(crate::shortcuts::RunAction { name }), cx);
    }

    /// The current note or review comment, if it's still shown.
    fn current_mark(&self, cx: &App) -> Option<Mark> {
        let current = self.current.as_ref()?;
        let (_, mut marks) = self.in_order(cx);
        marks.remove(current)
    }

    /// Replies to the current note, or answers the current review comment.
    pub fn reply_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_mark(cx) {
            Some(Mark::Note(shown)) => self.compose(Target::Reply(shown.root.id), window, cx),
            Some(Mark::Comments(said)) => self.answer(&said, window, cx),
            Some(Mark::House(..)) | None => {}
        }
    }

    /// Edits the current note's words and ink, unless it's gone to the Forge or the agent already.
    pub fn edit_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Mark::Note(shown)) = self.current_mark(cx)
            && editable(&shown.root)
        {
            self.compose(Target::Edit(shown.root.id), window, cx);
        }
    }

    /// Resolves the current note, or opens it again if it's resolved.
    pub fn resolve_current(&mut self, cx: &mut Context<Self>) {
        if let Some(Mark::Note(shown)) = self.current_mark(cx) {
            self.resolve(shown.root.id, shown.root.resolved.is_none(), cx);
        }
    }

    /// The current note or review comment as a validator is given it, and the note its verdict is kept as, with no
    /// words yet: a reply to a note, or a note of yours on a review comment's lines, which, like any, stays in Red Pen
    /// unless it's promoted. None for Local Changes, whose agent is the one writing them, or a House note.
    pub fn claim(&self, cx: &App) -> Option<(Claim, NewNote)> {
        self.subject.pull()?;
        let at = |path: &str, lines: Option<Lines>| match lines {
            Some(lines) if lines.start == lines.end => format!("{path}:{}", lines.start),
            Some(lines) => format!("{path}:{}-{}", lines.start, lines.end),
            None => path.to_string(),
        };
        let mut verdict = NewNote {
            repo: self.subject.repo().to_string(),
            pull: Some(self.subject.key()),
            head: self.subject.head().to_string(),
            path: String::new(),
            lines: None,
            code: String::new(),
            ink: Ink::Note,
            body: String::new(),
            by: String::new(),
            reply_to: None,
            suggestion: None,
            answers: None,
        };
        match self.current_mark(cx)? {
            Mark::Note(shown) => {
                let root = &shown.root;
                let said = std::iter::once(root)
                    .chain(&shown.replies)
                    .map(|note| (note.by.clone(), note.body.clone()))
                    .collect();
                verdict.reply_to = Some(root.id);
                Some((
                    Claim {
                        at: at(&root.path, shown.at.or(root.lines)),
                        code: root.code.clone(),
                        said,
                    },
                    verdict,
                ))
            }
            Mark::Comments(commented) => {
                let code = match (&self.diff, commented.lines) {
                    (Some(diff), Some(lines)) => code_at(
                        &lines_of(diff, &commented.path, lines.side),
                        lines.start,
                        lines.end,
                    ),
                    _ => String::new(),
                };
                let said = commented
                    .comments
                    .iter()
                    .map(|comment| (comment.author.clone(), comment.body.clone()))
                    .collect();
                verdict.path = commented.path.clone();
                verdict.lines = commented.lines;
                verdict.code = code.clone();
                Some((
                    Claim {
                        at: at(&commented.path, commented.lines),
                        code,
                        said,
                    },
                    verdict,
                ))
            }
            Mark::House(..) => None,
        }
    }

    /// What to start a message to the agent with, to ask about what's selected: the lines, quoted, or else the note or
    /// review comment moved to last.
    pub fn asking(&self, cx: &App) -> Option<String> {
        let said = self.asking_about_selection(cx);
        // At a stop of the tour, it's the stop that's asked about, with the lines it's on quoted if it has some.
        match &self.tour {
            Some(TourView {
                tour,
                at: Some(at),
                shown: true,
                ..
            }) => {
                let stop = &tour.stops[*at];
                let about = format!("About stop {} of the tour “{}”, ", at + 1, tour.title);
                Some(
                    match said.as_deref().and_then(|said| said.strip_prefix("About ")) {
                        Some(rest) => format!("{about}{rest}"),
                        None => format!("{about}{}: ", stop.at()),
                    },
                )
            }
            _ => said,
        }
    }

    fn asking_about_selection(&self, cx: &App) -> Option<String> {
        if let (Some(range), Some(diff)) = (self.state.read(cx).selected_lines(), &self.diff) {
            let side = match range.side() {
                DiffSide::Original => Side::Old,
                DiffSide::Modified => Side::New,
            };
            let (start, end) = (
                range.start().min(range.end()),
                range.start().max(range.end()),
            );
            let path = range.path().to_string();
            let code = code_at(&lines_of(diff, &path, side), start as u32, end as u32);
            let at = if start == end {
                format!("{path}:{start}")
            } else {
                format!("{path}:{start}-{end}")
            };
            // Only lines the diff shows have code to quote; the others are named.
            return Some(if code.is_empty() {
                format!("About {at}: ")
            } else {
                format!("About {at}:\n```\n{code}\n```\n")
            });
        }
        match self.current_mark(cx)? {
            Mark::Note(shown) => Some(format!(
                "About note #{} on {}: ",
                shown.root.id, shown.root.path
            )),
            Mark::House(note, _) => Some(format!(
                "About the House note in {} on {}: ",
                note.file, note.path
            )),
            Mark::Comments(said) => {
                let first = said.comments.first()?;
                Some(format!(
                    "About {}'s review comment on {}: “{}”\n",
                    first.author,
                    said.path,
                    first.body.trim()
                ))
            }
        }
    }

    /// Puts the current note in your next review on the Forge, or takes it out. House notes stay in Red Pen.
    pub fn promote_current(&mut self, cx: &mut Context<Self>) {
        if let Some(Mark::Note(shown)) = self.current_mark(cx) {
            self.promote(&shown.root, cx);
        }
    }

    fn promote(&mut self, note: &Note, cx: &mut Context<Self>) {
        if note.ink == Ink::House || note.posted.is_some() {
            return;
        }
        // An answer to a comment on the Forge isn't part of a review: it's posted to that comment's thread, now.
        cx.emit(Wrote);
        if note.answers.is_some() {
            return self.post_answer(note, cx);
        }
        self.queue
            .read(cx)
            .promote_note(note.id, !note.promoted, cx);
        self.read_notes(true, cx);
    }

    /// Posts the draft answer `note` to the Forge comment it answers, as you.
    fn post_answer(&mut self, note: &Note, cx: &mut Context<Self>) {
        let (Some(pull), Some(answer)) = (
            self.subject.pull().cloned(),
            redpen_core::notes::answer(note),
        ) else {
            return;
        };
        if self.posting {
            return;
        }
        let task = self.queue.read(cx).post_answer(&pull, answer, cx);
        let id = note.id;
        self.posting = true;
        self.said = Some(t!("Posting your answer…").into_owned());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let posted = task.await;
            let _ = this.update(cx, |this, cx| {
                this.posting = false;
                match posted {
                    Ok(url) => {
                        this.queue.read(cx).posted_notes(&[id], &url, cx);
                        this.said = Some(t!("Your answer is on the forge.").into_owned());
                        this.read_notes(true, cx);
                    }
                    // The draft stays, to post again once whatever's wrong is put right.
                    Err(error) => {
                        this.said = Some(format!("{error:#}"));
                        this.said_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Proposes the current House note, a draft, as a file in the repository.
    pub fn propose_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Mark::Note(shown)) = self.current_mark(cx) {
            self.propose(&shown.root, window, cx);
        }
    }

    /// Opens a pull request adding `note`'s file to `docs/house-notes`, and keeps where, so it's proposed only once.
    fn propose(&mut self, note: &Note, window: &mut Window, cx: &mut Context<Self>) {
        if note.ink != Ink::House || note.posted.is_some() || self.posting || self.needs_pull(cx) {
            return;
        }
        let Some(pull) = self.subject.pull().cloned() else {
            return;
        };
        let file = HouseNote {
            file: house::file_name(&note.body),
            path: note.path.clone(),
            code: note.code.clone(),
            // You, as the Forge knows you; an agent's note keeps its name.
            by: if note.by == "you" {
                pull.viewer.clone()
            } else {
                note.by.clone()
            },
            body: note.body.clone(),
        };
        let (id, name) = (note.id, file.file.clone());
        let task = self.queue.read(cx).propose_house(&pull, file, cx);
        self.posting = true;
        self.said = Some(t!("Proposing the House note…").into_owned());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let proposed = task.await;
            let _ = this.update(cx, |this, cx| {
                this.posting = false;
                match proposed {
                    Ok(url) => {
                        this.queue.read(cx).posted_notes(&[id], &url, cx);
                        this.said = Some(
                            t!(
                                "Proposed as %{file}. It's the team's once that pull request merges.",
                                file = name
                            )
                            .into_owned(),
                        );
                        this.read_notes(true, cx);
                    }
                    Err(error) => {
                        this.said = Some(format!("{error:#}"));
                        this.said_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The notes waiting to go in your review, oldest first.
    fn promoted(&self) -> Vec<&Note> {
        self.notes
            .iter()
            .filter(|note| {
                note.promoted
                    && note.posted.is_none()
                    && note.reply_to.is_none()
                    && note.answers.is_none()
            })
            .collect()
    }

    /// Opens your review at the foot of the diff, or if it's open already, posts it.
    pub fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .composing
            .as_ref()
            .is_some_and(|composing| matches!(composing.target, Target::Review))
        {
            return self.post(window, cx);
        }
        self.compose(Target::Review, window, cx);
    }

    /// Posts your review, if it's open.
    pub fn post_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .composing
            .as_ref()
            .is_some_and(|composing| matches!(composing.target, Target::Review))
        {
            self.post(window, cx);
        }
    }

    /// The review or round being written: its summary, its verdict, and the promoted notes on their lines as the
    /// diff now has them. None, and says why, if there's nothing in it to send.
    fn writing(&mut self, cx: &mut Context<Self>) -> Option<Writing> {
        let (Some(composing), Some(diff)) = (&self.composing, self.diff.clone()) else {
            return None;
        };
        let summary = composing.input.read(cx).value().to_string();
        let verdict = composing.verdict;
        let promoted: Vec<(Note, Option<Lines>)> = self
            .promoted()
            .into_iter()
            .map(|note| {
                let now = note
                    .lines
                    .and_then(|lines| place(note, &lines_of(&diff, &note.path, lines.side)));
                (note.clone(), now)
            })
            .collect();
        // Approving says enough on its own; anything else needs words or comments.
        if summary.trim().is_empty() && promoted.is_empty() && verdict != Verdict::Approved {
            self.said = Some(t!("Write a summary or promote a note (p) first.").into_owned());
            cx.notify();
            return None;
        }
        Some(Writing {
            summary,
            verdict,
            promoted,
        })
    }

    /// The round being written, as the agent will read it.
    fn round_text(&mut self, cx: &mut Context<Self>) -> Option<(String, Verdict, Vec<i64>)> {
        let Subject::Local(checkout) = &self.subject else {
            return None;
        };
        let branch = checkout.branch.clone();
        let Writing {
            summary,
            verdict,
            promoted,
        } = self.writing(cx)?;
        let ids = promoted.iter().map(|(note, _)| note.id).collect();
        Some((
            rounds::text(&branch, &summary, verdict, &promoted),
            verdict,
            ids,
        ))
    }

    /// Sends the round being written to the agent writing Local Changes: kept for `redpen poll` to hand over, with its
    /// notes noted as sent in it.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, verdict, ids)) = self.round_text(cx) else {
            return;
        };
        let key = self.subject.key();
        let Some(id) = self.queue.read(cx).send_round(&key, verdict, &text, cx) else {
            self.said = Some(t!("The round couldn't be kept. The log says why.").into_owned());
            cx.notify();
            return;
        };
        self.queue
            .read(cx)
            .posted_notes(&ids, &format!("{ROUND_LINK}{id}"), cx);
        self.said = Some(
            t!("Sent. An agent running `redpen poll .` in the clone has it now; one that isn't gets it when it does.")
                .into_owned(),
        );
        self.cancel_note(window, cx);
        self.read_notes(true, cx);
    }

    /// Copies the round being written as a prompt, for an agent that doesn't poll, leaving it unsent.
    pub fn copy_round(&mut self, cx: &mut Context<Self>) {
        let Some((text, _, _)) = self.round_text(cx) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.said = Some(
            t!("Copied as a prompt. It's not sent, so its notes stay in the round.").into_owned(),
        );
        cx.notify();
    }

    /// Posts the review being written, with the promoted notes on their lines as it now has them; for Local Changes,
    /// sends it to the agent instead.
    fn post(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.subject.pull().is_none() {
            return self.send(window, cx);
        }
        let Some(pull) = self.subject.pull().cloned() else {
            return;
        };
        if self.posting {
            return;
        }
        let Some(Writing {
            summary,
            verdict,
            promoted,
        }) = self.writing(cx)
        else {
            return;
        };
        let ids: Vec<i64> = promoted.iter().map(|(note, _)| note.id).collect();
        let review = review(&summary, verdict, &promoted);
        let task = self.queue.read(cx).post_review(&pull, review, cx);
        self.posting = true;
        self.said = Some(t!("Posting your review…").into_owned());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let posted = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.posting = false;
                match posted {
                    Ok(url) => {
                        this.queue.read(cx).posted_notes(&ids, &url, cx);
                        this.said = Some(t!("Your review is on the forge.").into_owned());
                        this.cancel_note(window, cx);
                        this.read_notes(true, cx);
                    }
                    // The review stays open, to post again once whatever's wrong is put right.
                    Err(error) => {
                        this.said = Some(format!("{error:#}"));
                        this.said_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Deletes the current note, and moves to the next.
    pub fn delete_current(&mut self, cx: &mut Context<Self>) {
        if let Some(Mark::Note(shown)) = self.current_mark(cx) {
            self.delete(shown.root.id, cx);
            self.current = None;
        }
    }

    pub fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.set_mode(mode(split), cx));
    }

    /// Moves to the next change, or with `forward` false the one before.
    pub fn step_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            if forward {
                state.next_change(cx);
            } else {
                state.previous_change(cx);
            }
        });
    }

    /// Moves `by` files along, staying within them.
    pub fn step_file(&mut self, by: isize, cx: &mut Context<Self>) {
        let Showing::Files(files) = &self.showing else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let to = (self.file as isize + by).clamp(0, files.len() as isize - 1) as usize;
        self.show_file(to, cx);
    }

    fn show_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Showing::Files(files) = &self.showing else {
            return;
        };
        let Some(file) = files.get(index) else {
            return;
        };
        let path = file.path.clone();
        self.file = index;
        // Moving to a file in a folded folder unfolds it, so the list shows where you are.
        self.folded.remove(folder_of(&path));
        self.state
            .update(cx, |state, cx| state.scroll_to_file(&path, cx));
        cx.notify();
    }
}

impl ChangesView {
    /// The note being written, at the foot of the diff: what it's on, its ink, and the words.
    fn composer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let composing = self.composing.as_ref()?;
        let forge = self.subject.pull().is_some();
        let theme = cx.theme();
        let on = match &composing.target {
            Target::Lines(lines, path) if lines.start == 0 => {
                t!("On all of %{path}", path = path).into_owned()
            }
            Target::Lines(lines, path) if lines.start == lines.end => {
                t!("On %{path}, line %{line}", path = path, line = lines.start).into_owned()
            }
            Target::Lines(lines, path) => t!(
                "On %{path}, lines %{start}–%{end}",
                path = path,
                start = lines.start,
                end = lines.end
            )
            .into_owned(),
            Target::Reply(id) => t!("A reply to #%{id}", id = id).into_owned(),
            Target::Edit(id) => t!("Editing #%{id}", id = id).into_owned(),
            Target::Answer { .. } => {
                t!("Your answer, kept here and told to the agent").into_owned()
            }
            Target::Review if !forge => match self.promoted().len() {
                0 => t!("Feedback for the agent. Promote notes (p) to send them with it."),
                1 => t!("Feedback for the agent, with 1 promoted note"),
                count => t!(
                    "Feedback for the agent, with %{count} promoted notes",
                    count = count
                ),
            }
            .into_owned(),
            Target::Review => match self.promoted().len() {
                0 => t!("Your review on the forge. Promote notes (p) to add them as its comments."),
                1 => t!("Your review on the forge, with 1 promoted note as its comment"),
                count => t!(
                    "Your review on the forge, with %{count} promoted notes as its comments",
                    count = count
                ),
            }
            .into_owned(),
        };
        let reviewing = matches!(composing.target, Target::Review);
        let verdicts = VERDICTS.map(|choice| {
            let chosen = choice == composing.verdict;
            let color = match choice {
                Verdict::Approved => theme.success,
                Verdict::ChangesRequested => theme.danger,
                Verdict::Commented => theme.muted_foreground,
            };
            let fill = color;
            div()
                .id(("verdict", choice as usize))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(composing) = &mut this.composing {
                        composing.verdict = choice;
                        cx.notify();
                    }
                }))
                .child(
                    if chosen {
                        Tag::custom(fill, theme.background, fill)
                    } else {
                        Tag::custom(fill, fill, fill).outline()
                    }
                    .rounded_full()
                    .child(verdict_label(choice, forge)),
                )
        });
        let chosen = composing.ink;
        let chips = Ink::ALL.map(|choice| {
            let fill = ink(choice, theme);
            div()
                .id(("ink", choice as usize))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(composing) = &mut this.composing {
                        composing.ink = choice;
                        cx.notify();
                    }
                }))
                .child(
                    if choice == chosen {
                        Tag::custom(fill, theme.background, fill)
                    } else {
                        Tag::custom(fill, fill, fill).outline()
                    }
                    .rounded_full()
                    .child(t!(choice.label()).into_owned()),
                )
        });
        Some(
            v_flex()
                .key_context("Composer")
                .p_3()
                .gap_2()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(on),
                )
                // Its own row, which never splits, so a long sentence above can't push one choice onto a line alone.
                .child(
                    h_flex().gap_2().flex_none().text_sm().when_else(
                        reviewing,
                        |row| row.children(verdicts),
                        |row| row.children(chips),
                    ),
                )
                .child(Textarea::new(&composing.input))
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                // Wraps, leaving the button its room.
                                .min_w_0()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(
                                    if reviewing && !forge {
                                        t!("↩ or ⌘↩ sends it to the agent, which gets it from `redpen poll .` in the clone. ⌥I changes the verdict, ⎋ puts it away.")
                                    } else if reviewing {
                                        t!("↩ or ⌘↩ posts it on the forge as you, for everyone on the pull request to read. ⌥I changes the verdict, ⎋ puts it away.")
                                    } else {
                                        t!("↩ keeps it, ⇧↩ starts a new line, ⌥I changes the ink, ⎋ puts it away. Only you and your agent see it.")
                                    }
                                    .into_owned(),
                                ),
                        )
                        .child(
                            Button::new("cancel-compose")
                                .flex_none()
                                .ghost()
                                .small()
                                .label(t!("Cancel").into_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_note(window, cx)
                                })),
                        )
                        .when(reviewing && !forge, |footer| {
                            footer.child(
                                Button::new("copy-round")
                                    .flex_none()
                                    .small()
                                    .label(t!("Copy as Prompt").into_owned())
                                    .on_click(cx.listener(|this, _, _, cx| this.copy_round(cx))),
                            )
                        })
                        .when(!reviewing, |footer| {
                            footer.child(
                                Button::new("save-note")
                                    .flex_none()
                                    .primary()
                                    .small()
                                    .label(t!("Save Note").into_owned())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.keep(window, cx)
                                    })),
                            )
                        })
                        .when(reviewing, |footer| {
                            footer.child(
                                Button::new("post-review")
                                    .flex_none()
                                    .primary()
                                    .small()
                                    .disabled(self.posting)
                                    .label(
                                        if self.posting {
                                            t!("Posting…")
                                        } else if forge {
                                            t!("Post Review")
                                        } else {
                                            t!("Send to Agent")
                                        }
                                        .into_owned(),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.post_review(window, cx)
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

/// The verdicts a review can give, in the order ⌥I moves through them.
const VERDICTS: [Verdict; 3] = [
    Verdict::Commented,
    Verdict::Approved,
    Verdict::ChangesRequested,
];

/// A verdict as a review on a Forge says it, or with `forge` false, as a round to the agent does.
fn verdict_label(verdict: Verdict, forge: bool) -> String {
    match (verdict, forge) {
        (Verdict::Commented, _) => t!("Comment"),
        (Verdict::Approved, true) => t!("Approve"),
        (Verdict::ChangesRequested, true) => t!("Request Changes"),
        (Verdict::Approved, false) => t!("Looks Good"),
        (Verdict::ChangesRequested, false) => t!("Needs Changes"),
    }
    .into_owned()
}

fn side(side: Side) -> DiffSide {
    match side {
        Side::Old => DiffSide::Original,
        Side::New => DiffSide::Modified,
    }
}

/// Each ink's colour, from the theme: red for Findings, lighter for one to consider, pencil, and blue for the house.
fn ink(ink: Ink, theme: &Theme) -> Hsla {
    match ink {
        Ink::Wrong => theme.danger,
        Ink::Consider => theme.danger.opacity(0.75),
        Ink::Note => theme.muted_foreground,
        Ink::House => theme.info,
    }
}

/// A note set like an editor's mark in the margin, not a card: a wavy rule in its ink under the line it's about, the
/// words indented beneath, slanted as handwriting is unless Settings says not (`note_body`). The one the keys act on has the heavier rule.
fn margin_note(color: Hsla, current: bool, card: bool, cx: &App) -> Div {
    // In a card over the diff, which has an edge of its own, there's no ruling, indent or italic.
    if card {
        return v_flex().gap_1();
    }
    let wavy = crate::settings::current(cx).wavy_notes;
    v_flex()
        .mx_3()
        .mt_0p5()
        .mb_2()
        .pl_4()
        .gap_1()
        // Stretches back over the indent, so the squiggle runs the note's whole width.
        .child(
            rule(
                color.opacity(if current { 1.0 } else { 0.7 }),
                current,
                wavy,
            )
            .ml(rems(-1.)),
        )
}

/// Sets a note's words as Settings says: slanted or not, in which font, how big, and whether in `ink`. The note's
/// heading and buttons keep the app's. `slant` is false in a card, which is upright either way.
pub fn note_words(words: Div, ink: Hsla, slant: bool, cx: &App) -> Div {
    let settings = crate::settings::current(cx);
    let theme = cx.theme();
    let words = words
        .when(slant && settings.note_italic, |words| words.italic())
        .when(settings.note_in_ink, |words| words.text_color(ink));
    let words = match settings.note_font {
        NoteFont::App => words,
        NoteFont::Code => words.font_family(theme.mono_font_family.clone()),
        NoteFont::Serif => words.font_family(SERIF),
        NoteFont::Family(family) => words.font_family(SharedString::from(family)),
    };
    match settings.note_size {
        NoteSize::Smaller => words.text_sm(),
        NoteSize::Same => words,
        NoteSize::Larger => words.text_lg(),
    }
}

/// A note's words, set as Settings says. Upright in a card, which has an edge of its own.
fn note_body(words: TextView, ink: Hsla, card: bool, cx: &App) -> Div {
    note_words(div(), ink, !card, cx).child(words)
}

/// The tour's words, set as Settings says notes' are, and upright, as a card is. A step smaller than a note's, as the
/// card's been, with Smaller and Larger a step either way.
fn tour_words(cx: &App) -> Div {
    let words = note_words(div(), cx.theme().primary, false, cx);
    match crate::settings::current(cx).note_size {
        NoteSize::Smaller => words.text_xs(),
        NoteSize::Same => words.text_sm(),
        NoteSize::Larger => words.text_base(),
    }
}

/// The serif notes can be set in, which every Mac has.
pub const SERIF: &str = "Georgia";

/// Laid over a card floating above the diff, to take a scroll over it. GPUI hands a scroll to the diff's list under
/// the card, not to the card, so this takes it first, in the capture phase: it scrolls whichever of `areas` is under
/// the pointer, and stops it there so the diff stays put.
fn scroll_catcher(areas: Vec<ScrollHandle>) -> impl IntoElement {
    canvas(
        |bounds, _, _| bounds,
        move |_, bounds, window, _| {
            let areas = areas.clone();
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !bounds.contains(&event.position) {
                    return;
                }
                let delta = event.delta.pixel_delta(px(20.));
                if let Some(area) = areas
                    .iter()
                    .find(|area| area.bounds().contains(&event.position))
                {
                    let (offset, most) = (area.offset(), area.max_offset());
                    area.set_offset(point(offset.x, (offset.y + delta.y).clamp(-most.y, px(0.))));
                }
                cx.stop_propagation();
                window.refresh();
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// What the tour's card says at a stop.
struct StopCard {
    /// The tour's, which tells one from another.
    id: i64,
    /// Zero-based index of this stop.
    index: usize,
    number: usize,
    total: usize,
    tour: String,
    stop: tours::Stop,
    /// Whether its code has changed since, or it's in a file these changes don't have.
    gone: bool,
    /// Whether this stop's file is already marked Viewed.
    viewed: bool,
    /// Whether we're waiting for the agent to reply to a question asked at this stop.
    waiting: bool,
    /// What's been said at this stop, by you and the agent.
    thread: Vec<tours::Said>,
    /// The box to ask in, if there's an agent to ask.
    input: Option<Entity<TextareaState>>,
    /// Where the thread is scrolled to.
    scroll: ScrollHandle,
    /// Where what's said at the stop is scrolled to.
    body_scroll: ScrollHandle,
}

/// The tour's card at a stop: which, its title and lines, what to notice, any watch-out callout, and the buttons.
/// Pinned inline under the stop's lines by default, or floating over the diff when Settings › Cards is Floating.
fn stop_content(card: &StopCard, in_diff: bool, view: &WeakEntity<ChangesView>, cx: &App) -> Div {
    let theme = cx.theme();
    let (first, last) = (card.number == 1, card.number == card.total);
    let act = |go: fn(&mut ChangesView, &mut Context<ChangesView>)| {
        let view = view.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = view.update(cx, go);
        }
    };
    let button =
        |name: &'static str, label: String, detail: String, key: Option<&'static str>| Hinted {
            button: Button::new(name).outline().xsmall().label(label.clone()),
            id: ElementId::from(name),
            title: label,
            detail,
            key,
        };
    let stop_index = card.index;
    let stop_path = card.stop.path.clone();
    let viewed = card.viewed;
    let view_toggle = view.clone();
    let view_note_watch = view.clone();
    let view_note_footer = view.clone();
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .flex_none()
                        .px_1p5()
                        .py_0p5()
                        .rounded_md()
                        .bg(theme.primary.opacity(0.14))
                        .text_color(theme.primary)
                        .font_semibold()
                        .child(
                            t!(
                                "Stop %{n} of %{total}",
                                n = card.number,
                                total = card.total
                            )
                            .into_owned(),
                        ),
                )
                .when_some(card.stop.chapter.clone(), |row, chapter| {
                    row.child(
                        div()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(format!("· {chapter} ·")),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .font_family(theme.mono_font_family.clone())
                        .child(card.stop.at()),
                )
                .when(card.gone, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_color(theme.warning)
                            .child(t!("· code changed").into_owned()),
                    )
                })
                .child(
                    Button::new("tour-stop-viewed")
                        .ghost()
                        .xsmall()
                        .flex_none()
                        .selected(viewed)
                        .toggled(viewed)
                        .icon(if viewed {
                            IconName::SquareCheck
                        } else {
                            IconName::Square
                        })
                        .label(t!("Viewed").into_owned())
                        .on_click(move |_, _, cx| {
                            let _ = view_toggle.update(cx, |this, cx| {
                                this.toggle_viewed(Some(stop_path.clone()), cx);
                            });
                        }),
                ),
        )
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(theme.foreground)
                .child(card.stop.title.clone()),
        )
        .child(
            div()
                .id("tour-body")
                .relative()
                .when(!in_diff, |body| {
                    body.max_h(rems(12.))
                        .track_scroll(&card.body_scroll)
                        .overflow_y_scroll()
                        .vertical_scrollbar(&card.body_scroll)
                })
                .child(
                    tour_words(cx).child(
                        TextView::markdown(
                            SharedString::from(format!("tour {} stop {}", card.id, card.number)),
                            card.stop.body.clone(),
                        )
                        .selectable(true),
                    ),
                ),
        )
        .when_some(card.stop.watch_out.clone(), |column, watch_out| {
            column.child(
                v_flex()
                    .id("tour-watch-out")
                    .px_3()
                    .py_2p5()
                    .gap_1p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.warning.opacity(0.35))
                    .bg(theme.warning.opacity(0.08))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .xsmall()
                                    .flex_none()
                                    .text_color(theme.warning),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(theme.warning)
                                    .child(t!("Look out for").into_owned()),
                            )
                            .child(
                                Button::new("tour-watch-note")
                                    .outline()
                                    .xsmall()
                                    .flex_none()
                                    .icon(IconName::FilePen)
                                    .label(t!("Add Note").into_owned())
                                    .on_click(move |_, window, cx| {
                                        let _ = view_note_watch.update(cx, |this, cx| {
                                            this.note_on_stop(
                                                stop_index,
                                                Ink::Consider,
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            ),
                    )
                    .child(
                        tour_words(cx).child(
                            TextView::markdown(
                                SharedString::from(format!(
                                    "tour {} stop {} watch",
                                    card.id, card.number
                                )),
                                watch_out,
                            )
                            .selectable(true),
                        ),
                    ),
            )
        })
        .when(!card.thread.is_empty() || card.waiting, |column| {
            column.child(
                // A scrollbar, so a long answer is seen to go on rather than looking cut off.
                v_flex()
                    .id("tour-thread")
                    .relative()
                    .gap_2()
                    .when(!in_diff, |thread| {
                        thread
                            .pr_3()
                            .max_h(rems(16.))
                            .track_scroll(&card.scroll)
                            .overflow_y_scroll()
                            .vertical_scrollbar(&card.scroll)
                    })
                    .children(card.thread.iter().map(|said| {
                        v_flex()
                            .pl_3()
                            .border_l_2()
                            .border_color(if said.by == "you" {
                                theme.border
                            } else {
                                theme.primary
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(said.by.clone()),
                            )
                            .child(tour_words(cx).child(
                                TextView::markdown(
                                    SharedString::from(format!("tour said {}", said.id)),
                                    said.body.clone(),
                                )
                                .selectable(true),
                            ))
                    }))
                    .when(card.waiting, |thread| {
                        thread.child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .pl_3()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(Spinner::new().xsmall())
                                .child(t!("Waiting for answer…").into_owned()),
                        )
                    }),
            )
        })
        .when_some(card.input.clone(), |column, input| {
            column.child(Textarea::new(&input))
        })
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    button(
                        "tour-back",
                        t!("Back").into_owned(),
                        t!("Goes back to the stop before.").into_owned(),
                        Some("shift-t"),
                    )
                    .disabled(first)
                    .on_click(act(ChangesView::tour_back)),
                )
                .child(
                    button(
                        "tour-next",
                        if last { t!("Finish") } else { t!("Next") }.into_owned(),
                        if last {
                            t!("Finishes the tour and returns to the summary.")
                        } else {
                            t!("Scrolls to the next stop.")
                        }
                        .into_owned(),
                        Some("t"),
                    )
                    .on_click(act(ChangesView::tour_next)),
                )
                .when_some(card.input.clone(), |row, input| {
                    row.child(
                        button(
                            "tour-ask",
                            t!("Ask").into_owned(),
                            t!("Sends a question about this stop quietly to the agent; its answer appears under this stop.")
                                .into_owned(),
                            None,
                        )
                        .disabled(input.read(cx).value().trim().is_empty())
                        .on_click({
                            let view = view.clone();
                            move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| this.ask_on_stop(window, cx));
                            }
                        }),
                    )
                })
                .when(card.stop.watch_out.is_none(), |row| {
                    row.child(
                        Hinted {
                            button: Button::new("tour-stop-note")
                                .ghost()
                                .xsmall()
                                .icon(IconName::FilePen)
                                .label(t!("Note").into_owned()),
                            id: ElementId::from("tour-stop-note-hint"),
                            title: t!("Add Note").into_owned(),
                            detail: t!("Starts a review note on this stop's lines.").into_owned(),
                            key: Some("n"),
                        }
                        .on_click(move |_, window, cx| {
                            let _ = view_note_footer.update(cx, |this, cx| {
                                this.note_on_stop(stop_index, Ink::Consider, window, cx);
                            });
                        }),
                    )
                })
                .child(div().flex_1())
                .when(!last, |row| {
                    row.child(
                        button(
                            "tour-close",
                            t!("Hide").into_owned(),
                            t!("Hides the stop card while keeping the tour in the sidebar.")
                                .into_owned(),
                            Some("escape"),
                        )
                        .on_click(act(ChangesView::tour_hide)),
                    )
                }),
        )
}

/// The tour's card under its stop's lines: inline recessed surface with a crisp boundary and no floating shadow.
fn pinned_stop(card: &StopCard, view: &WeakEntity<ChangesView>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    stop_content(card, true, view, cx)
        .mx_3()
        .my_2()
        .p_4()
        .rounded_xl()
        .border_1()
        .border_color(theme.primary.opacity(0.55))
        .bg(typecase::shell::recessed_colour(theme))
        .text_color(theme.foreground)
        .into_any_element()
}

/// A button that shows a small panel when it's hovered: its title, a sentence on what it does, and its key.
#[derive(IntoElement)]
pub(crate) struct Hinted {
    pub button: Button,
    pub id: ElementId,
    pub title: String,
    pub detail: String,
    pub key: Option<&'static str>,
}

impl Hinted {
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.button = self.button.disabled(disabled);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.button = self.button.on_click(handler);
        self
    }
}

impl RenderOnce for Hinted {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Hinted {
            button,
            id,
            title,
            detail,
            key,
        } = self;
        div()
            .id(id)
            .tooltip(move |window, cx| {
                let (title, detail) = (title.clone(), detail.clone());
                Tooltip::element(move |_, cx| {
                    v_flex()
                        .max_w(rems(17.))
                        .py_1()
                        .gap_0p5()
                        .not_italic()
                        .child(div().font_semibold().child(title.clone()))
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(detail.clone()),
                        )
                })
                .key_binding(key.and_then(|key| Keystroke::parse(key).ok()).map(Kbd::new))
                .build(window, cx)
            })
            .child(button)
    }
}

/// The rule above a note: the squiggle, or a straight line as thick as the squiggle's stroke.
pub fn rule(color: Hsla, heavy: bool, wavy: bool) -> Div {
    if wavy {
        squiggle(color, heavy)
    } else {
        div().h(px(6.)).child(
            div()
                .mt(px(2.5))
                .h(px(if heavy { 1.5 } else { 1.0 }))
                .bg(color),
        )
    }
}

/// A hand-drawn-looking underline: a gentle sine wave, a few pixels tall, across whatever width it's given.
fn squiggle(color: Hsla, heavy: bool) -> Div {
    div().h(px(6.)).child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let (step, amplitude) = (px(3.), px(1.5));
                let mid = bounds.center().y;
                let mut path = PathBuilder::stroke(px(if heavy { 1.5 } else { 1.0 }));
                let mut x = bounds.left();
                let mut up = true;
                path.move_to(point(x, mid));
                while x < bounds.right() {
                    let to = x + step * 2.;
                    let bend = if up { -amplitude } else { amplitude };
                    path.curve_to(point(to, mid), point(x + step, mid + bend * 2.));
                    x = to;
                    up = !up;
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            },
        )
        .size_full(),
    )
}

/// A note and its replies, beneath its lines: who wrote it in its ink, what it says, and what can be done with it.
/// With `forge` false, for Local Changes, nothing that goes to a Forge is offered.
fn thread(
    shown: &Shown,
    current: bool,
    card: bool,
    forge: bool,
    view: WeakEntity<ChangesView>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let root = &shown.root;
    let color = ink(root.ink, theme);
    let id = root.id;
    let resolved = root.resolved.is_some();
    // Outlined, so they read as buttons, and upright, which the note's italic would otherwise reach; on hover, a panel
    // saying what each does and its key.
    let button =
        |name: &'static str, label: String, (detail, key): (String, Option<&'static str>)| Hinted {
            button: Button::new((name, id as usize))
                .outline()
                .xsmall()
                .not_italic()
                .label(label.clone()),
            id: ElementId::from((name, id as usize)),
            title: label,
            detail,
            key,
        };
    let (reply, resolve, delete, edit, validate) = (
        view.clone(),
        view.clone(),
        view.clone(),
        view.clone(),
        view.clone(),
    );
    let promote = view;
    let editing = editable(root);
    let promotable = root.ink != Ink::House && root.posted.is_none();
    let promoted = root.promoted;
    let posted = root.posted.clone();
    let promoting = root.clone();
    let answering = root.answers.is_some();
    // A House note written here is a draft until it's proposed as a file, which only people do.
    let draft = root.ink == Ink::House && root.posted.is_none() && root.reply_to.is_none();
    let proposable = forge && draft;
    let (proposing, propose) = (root.clone(), promote.clone());
    // The one the keys act on is ruled twice as heavily.
    margin_note(color, current, card, cx)
        .when(resolved, |thread| thread.opacity(0.6))
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .font_semibold()
                        .text_color(color)
                        .child(t!(root.ink.label()).into_owned()),
                )
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(root.by.clone()),
                )
                .when(shown.gone, |head| {
                    head.child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(t!("· its code has changed since").into_owned()),
                    )
                })
                .when(root.edited, |head| {
                    head.child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(t!("· edited").into_owned()),
                    )
                })
                .when(resolved, |head| {
                    head.child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(t!("· resolved").into_owned()),
                    )
                })
                .when(answering && posted.is_none(), |head| {
                    head.child(div().text_color(theme.muted_foreground).child(
                        t!("· draft answer, not posted").into_owned(),
                    ))
                })
                .when(draft, |head| {
                    head.child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(t!("· draft, only you see it").into_owned()),
                    )
                })
                .when(promoted, |head| {
                    head.child(
                        div().text_color(theme.primary).child(
                            if forge {
                                t!("· in your review")
                            } else {
                                t!("· in your next round")
                            }
                            .into_owned(),
                        ),
                    )
                })
                .when(!forge && posted.is_some(), |head| {
                    head.child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(t!("· sent to the agent").into_owned()),
                    )
                })
                .child(div().flex_1())
                .when(proposable, |head| {
                    head.child(button(
                        "note-propose",
                        t!("Propose").into_owned(),
                        (
                            t!("Open a pull request adding this as a file in docs/house-notes").into_owned(),
                            None,
                        ),
                    )
                    .on_click(
                        move |_, window, cx| {
                            let _ =
                                propose.update(cx, |this, cx| this.propose(&proposing, window, cx));
                        },
                    ))
                })
                .when_some(posted.filter(|_| forge), |head, url| {
                    head.child(
                        button(
                            "note-posted",
                            t!("On the Forge").into_owned(),
                            (t!("Open it on the forge").into_owned(), None),
                        )
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                })
                .when(promotable, |head| {
                    head.child(
                        button(
                            "note-promote",
                            if answering {
                                t!("Post Reply")
                            } else if promoted && forge {
                                t!("Keep Private")
                            } else if promoted {
                                t!("Take Out of Round")
                            } else {
                                t!("Promote")
                            }
                            .into_owned(),
                            (
                                if answering {
                                    t!("Posts this answer in the comment's thread on the forge now, as you.")
                                } else if promoted && forge {
                                    t!("Takes it out of your review. It stays here, private.")
                                } else if promoted {
                                    t!("Takes it out of the next round.")
                                } else if forge {
                                    t!("Puts it in your review, which ⌘↩ posts on the forge.")
                                } else {
                                    t!("Puts it in the next round, which ⌘↩ sends to the agent.")
                                }
                                .into_owned(),
                                Some("p"),
                            ),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = promote.update(cx, |this, cx| this.promote(&promoting, cx));
                        }),
                    )
                })
                .when(editing, |head| {
                    head.child(
                        button(
                            "note-edit",
                            t!("Edit").into_owned(),
                            (
                                t!("Changes its words or ink, keeping who wrote it, so you can promote an agent's note as you'd put it.").into_owned(),
                                Some("shift-e"),
                            ),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = edit
                                .update(cx, |this, cx| this.compose(Target::Edit(id), window, cx));
                        }),
                    )
                })
                .child(button(
                    "note-reply",
                    t!("Reply").into_owned(),
                    (
                        t!("Answers this note, in its thread.").into_owned(),
                        Some("r"),
                    ),
                )
                .on_click(
                    move |_, window, cx| {
                        let _ = reply
                            .update(cx, |this, cx| this.compose(Target::Reply(id), window, cx));
                    },
                ))
                .when(forge, |head| {
                    head.child(
                        button(
                            "note-validate",
                            t!("Validate").into_owned(),
                            (
                                t!("Asks an agent you choose whether this note is right. Its verdict goes under it.")
                                    .into_owned(),
                                Some("shift-v"),
                            ),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = validate.update(cx, |this, cx| {
                                this.validate_mark(note_id(id), window, cx)
                            });
                        }),
                    )
                })
                .child(
                    button(
                        "note-resolve",
                        if resolved {
                            t!("Open Again")
                        } else {
                            t!("Resolve")
                        }
                        .into_owned(),
                        (
                            if resolved {
                                t!("Opens this note again.")
                            } else {
                                t!("Marks this note dealt with, and fades it.")
                            }
                            .into_owned(),
                            Some("e"),
                        ),
                    )
                    .on_click(move |_, _, cx| {
                        let _ = resolve.update(cx, |this, cx| this.resolve(id, !resolved, cx));
                    }),
                )
                .child(button(
                    "note-delete",
                    t!("Delete").into_owned(),
                    (t!("Deletes this note and its replies for good.").into_owned(), None),
                )
                .on_click(
                    move |_, window, cx| {
                        let delete = delete.clone();
                        crate::confirm::confirm(
                            t!("Delete this note?").into_owned(),
                            t!("It and its replies are deleted for good.").into_owned(),
                            t!("Delete").into_owned(),
                            true,
                            window,
                            cx,
                            move |_, cx| {
                                let _ = delete.update(cx, |this, cx| this.delete(id, cx));
                            },
                        );
                    },
                )),
        )
        .child(
            note_body(TextView::markdown(
                SharedString::from(format!("note {id}")),
                redpen_core::notes::shown(root),
            )
            .selectable(true), color, card, cx),
        )
        .children(shown.replies.iter().map(|reply| {
            v_flex()
                .mt_1()
                .pl_3()
                .border_l_1()
                .border_color(theme.border)
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(reply.by.clone()),
                )
                .child(
                    note_body(TextView::markdown(
                        SharedString::from(format!("note {}", reply.id)),
                        reply.body.clone(),
                    )
                    .selectable(true), color, card, cx),
                )
        }))
        .into_any_element()
}

/// Whether `note`'s words can still be changed: not once they've gone to the Forge or to the agent in a round.
fn editable(note: &Note) -> bool {
    note.posted.is_none()
}

/// A House note from its file in the repository: blue, read-only, saying which file, since it's changed by changing
/// that.
fn house_thread(note: &HouseNote, current: bool, card: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let color = theme.info;
    margin_note(color, current, card, cx)
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .font_semibold()
                        .text_color(color)
                        .child(t!("House note").into_owned()),
                )
                .when(!note.by.is_empty(), |head| {
                    head.child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(note.by.clone()),
                    )
                })
                .child(div().flex_1())
                .child(
                    div()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.muted_foreground)
                        .child(note.file.clone()),
                ),
        )
        .child(note_body(
            TextView::markdown(
                SharedString::from(format!("house {}", note.file)),
                note.body.clone(),
            )
            .selectable(true),
            color,
            card,
            cx,
        ))
        .into_any_element()
}

/// The id a note's shown under, which also keys the current one.
fn note_id(id: i64) -> ElementId {
    ElementId::from(SharedString::from(format!("note-{id}")))
}

/// Review comments from the Forge under their line: grey, since they're the Forge's and not yours to resolve, with
/// Answer to talk them over with the agent.
fn forge_thread(
    id: ElementId,
    said: &Commented,
    current: bool,
    card: bool,
    marks: Rc<HashMap<ElementId, Mark>>,
    view: WeakEntity<ChangesView>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let color = theme.muted_foreground;
    let key = SharedString::from(format!("{id}"));
    margin_note(color, current, card, cx)
        .children(said.comments.iter().enumerate().map(|(index, comment)| {
            let validate = (index == 0).then(|| {
                let (view, id) = (view.clone(), id.clone());
                Hinted {
                    button: Button::new(SharedString::from(format!("validate {key}")))
                        .outline()
                        .xsmall()
                        .not_italic()
                        .label(t!("Validate").into_owned())
                        .on_click(move |_, window, cx| {
                            let id = id.clone();
                            let _ = view.update(cx, |this, cx| this.validate_mark(id, window, cx));
                        }),
                    id: ElementId::from(SharedString::from(format!("validate-hint {key}"))),
                    title: t!("Validate").into_owned(),
                    detail: t!(
                        "Asks an agent you choose whether this comment is right. Its verdict is a note of yours, \
                         posted only if you promote it."
                    )
                    .into_owned(),
                    key: Some("shift-v"),
                }
            });
            let answer = (index == 0).then(|| {
                let (view, marks, id) = (view.clone(), marks.clone(), id.clone());
                Hinted {
                    button: Button::new(SharedString::from(format!("answer {key}")))
                        .outline()
                        .xsmall()
                        .not_italic()
                        .label(t!("Answer").into_owned())
                        .on_click(move |_, window, cx| {
                            if let Some(Mark::Comments(said)) = marks.get(&id) {
                                let _ = view.update(cx, |this, cx| this.answer(said, window, cx));
                            }
                        }),
                    id: ElementId::from(SharedString::from(format!("answer-hint {key}"))),
                    title: t!("Answer").into_owned(),
                    detail: t!("Starts your answer to this comment, which you post on the forge.")
                        .into_owned(),
                    key: None,
                }
            });
            v_flex()
                .when(index > 0, |reply| {
                    reply.mt_1().pl_3().border_l_1().border_color(theme.border)
                })
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .when(index == 0, |head| {
                            head.child(
                                div()
                                    .font_semibold()
                                    .text_color(color)
                                    .child(t!("Review comment").into_owned()),
                            )
                        })
                        .child(div().text_color(color).child(comment.author.clone()))
                        .when(index == 0 && said.gone, |head| {
                            head.child(
                                div()
                                    .text_color(color)
                                    .child(t!("· its code has changed since").into_owned()),
                            )
                        })
                        .child(div().flex_1())
                        .children(validate)
                        .children(answer),
                )
                .child(note_body(
                    TextView::markdown(
                        SharedString::from(format!("{key} {index}")),
                        comment.body.clone(),
                    )
                    .selectable(true),
                    color,
                    card,
                    cx,
                ))
        }))
        .into_any_element()
}

/// About how tall, in points, and how wide, in rems, the tour's card and a note's card are, to find room for them.
const STOP_TALL: f32 = 380.;
const STOP_WIDE: f32 = 27.;
const MARK_TALL: f32 = 300.;
const MARK_WIDE: f32 = 36.;

/// The changed files' list's own width, and how narrow and wide dragging it goes, in rems. Narrow by default, as the
/// changes share the window with the queue and the Agent panel, and the diff needs the room more.
const FILES_WIDTH: f32 = 13.;
const FILES_NARROWEST: f32 = 10.;
const FILES_WIDEST: f32 = 40.;
/// Comfortable minimum width in rems when the left rail is in Tour mode so the briefing and stop titles read cleanly.
const TOUR_RAIL_WIDTH: f32 = 19.5;

/// What dragging the file list's edge carries, drawn as nothing.
#[derive(Clone)]
struct ResizeFiles;

impl Render for ResizeFiles {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The folder `path` is in, empty for the top of the repository.
fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The changed files under their folders, in the diff's order: each run of files in one folder, by index, after the
/// folder's path. The diff is in path order, so a folder's files come together, after those of its subfolders.
fn grouped<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<(String, Vec<usize>)> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (index, path) in paths.into_iter().enumerate() {
        let folder = folder_of(path);
        match groups.last_mut() {
            Some((last, files)) if last == folder => files.push(index),
            _ => groups.push((folder.to_string(), vec![index])),
        }
    }
    groups
}

/// The largest file read whole to show around its changes; past it, the patch's own lines are enough.
const WHOLE_FILE_MOST: u64 = 2_000_000;

/// A changed file as it is at the head, from `folder`, a clone or a Repository Copy. Only paths inside it, which a
/// diff can name otherwise.
fn read_head_file(folder: &Path, path: &str) -> Option<String> {
    let path = Path::new(path);
    if !path
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let path = folder.join(path);
    if std::fs::metadata(&path).ok()?.len() > WHOLE_FILE_MOST {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn mode(split: bool) -> DiffMode {
    if split {
        DiffMode::Split
    } else {
        DiffMode::Unified
    }
}

impl Render for ChangesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.rem = window.rem_size();
        self.ensure_tour_input(window, cx);
        // What's read from the clone beside the diff is read again once the diff it was read for is replaced.
        self.keep_fresh(cx);
        if self.conflicts.as_ref().is_some_and(|mode| mode.file_view) {
            self.ensure_merge_layout(cx);
        }
        // What was said goes by in a Toast, not a line that stays in the heading.
        if self.said != self.toasted {
            if let Some(said) = self.said.clone() {
                let error = self.said_error;
                window.defer(cx, move |window, cx| {
                    let toast = if error {
                        typecase::Toast::error(said)
                    } else {
                        typecase::Toast::new(said)
                    };
                    toast.key("changes-said").show(window, cx);
                });
            }
            self.toasted = self.said.clone();
            self.said_error = false;
        }
        let (annotations, decorations, shown, elsewhere) = self.marks(cx);
        let shown = Rc::new(shown);
        let current = self.current.clone();
        let view = cx.entity().downgrade();
        let adding = view.clone();
        let composer = self.composer(cx);
        let tour_card = self.tour_card(cx);
        let mark_card = self.mark_card(&shown, cx);
        let stop_card = self.stop_card().map(Rc::new);
        // Numbered gutter badges on every resolved stop of the tour (clickable to jump straight there).
        let mut tour_markers: HashMap<ElementId, (usize, bool, bool)> = HashMap::new();
        let mut markers: Vec<DiffGutterMarker> = Vec::new();
        if self.layers.tour
            && let (Some(view), Some(diff), Showing::Files(files)) =
                (&self.tour, &self.diff, &self.showing)
            && (view.shown || self.rail == RailTab::Tour)
        {
            for (index, stop) in view.tour.stops.iter().enumerate() {
                if !files.iter().any(|file| file.path.as_ref() == stop.path) {
                    continue;
                }
                let Some(lines) = tours::place(stop, diff) else {
                    continue;
                };
                let id = ElementId::from(SharedString::from(format!("tour-marker-{index}")));
                let active = view.shown && view.at == Some(index);
                tour_markers.insert(id.clone(), (index, active, stop.watch_out.is_some()));
                markers.push(
                    DiffGutterMarker::new(
                        id,
                        DiffLinePosition::new(
                            stop.path.clone(),
                            side(lines.side),
                            lines.start as usize,
                        ),
                    )
                    .with_label(
                        t!(
                            "Tour stop %{n}: %{title}",
                            n = index + 1,
                            title = stop.title.clone()
                        )
                        .into_owned(),
                    ),
                );
            }
        }
        // Floating, each note or comment on lines is a marker on the first of them, which opens it.
        markers.extend(shown.iter().filter_map(|(id, mark)| {
            let lines = mark.lines()?;
            if self.mark_dropped(id, mark.path(), lines, cx) {
                return None;
            }
            Some(DiffGutterMarker::new(
                id.clone(),
                DiffLinePosition::new(
                    mark.path().to_string(),
                    side(lines.side),
                    lines.start as usize,
                ),
            ))
        }));
        let tour_markers = Rc::new(tour_markers);
        let marked = shown.clone();
        let (marker_view, marker_current) = (view.clone(), current.clone());
        let tour_button = self.tour_button_element(cx);
        let split = self.state.read(cx).mode() == DiffMode::Split;
        let show_menu = self.show_menu(split, crate::restore::whitespace_hidden(cx), cx);
        let ask_menu = self.subject.pull().is_some().then(|| self.ask_menu(cx));
        let forge = self.subject.pull().is_some();
        // The Agent panel beside the changes, and back to the lists, as their keys do.
        let run = |name: &'static str| {
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.dispatch_action(Box::new(crate::shortcuts::RunAction { name }), cx);
            }
        };
        let agent_button = Hinted {
            // Selected while the panel shows, as Description is while it's open.
            button: Button::new("agent")
                .small()
                .selected(self.agent_shown)
                .toggled(self.agent_shown)
                .label(t!("Agent").into_owned()),
            id: ElementId::from("agent-hint"),
            title: t!("Agent").into_owned(),
            detail: t!("Shows or hides the Agent panel beside the changes.").into_owned(),
            key: Some("cmd-shift-a"),
        }
        .on_click(run("agent.toggle"));
        // Local Changes have nothing to switch to over them, so they close here; a pull request's changes switch to
        // its description or checks over the column.
        let close_button = (!forge).then(|| {
            Hinted {
                button: Button::new("close-changes")
                    .small()
                    .ghost()
                    .icon(gpui_kit::component::IconName::Close)
                    .accessibility_label(t!("Close").into_owned()),
                id: ElementId::from("close-changes-hint"),
                title: t!("Close").into_owned(),
                detail: t!("Closes the local changes.").into_owned(),
                key: Some("escape"),
            }
            .on_click(run("queue.changes"))
        });
        if self.conflicts.is_some() {
            let ready_to_push = self
                .conflicts
                .as_ref()
                .is_some_and(|mode| mode.ready_to_push.is_some());
            let files_hidden = ready_to_push || crate::restore::files_hidden(cx);
            let files_width = crate::restore::files_width(cx).unwrap_or(FILES_WIDTH);
            let file_view =
                !ready_to_push && self.conflicts.as_ref().is_some_and(|mode| mode.file_view);
            let heading = self.render_conflict_heading(agent_button, close_button, cx);
            let sidebar = (!files_hidden).then(|| self.render_conflict_files(cx));
            let theme = cx.theme();
            let merge_view = file_view.then(|| self.render_merge_view(cx)).flatten();
            let main_surface = if let Some(merge_view) = merge_view {
                // A file with conflicts in its text is laid out whole in three panes; others keep the diff.
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .track_focus(&self.state.focus_handle(cx))
                    .children(self.render_conflict_banner(cx))
                    .child(div().flex_1().min_h_0().child(merge_view))
                    .children(
                        self.floating_agent
                            .clone()
                            .map(|agent| typecase::shell::floating().child(agent)),
                    )
                    .into_any_element()
            } else if file_view {
                let banner = self.render_conflict_banner(cx);
                let hunk_body = self.conflict_hunk_body_renderer(cx);
                let focused_conflict = self
                    .conflicts
                    .as_ref()
                    .and_then(|mode| mode.focused_hunk.clone())
                    .map(|(path, ix)| (SharedString::from(path), ix));
                let edit_view = view.clone();
                let ask_view = view.clone();
                let diff_view = Diff::new(&self.state)
                    .soft_wrap(true)
                    .focused_conflict(focused_conflict)
                    .on_edit_conflict(move |path, ix, window, cx| {
                        let _ = edit_view.update(cx, |this, cx| {
                            this.conflict_start_edit(Some((path.to_string(), ix)), None, window, cx)
                        });
                    })
                    .on_ask_conflict(move |path, ix, window, cx| {
                        let _ = ask_view.update(cx, |this, cx| {
                            if let Some(prompt) =
                                this.conflict_ask_hunk_prompt(Some((path.to_string(), ix)))
                            {
                                cx.emit(Replied {
                                    pull: this.conflict_topic(),
                                    message: prompt,
                                    show_panel: true,
                                });
                                let _ = window;
                            }
                        });
                    })
                    .render_conflict_body(hunk_body)
                    .size_full();
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(banner)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .child(diff_view)
                            .children(
                                self.floating_agent
                                    .clone()
                                    .map(|agent| typecase::shell::floating().child(agent)),
                            ),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .track_focus(&self.state.focus_handle(cx))
                    .child(self.render_conflict_focused(window, cx))
                    .children(
                        self.floating_agent
                            .clone()
                            .map(|agent| typecase::shell::floating().child(agent)),
                    )
                    .into_any_element()
            };
            let body = h_flex()
                .flex_1()
                .min_h_0()
                .on_drag_move(
                    cx.listener(|this, event: &DragMoveEvent<ResizeFiles>, _, cx| {
                        let from = f32::from(event.bounds.left());
                        let rems = (f32::from(event.event.position.x) - from) / f32::from(this.rem);
                        crate::restore::set_files_width(
                            Some(rems.clamp(FILES_NARROWEST, FILES_WIDEST)),
                            cx,
                        );
                        cx.notify();
                    }),
                )
                .when_some(sidebar, |row, sidebar| {
                    row.child(
                        div()
                            .relative()
                            .h_full()
                            .flex_none()
                            .w(rems(files_width))
                            .child(sidebar)
                            .child(
                                resize_handle::<ResizeFiles, ResizeFiles>(
                                    "conflict-files-edge",
                                    Axis::Horizontal,
                                )
                                .inside(HandleEdge::Trailing)
                                .on_drag(ResizeFiles, |drag, _, _, cx| cx.new(|_| drag.clone()))
                                .on_click(
                                    |event: &ClickEvent, _, cx| {
                                        if event.click_count() == 2 {
                                            crate::restore::set_files_width(None, cx);
                                            cx.refresh_windows();
                                        }
                                    },
                                ),
                            ),
                    )
                })
                .child(main_surface);
            return v_flex()
                .id("changes")
                .key_context("Changes Conflicts")
                .debug_selector(|| "changes-conflicts".into())
                .size_full()
                .bg(theme.background)
                .overflow_hidden()
                .child(heading)
                .child(body);
        }
        // A pull request's Repository Copy may have been made since, to read the whole files from.
        self.widen(cx);
        let base_compare = self.render_log(cx).or_else(|| self.render_base_compare(cx));
        let annotation_lane = self.annotation_lane();
        let comparing = base_compare.is_some();
        // Over each file in the diff: whether it's Viewed, its path to copy, and how the diff is shown.
        let viewed_paths: Rc<HashSet<String>> = Rc::new(
            self.fingerprints
                .keys()
                .filter(|path| self.is_viewed(path))
                .cloned()
                .collect(),
        );
        let header_view = view.clone();
        let file_controls = move |file: &DiffFile, _: &mut Window, cx: &mut App| {
            let path = file.path().to_string();
            let viewed = viewed_paths.contains(&path);
            let (view, copying) = (header_view.clone(), header_view.clone());
            let (marking, copied) = (path.clone(), path.clone());
            let control = |id: &'static str, icon: IconName, tip: String| {
                Button::new(SharedString::from(format!("{id}-{path}")))
                    .ghost()
                    .xsmall()
                    .icon(icon)
                    .accessibility_label(tip.clone())
                    .tooltip(tip)
            };
            h_flex()
                .gap_0p5()
                .ml_2()
                .child(
                    Button::new(SharedString::from(format!("viewed-{path}")))
                        .ghost()
                        .xsmall()
                        .icon(if viewed {
                            IconName::SquareCheck
                        } else {
                            IconName::Square
                        })
                        .label(t!("Viewed").into_owned())
                        .selected(viewed)
                        .text_color(if viewed {
                            cx.theme().success
                        } else {
                            cx.theme().muted_foreground
                        })
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.toggle_viewed(Some(marking.clone()), cx)
                            });
                        }),
                )
                .child(
                    control(
                        "copy-path",
                        IconName::Copy,
                        t!("Copy the File's Path").into_owned(),
                    )
                    .on_click(move |_, _, cx| {
                        let _ =
                            copying.update(cx, |this, cx| this.copy_path(Some(copied.clone()), cx));
                    }),
                )
        };
        let files_hidden = crate::restore::files_hidden(cx);
        let files_width = crate::restore::files_width(cx).unwrap_or(FILES_WIDTH);
        let files_toggle_label = if files_hidden {
            t!("Show Changed Files")
        } else {
            t!("Hide Changed Files")
        }
        .into_owned();
        let files_toggle = Hinted {
            button: Button::new("toggle-changed-files")
                .ghost()
                .small()
                .icon(if files_hidden {
                    IconName::PanelLeftOpen
                } else {
                    IconName::PanelLeft
                })
                .accessibility_label(files_toggle_label.clone()),
            id: ElementId::from("toggle-changed-files-hint"),
            title: files_toggle_label,
            detail: t!("Shows or hides the changed files sidebar.").into_owned(),
            key: Some("f"),
        }
        .on_click(run("changes.files"));
        let theme = cx.theme();
        let hairline = typecase::shell::hairline(theme);
        let heading = v_flex()
            .px_4()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(hairline)
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(files_toggle)
                    .child(
                        // One line, so the heading keeps its height in a narrow column; the title bar names it too.
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_semibold()
                            .child(self.subject.title()),
                    )
                    .child(show_menu)
                    .children(ask_menu)
                    .children(tour_button)
                    .when(
                        self.subject.pull().is_some_and(|pull| pull.conflicts),
                        |row| {
                            row.child(
                                Button::new("changes-resolve-conflicts")
                                    .small()
                                    .outline()
                                    .icon(IconName::GitMerge)
                                    .label(t!("Resolve Conflicts…").into_owned())
                                    .on_click(run("pull.resolve-conflicts")),
                            )
                        },
                    )
                    .child(
                        div().pl_0p5().tour_target("review").child(
                            Button::new("review")
                                .small()
                                // Filled only while there's no composer: with one open, Post Review is the commit.
                                .when_else(
                                    self.composing.is_some(),
                                    |button| button.outline(),
                                    |button| button.primary(),
                                )
                                .label(match (forge, self.promoted().len()) {
                                    (true, 0) => t!("Review…").into_owned(),
                                    (true, count) => {
                                        t!("Review (%{count})…", count = count).into_owned()
                                    }
                                    (false, 0) => t!("Send to Agent…").into_owned(),
                                    (false, count) => {
                                        t!("Send to Agent (%{count})…", count = count).into_owned()
                                    }
                                })
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.review(window, cx)),
                                ),
                        ),
                    )
                    .children(close_button),
            )
            .when(elsewhere > 0, |heading| {
                heading.child(
                    div().text_sm().text_color(theme.muted_foreground).child(
                        t!(
                            "%{count} notes are on files this diff no longer shows.",
                            count = elsewhere
                        )
                        .into_owned(),
                    ),
                )
            });
        let body = match &self.showing {
            Showing::Loading => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.muted_foreground)
                .child(t!("Asking for the changes…").into_owned())
                .into_any_element(),
            Showing::Failed(why) => div()
                .flex_1()
                .p_4()
                .child(
                    gpui_kit::component::alert::Alert::error("changes-failed", why.clone())
                        .title(t!("The changes couldn't be shown").into_owned()),
                )
                .into_any_element(),
            Showing::Files(files) if files.is_empty() => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.muted_foreground)
                .child(t!("It changes nothing.").into_owned())
                .into_any_element(),
            Showing::Files(files) => {
                let rail_tabs = self.render_rail_tabs(cx);
                let tour_rail = (self.rail == RailTab::Tour
                    && (self.tour.is_some() || self.tour_loading))
                    .then(|| self.render_tour_rail(files, cx));
                let tour_diagram = self.tour_diagram_strip(cx);
                let theme = cx.theme();
                let (added, taken) = files
                    .iter()
                    .fold((0, 0), |(a, t), file| (a + file.added, t + file.taken));
                let viewed_count = files
                    .iter()
                    .filter(|file| self.is_viewed(&file.path))
                    .count();
                // Map each changed file path to its tour stop numbers (1-based) so Files mode reflects the tour.
                let mut file_stops: HashMap<&str, Vec<usize>> = HashMap::new();
                if let Some(tour_view) = &self.tour {
                    for (index, stop) in tour_view.tour.stops.iter().enumerate() {
                        file_stops
                            .entry(stop.path.as_str())
                            .or_default()
                            .push(index + 1);
                    }
                }
                let groups = grouped(files.iter().map(|file| file.path.as_ref()));
                let file_row = |index: usize, file: &File, indented: bool| {
                    let (letter, color) = match file.status {
                        DiffFileStatus::Added => ("A", theme.success),
                        DiffFileStatus::Deleted => ("D", theme.danger),
                        DiffFileStatus::Renamed => ("R", theme.info),
                        DiffFileStatus::Copied => ("C", theme.info),
                        _ => ("M", theme.warning),
                    };
                    let name = file
                        .path
                        .rsplit_once('/')
                        .map_or(file.path.to_string(), |(_, name)| name.to_string());
                    let viewed = self.is_viewed(&file.path);
                    let path = file.path.to_string();
                    let stop_nums = file_stops.get(file.path.as_ref()).cloned();
                    h_flex()
                        .id(("changed-file", index))
                        // Inset and rounded, as the queue's and the sidebar's rows are.
                        .mx_1()
                        .rounded_md()
                        .pr_2()
                        .when_else(indented, |row| row.pl_6(), |row| row.pl_3())
                        .py_1()
                        .gap_2()
                        .text_sm()
                        .when(index == self.file, |row| {
                            row.bg(theme.list_active).font_medium()
                        })
                        .hover(|row| row.bg(theme.list_hover))
                        .on_click(cx.listener(move |this, _, _, cx| this.show_file(index, cx)))
                        .child(
                            div()
                                .w(rems(0.75))
                                .flex_none()
                                .text_xs()
                                .font_semibold()
                                .text_color(color)
                                .child(letter),
                        )
                        // Read files fade, so what's left to read stands out.
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(viewed, |name| name.text_color(theme.muted_foreground))
                                .child(name),
                        )
                        .when_some(stop_nums, |row, nums| {
                            let first_stop = nums[0] - 1;
                            row.child(
                                div()
                                    .id(("file-tour-stop", index))
                                    .flex_none()
                                    .size(rems(0.45))
                                    .rounded_full()
                                    .bg(theme.primary.opacity(0.8))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.jump_to_stop(first_stop, cx);
                                    })),
                            )
                        })
                        .child(
                            h_flex()
                                .flex_none()
                                .gap_1()
                                .text_xs()
                                .font_family(theme.mono_font_family.clone())
                                .when(viewed, |counts| counts.opacity(0.6))
                                .when(file.added > 0, |counts| {
                                    counts.child(
                                        div()
                                            .text_color(theme.success)
                                            .child(format!("+{}", file.added)),
                                    )
                                })
                                .when(file.taken > 0, |counts| {
                                    counts.child(
                                        div()
                                            .text_color(theme.danger)
                                            .child(format!("−{}", file.taken)),
                                    )
                                }),
                        )
                        .child(
                            Button::new(("viewed-box", index))
                                .flex_none()
                                .ghost()
                                .xsmall()
                                .icon(if viewed {
                                    IconName::SquareCheck
                                } else {
                                    IconName::Square
                                })
                                .text_color(if viewed {
                                    theme.success
                                } else {
                                    theme.muted_foreground.opacity(0.45)
                                })
                                .accessibility_label(t!("Mark the File Viewed or Not").into_owned())
                                .tooltip(t!("Mark the File Viewed or Not").into_owned())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_viewed(Some(path.clone()), cx);
                                })),
                        )
                };
                let list =
                    v_flex()
                        .id("changed-files")
                        .tour_target("changed-files")
                        .size_full()
                        .overflow_y_scroll()
                        // A step back from the diff, toward the window's colour, with only a hairline between.
                        .bg(typecase::shell::recessed_colour(theme))
                        .border_r_1()
                        .border_color(typecase::shell::hairline(theme))
                        .py_2()
                        .children(rail_tabs)
                        .child(
                            h_flex()
                                .px_3()
                                .gap_2()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(t!("%{count} files", count = files.len()).into_owned())
                                // A count of nothing is left out, as it is on each file.
                                .when(added > 0, |line| {
                                    line.child(
                                        div().text_color(theme.success).child(format!("+{added}")),
                                    )
                                })
                                .when(taken > 0, |line| {
                                    line.child(
                                        div().text_color(theme.danger).child(format!("−{taken}")),
                                    )
                                }),
                        )
                        // How far through them you are, as a count and a bar.
                        .child(
                            v_flex()
                                .px_3()
                                .pt_1()
                                .pb_2p5()
                                .mb_1p5()
                                .gap_1()
                                .border_b_1()
                                .border_color(typecase::shell::hairline(theme))
                                .debug_selector(|| "viewed-progress".into())
                                .child(
                                    div().text_xs().text_color(theme.muted_foreground).child(
                                        t!(
                                            "%{viewed} of %{count} viewed",
                                            viewed = viewed_count,
                                            count = files.len()
                                        )
                                        .into_owned(),
                                    ),
                                )
                                .child(
                                    div()
                                        .h(px(3.))
                                        .w_full()
                                        .rounded_full()
                                        .bg(theme.muted)
                                        .child(
                                            div().h_full().rounded_full().bg(theme.success).w(
                                                relative(viewed_count as f32 / files.len() as f32),
                                            ),
                                        ),
                                ),
                        )
                        .children(groups.into_iter().flat_map(|(folder, indices)| {
                            let folded = !folder.is_empty() && self.folded.contains(&folder);
                            let heading = (!folder.is_empty()).then(|| {
                                let named = folder.clone();
                                h_flex()
                                    .id(SharedString::from(format!("folder-{folder}")))
                                    .px_3()
                                    .pt_1p5()
                                    .pb_0p5()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .hover(|row| row.text_color(theme.foreground))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_folder(named.clone(), cx)
                                    }))
                                    .child(
                                        Icon::new(if folded {
                                            IconName::ChevronRight
                                        } else {
                                            IconName::ChevronDown
                                        })
                                        .xsmall()
                                        .flex_none(),
                                    )
                                    .child(Icon::new(IconName::Folder).xsmall().flex_none())
                                    .child(div().min_w_0().truncate().child(folder.clone()))
                                    .when(folded, |row| {
                                        row.child(
                                            div().flex_none().child(format!("· {}", indices.len())),
                                        )
                                    })
                                    .into_any_element()
                            });
                            let indented = !folder.is_empty();
                            let rows: Vec<AnyElement> = if folded {
                                vec![]
                            } else {
                                indices
                                    .into_iter()
                                    .map(|index| {
                                        file_row(index, &files[index], indented).into_any_element()
                                    })
                                    .collect()
                            };
                            heading.into_iter().chain(rows)
                        }));
                let tour_min_width = match crate::settings::current(cx).note_size {
                    NoteSize::Smaller => TOUR_RAIL_WIDTH,
                    NoteSize::Same => 21.0,
                    NoteSize::Larger => 23.5,
                };
                let rail_width = if tour_rail.is_some() {
                    files_width.max(tour_min_width)
                } else {
                    files_width
                };
                let rail_content = tour_rail.unwrap_or_else(|| list.into_any_element());
                h_flex()
                    .flex_1()
                    .min_h_0()
                    // Dragging the list's edge sets its width, in rems so it keeps up with the text size.
                    .on_drag_move(
                        cx.listener(|this, event: &DragMoveEvent<ResizeFiles>, _, cx| {
                            let from = f32::from(event.bounds.left());
                            let rems =
                                (f32::from(event.event.position.x) - from) / f32::from(this.rem);
                            crate::restore::set_files_width(
                                Some(rems.clamp(FILES_NARROWEST, FILES_WIDEST)),
                                cx,
                            );
                            cx.notify();
                        }),
                    )
                    .when(!files_hidden && self.log.is_none(), |row| {
                        row.child(
                            div()
                                .relative()
                                .h_full()
                                .flex_none()
                                .w(rems(rail_width))
                                .child(rail_content)
                                .child(
                                    resize_handle::<ResizeFiles, ResizeFiles>(
                                        "files-edge",
                                        Axis::Horizontal,
                                    )
                                    .inside(HandleEdge::Trailing)
                                    .on_drag(ResizeFiles, |drag, _, _, cx| cx.new(|_| drag.clone()))
                                    // A double click gives the list back its own width.
                                    .on_click(
                                        |event: &ClickEvent, _, cx| {
                                            if event.click_count() == 2 {
                                                crate::restore::set_files_width(None, cx);
                                                cx.refresh_windows();
                                            }
                                        },
                                    ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .tour_target("diff")
                            .children(tour_diagram)
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .relative()
                                    .on_drag_move(cx.listener(
                                        |this, event: &DragMoveEvent<Floating>, _, cx| {
                                            this.drag_card(event, cx)
                                        },
                                    ))
                                    .child(match base_compare {
                                        Some(compare) => compare,
                                        None => {
                                            h_flex()
                                                .size_full()
                                                .child(
                                                    div().flex_1().min_w_0().h_full().child(
                                                        Diff::new(&self.state)
                                                            .soft_wrap(true)
                                                            .map(|diff| {
                                                                match annotation_lane {
                                                Some(lane) => diff.line_info(
                                                    self.rem * crate::annotate::LANE_WIDTH,
                                                    lane,
                                                ),
                                                None => diff,
                                            }
                                                            })
                                                            .render_header_suffix(file_controls)
                                                            .annotations(annotations)
                                                            .decorations(decorations)
                                                            .gutter_markers(markers)
                                                            .render_gutter_marker(
                                                                move |marker, _, cx| {
                                                                    let theme = cx.theme();
                                                                    let id = marker.id().clone();
                                                                    // A tour stop is a clickable numbered badge; a note or comment, a dot in its ink.
                                                                    if let Some(&(
                                                                        index,
                                                                        active,
                                                                        has_watch,
                                                                    )) = tour_markers.get(&id)
                                                                    {
                                                                        let view =
                                                                            marker_view.clone();
                                                                        return div()
                                                        .id(id)
                                                        .size(rems(0.9))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .rounded_full()
                                                        .text_size(rems(0.6))
                                                        .font_semibold()
                                                        .when_else(
                                                            active,
                                                            |b| {
                                                                b.bg(theme.primary).text_color(
                                                                    theme.primary_foreground,
                                                                )
                                                            },
                                                            |b| {
                                                                if has_watch {
                                                                    b.bg(theme.warning.opacity(0.2))
                                                                        .border_1()
                                                                        .border_color(theme.warning)
                                                                        .text_color(theme.warning)
                                                                } else {
                                                                    b.bg(theme.muted)
                                                                        .border_1()
                                                                        .border_color(theme.border)
                                                                        .text_color(
                                                                            theme.muted_foreground,
                                                                        )
                                                                }
                                                            },
                                                        )
                                                        .on_click(move |_, _, cx| {
                                                            let _ = view.update(cx, |this, cx| {
                                                                this.jump_to_stop(index, cx);
                                                            });
                                                        })
                                                        .child((index + 1).to_string())
                                                        .into_any_element();
                                                                    }
                                                                    let Some(mark) =
                                                                        marked.get(&id)
                                                                    else {
                                                                        return Empty
                                                                            .into_any_element();
                                                                    };
                                                                    let color = match mark {
                                                                        Mark::Note(shown) => ink(
                                                                            shown.root.ink,
                                                                            theme,
                                                                        ),
                                                                        Mark::Comments(_) => {
                                                                            theme.muted_foreground
                                                                        }
                                                                        Mark::House(..) => {
                                                                            theme.info
                                                                        }
                                                                    };
                                                                    let open = marker_current
                                                                        .as_ref()
                                                                        == Some(&id);
                                                                    let view = marker_view.clone();
                                                                    div()
                                                    .id(id.clone())
                                                    .size_3()
                                                    .rounded_full()
                                                    .bg(color)
                                                    .opacity(if open { 1.0 } else { 0.6 })
                                                    .when(open, |dot| {
                                                        dot.border_2()
                                                            .border_color(theme.foreground)
                                                    })
                                                    .on_click(move |_, _, cx| {
                                                        let _ = view.update(cx, |this, cx| {
                                                            this.open_mark(id.clone(), cx)
                                                        });
                                                    })
                                                    .into_any_element()
                                                                },
                                                            )
                                                            .render_annotation(
                                                                move |annotation, _, cx| {
                                                                    match shown
                                                .get(annotation.id())
                                            {
                                                Some(Mark::Note(shown)) => thread(
                                                    shown,
                                                    current.as_ref() == Some(annotation.id()),
                                                    false,
                                                    forge,
                                                    view.clone(),
                                                    cx,
                                                ),
                                                Some(Mark::Comments(said)) => forge_thread(
                                                    annotation.id().clone(),
                                                    said,
                                                    current.as_ref() == Some(annotation.id()),
                                                    false,
                                                    shown.clone(),
                                                    view.clone(),
                                                    cx,
                                                ),
                                                Some(Mark::House(note, _)) => house_thread(
                                                    note,
                                                    current.as_ref() == Some(annotation.id()),
                                                    false,
                                                    cx,
                                                ),
                                                // The tour's stop, pinned under its lines.
                                                None => match &stop_card {
                                                    Some(card)
                                                        if annotation.id()
                                                            == &ElementId::from("tour-stop") =>
                                                    {
                                                        pinned_stop(card, &view, cx)
                                                    }
                                                    _ => Empty.into_any_element(),
                                                },
                                            }
                                                                },
                                                            )
                                                            .on_add_annotation(
                                                                move |range, window, cx| {
                                                                    let _ = adding.update(
                                                                        cx,
                                                                        |this, cx| {
                                                                            this.compose_on(
                                                                                range, window, cx,
                                                                            )
                                                                        },
                                                                    );
                                                                },
                                                            )
                                                            .size_full(),
                                                    ),
                                                )
                                                .children(crate::overview::strip(&self.state, cx))
                                                .into_any_element()
                                        }
                                    })
                                    .when(!comparing, |surface| {
                                        surface.children(tour_card).children(mark_card)
                                    })
                                    // Inset from the diff's edges, so it reads as over the code, not part of it.
                                    .children(
                                        self.floating_agent
                                            .clone()
                                            .map(|agent| typecase::shell::floating().child(agent)),
                                    ),
                            )
                            .children(composer),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .id("changes")
            // Its keys act on notes; the lists' own keys reach it through the view.
            .key_context(if self.base_compare.is_some() {
                "Changes BaseCompare"
            } else {
                "Changes"
            })
            .debug_selector(|| "changes".into())
            .size_full()
            // A column of the window, which draws the edge beside it, not a card over the lists as it once was.
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(heading)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{folder_of, grouped};

    #[test]
    fn the_file_list_puts_each_folders_files_under_it_in_the_diffs_order() {
        let paths = [
            "Cargo.toml",
            "src/a.rs",
            "src/b.rs",
            "src/net/c.rs",
            "docs/d.md",
        ];
        assert_eq!(
            grouped(paths),
            vec![
                (String::new(), vec![0]),
                ("src".to_string(), vec![1, 2]),
                ("src/net".to_string(), vec![3]),
                ("docs".to_string(), vec![4]),
            ]
        );
        assert_eq!(folder_of("Cargo.toml"), "");
    }
}
