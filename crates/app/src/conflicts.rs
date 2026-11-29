//! Resolve Conflicts mode inside [`crate::changes::ChangesView`]: handles local clones mid-merge,
//! mid-rebase, or mid-cherry-pick as well as conflicting pull requests opened in a managed git
//! worktree. Works commit-by-commit (outer queue) and conflict-by-conflict (inner queue). The focused
//! view is laid out as JetBrains' merge is: Current, the Result and Incoming side by side (stacked when
//! narrow), each side shaded where it differs from the base, » and « pushing a side into the Result,
//! which is edited in place. The File view lays a file out whole the same way, in one scroll: what git
//! merged from either side shaded as that side's, each conflict as its three panes, and unchanged lines
//! folded between. Also a sticky Base toggle and a batched Commit Ready checkpoint.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::diff::{DiffConflictResolution, DiffEvent, DiffFile, DiffState};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::conflicts::{
    self, CommitStatus, CommitSummary, ConflictHunk, ConflictOperation, ConflictProposal,
    ConflictSide, ConflictState, ConflictedFile, ContinueOutcome, PrResolveSession, ProposalChoice,
    ResolveStrategy, SpecialPreview, SpecialResolution, StartOutcome, UnmergedKind,
};
use redpen_core::merge::{self, Block, MergedFrom};
use redpen_core::{ConflictAgent, Pull};
use rust_i18n::t;
use typecase::settings::Choice;
use typecase::{Toast, shell};

use crate::changes::{ChangesView, Replied};

/// Slash command offered in the Agent panel's `/` menu for conflict resolution.
pub const SLASH: &[(&str, &str, &str)] = &[(
    "resolve-conflicts",
    "conflicts.ask-all",
    "Help Resolve This Commit's Conflicts",
)];

/// Default number of context lines shown above and below a focused conflict hunk.
const DEFAULT_CONTEXT_LINES: usize = 6;
/// Additional context lines revealed each time the user clicks "+ Show more".
const CONTEXT_STEP_LINES: usize = 15;
/// Least width (in rems) for the three panes side by side; narrower, they stack.
const SIDE_BY_SIDE_MIN_REMS: f32 = 54.0;

/// One discrete conflict decision in the current commit: either a text hunk or a file-level conflict.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ConflictItem {
    Hunk { path: String, hunk_ix: usize },
    Special { path: String },
}

impl ConflictItem {
    pub fn path(&self) -> &str {
        match self {
            ConflictItem::Hunk { path, .. } | ConflictItem::Special { path } => path,
        }
    }
}

/// Buffered text and special-file resolutions waiting to be written and staged for the current commit.
pub(crate) struct BufferedResolutions {
    pub text_files: Vec<(String, String)>,
    pub special_files: Vec<(String, SpecialResolution)>,
}

/// Active inline custom editor for one conflict hunk.
pub(crate) struct EditingConflict {
    pub path: String,
    pub hunk_ix: usize,
    pub input: Entity<TextareaState>,
    pub warning: Option<String>,
    _typed: Subscription,
}

/// Target of an inline Agent question/guidance input on a proposal or undecided conflict card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PromptTarget {
    /// Interrogate an existing Agent proposal by id.
    Proposal(i64),
    /// Guide the Agent on an uncovered conflict item (`Needs your decision`).
    Item(ConflictItem),
}

/// Active inline question/guidance input attached to a proposal or undecided conflict card.
pub(crate) struct PromptingAgent {
    pub target: PromptTarget,
    pub input: Entity<TextareaState>,
    _typed: Subscription,
}

/// Completion checkpoint after a PR merge/rebase finishes locally, giving the user a persistent
/// screen to review what will be pushed and push (or discard) the resolved branch.
pub(crate) struct ReadyToPush {
    pub session: PrResolveSession,
    pub op_name: String,
    pub clean: bool,
    pub preview: Option<String>,
    pub pushing: bool,
    pub error: Option<String>,
}

/// State owned by [`ChangesView`] while Resolve Conflicts mode is active.
pub(crate) struct ConflictMode {
    pub state: ConflictState,
    pub session: Option<PrResolveSession>,
    /// Populated after a PR merge/rebase finishes locally so Push stays front-and-center.
    pub ready_to_push: Option<ReadyToPush>,
    /// Files with in-memory hunk resolutions in `DiffState` not yet written & staged.
    pub dirty_files: HashSet<String>,
    /// Buffered resolutions for file-level conflicts (`ModifyDelete`, `BothDeleted`, `Binary`).
    pub special_resolutions: HashMap<String, SpecialResolution>,
    /// Files already staged during this commit so the sidebar keeps showing progress.
    pub staged_files: Vec<String>,
    /// Active conflict item in the inner conflict-by-conflict queue.
    pub active_item: Option<ConflictItem>,
    /// Keyboard-focused text hunk `(path, hunk_ix)` (kept synced with `active_item` for File view).
    pub focused_hunk: Option<(String, usize)>,
    /// Currently selected file path.
    pub selected_file: Option<String>,
    /// True once all conflicts in the current commit are decided and the Commit Ready checkpoint shows.
    pub commit_ready_screen: bool,
    /// True when showing the step-by-step Agent Plan flow (`proposal 1 ↓ proposal 2 ↓ …`).
    pub plan_screen: bool,
    /// True when continuing a rebase/cherry-pick/revert resulted in an empty commit that can be skipped.
    pub empty_commit_pending: bool,
    /// Sticky toggle for showing the 3-way Base ancestor in the focused view (`b`).
    pub show_base: bool,
    /// Toggle between Focused conflict-by-conflict view (`false`) and Full File `Diff` view (`true`).
    pub file_view: bool,
    /// Toggle for the Original Commit Diff / Merge Commits drawer (`o`).
    pub show_commit_context: bool,
    /// Extra `(before, after)` context lines expanded per hunk in the focused view.
    pub context_extra: HashMap<(String, usize), (usize, usize)>,
    /// The focused view's width in rems at the last paint, which decides whether the three panes fit side by
    /// side; the panes beside it come and go, so it's measured rather than worked out.
    pub focused_width: Rc<Cell<Option<f32>>>,
    /// Each conflicted file laid out whole for the File view, by path, with the fingerprint of the working
    /// file it was laid out from, so an edit outside Red Pen lays it out again.
    pub merge_layouts: HashMap<String, (String, Rc<merge::Layout>)>,
    /// Files whose sides are being read for the File view.
    pub merge_loading: HashSet<String>,
    /// The File view's scroll, which stepping to a conflict moves.
    pub merge_scroll: ScrollHandle,
    /// How many lines of each folded run of unchanged lines the File view has opened, by path and block.
    pub merge_unfolded: HashMap<(String, usize), usize>,
    /// Lazily loaded `git show --stat --patch` text keyed by commit SHA.
    pub commit_patch_cache: HashMap<String, String>,
    /// Lazily loaded merge-side commit summaries keyed by file path.
    pub merge_commits_cache: HashMap<String, (Vec<CommitSummary>, Vec<CommitSummary>)>,
    /// Lazily loaded preview metadata for special conflicts keyed by file path.
    pub special_preview_cache: HashMap<String, SpecialPreview>,
    /// Applied commit SHA currently inspected from the sidebar commit queue (read-only).
    pub inspecting_applied: Option<String>,
    /// Expandable resulting commit diff preview on the Commit Ready checkpoint.
    pub show_result_diff: bool,
    pub result_diff_preview: Option<String>,
    /// Optional commit message editor on the Commit Ready checkpoint (`Edit message…`).
    pub editing_message: bool,
    pub message_input: Option<Entity<TextareaState>>,
    /// Inline custom hunk editor, if open.
    pub editing: Option<EditingConflict>,
    /// Inline question/guidance box for asking or guiding the Agent on a proposal or conflict card.
    pub interrogating: Option<PromptingAgent>,
    /// Active Agent proposals for this subject, polled alongside notes.
    pub proposals: Vec<ConflictProposal>,
    /// Commit key already auto-sent under `ConflictAgent::PerCommit`, to avoid duplicate prompts.
    pub auto_asked_key: Option<String>,
    /// Running background git write / continue / skip / abort task.
    pub running: Option<Task<()>>,
    /// Subscription to `DiffEvent::ConflictResolved`.
    _diff_events: Subscription,
}

impl ConflictMode {
    /// Creates Resolve Conflicts mode from `state`, loading all conflicted files into `diff_state`.
    pub fn new(
        state: ConflictState,
        session: Option<PrResolveSession>,
        diff_state: &Entity<DiffState>,
        cx: &mut Context<ChangesView>,
    ) -> Self {
        let diff_files = build_diff_files(&state);
        diff_state.update(cx, |diff, cx| diff.set_files(diff_files, cx));
        let active_item = first_item(&state);
        let focused_hunk = active_item.as_ref().and_then(|item| match item {
            ConflictItem::Hunk { path, hunk_ix } => Some((path.clone(), *hunk_ix)),
            ConflictItem::Special { .. } => None,
        });
        let selected_file = active_item
            .as_ref()
            .map(|item| item.path().to_string())
            .or_else(|| state.files.first().map(|file| file.path.clone()));
        let commit_ready_screen = state.files.is_empty();
        let show_base = crate::restore::conflict_show_base(cx);
        let file_view = crate::restore::conflict_file_view(cx);
        let diff_events = cx.subscribe(
            diff_state,
            |this: &mut ChangesView, _, event: &DiffEvent, cx| {
                if let DiffEvent::ConflictResolved(path, ix) = event {
                    this.on_conflict_resolved(path.to_string(), *ix, cx);
                }
            },
        );
        Self {
            state,
            session,
            ready_to_push: None,
            dirty_files: HashSet::new(),
            special_resolutions: HashMap::new(),
            staged_files: Vec::new(),
            active_item,
            focused_hunk,
            selected_file,
            commit_ready_screen,
            plan_screen: false,
            empty_commit_pending: false,
            show_base,
            file_view,
            show_commit_context: false,
            context_extra: HashMap::new(),
            focused_width: Rc::new(Cell::new(None)),
            merge_layouts: HashMap::new(),
            merge_loading: HashSet::new(),
            merge_scroll: ScrollHandle::new(),
            merge_unfolded: HashMap::new(),
            commit_patch_cache: HashMap::new(),
            merge_commits_cache: HashMap::new(),
            special_preview_cache: HashMap::new(),
            inspecting_applied: None,
            show_result_diff: false,
            result_diff_preview: None,
            editing_message: false,
            message_input: None,
            editing: None,
            interrogating: None,
            proposals: Vec::new(),
            auto_asked_key: None,
            running: None,
            _diff_events: diff_events,
        }
    }

    /// Stable key identifying the currently active commit/step for deduplicating per-commit Agent prompts.
    pub fn commit_key(&self) -> String {
        if let Some(commit) = &self.state.stopped_commit {
            format!("{}:{}", self.state.root.display(), commit.sha)
        } else {
            let paths: Vec<&str> = self.state.files.iter().map(|f| f.path.as_str()).collect();
            format!(
                "{}:{}:{}",
                self.state.root.display(),
                self.state.operation.kind_name(),
                paths.join(",")
            )
        }
    }

    /// Refreshes `state` after an external edit or staging, keeping in-memory resolutions for
    /// files whose on-disk fingerprint hasn't changed.
    pub fn refresh_from(
        &mut self,
        next: ConflictState,
        diff_state: &Entity<DiffState>,
        cx: &mut Context<ChangesView>,
    ) {
        let old_hashes: HashMap<&str, &str> = self
            .state
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.fingerprint.as_str()))
            .collect();
        let next_paths: HashSet<&str> = next.files.iter().map(|f| f.path.as_str()).collect();
        let same_files = next.files.len() == self.state.files.len()
            && next
                .files
                .iter()
                .all(|f| old_hashes.get(f.path.as_str()) == Some(&f.fingerprint.as_str()));
        if same_files
            && next.operation == self.state.operation
            && next.stopped_commit == self.state.stopped_commit
        {
            self.state = next;
            return;
        }
        // Remember resolutions for any file whose on-disk contents stayed identical.
        let mut preserved: Vec<(String, usize, DiffConflictResolution, Option<SharedString>)> =
            Vec::new();
        {
            let diff = diff_state.read(cx);
            for file in &next.files {
                if old_hashes.get(file.path.as_str()) == Some(&file.fingerprint.as_str()) {
                    for hunk in &file.hunks {
                        if let Some(res) = diff.conflict_resolution(&file.path, hunk.index) {
                            let custom = diff.custom_resolution(&file.path, hunk.index).cloned();
                            preserved.push((file.path.clone(), hunk.index, res, custom));
                        }
                    }
                }
            }
        }
        self.dirty_files
            .retain(|path| next_paths.contains(path.as_str()));
        self.special_resolutions
            .retain(|path, _| next_paths.contains(path.as_str()));
        self.staged_files
            .retain(|path| !next_paths.contains(path.as_str()));
        self.result_diff_preview = None;
        self.state = next;
        let diff_files = build_diff_files(&self.state);
        diff_state.update(cx, |diff, cx| {
            diff.set_files(diff_files, cx);
            for (path, ix, res, custom) in preserved {
                if res == DiffConflictResolution::Custom {
                    if let Some(text) = custom {
                        diff.resolve_conflict_custom(&path, ix, text, cx);
                    }
                } else {
                    diff.resolve_conflict(&path, ix, Some(res), cx);
                }
            }
        });
        let items = self.all_items();
        if self
            .active_item
            .as_ref()
            .is_none_or(|item| !items.contains(item))
        {
            self.active_item = items.first().cloned();
        }
        self.sync_selection_from_active();
        if self.state.files.is_empty() {
            self.commit_ready_screen = true;
        }
    }

    fn sync_selection_from_active(&mut self) {
        match &self.active_item {
            Some(ConflictItem::Hunk { path, hunk_ix }) => {
                self.focused_hunk = Some((path.clone(), *hunk_ix));
                self.selected_file = Some(path.clone());
            }
            Some(ConflictItem::Special { path }) => {
                self.focused_hunk = None;
                self.selected_file = Some(path.clone());
            }
            None => {
                self.focused_hunk = None;
                if self
                    .selected_file
                    .as_deref()
                    .is_none_or(|p| self.state.file(p).is_none())
                {
                    self.selected_file = self.state.files.first().map(|f| f.path.clone());
                }
            }
        }
    }

    /// All discrete conflict items in source order (every text hunk + every special file).
    pub fn all_items(&self) -> Vec<ConflictItem> {
        let mut items = Vec::new();
        for file in &self.state.files {
            match &file.kind {
                UnmergedKind::Content => {
                    for hunk in &file.hunks {
                        items.push(ConflictItem::Hunk {
                            path: file.path.clone(),
                            hunk_ix: hunk.index,
                        });
                    }
                }
                UnmergedKind::ModifyDelete { .. }
                | UnmergedKind::BothDeleted
                | UnmergedKind::Binary
                | UnmergedKind::MalformedMarkers(_) => {
                    items.push(ConflictItem::Special {
                        path: file.path.clone(),
                    });
                }
            }
        }
        items
    }

    /// Whether `item` has a buffered decision in memory.
    pub fn is_item_resolved(&self, item: &ConflictItem, diff: &DiffState) -> bool {
        match item {
            ConflictItem::Hunk { path, hunk_ix } => {
                diff.conflict_resolution(path, *hunk_ix).is_some()
            }
            ConflictItem::Special { path } => self.special_resolutions.contains_key(path),
        }
    }

    /// Counts `(resolved, total)` across all remaining conflicted items + already-staged files.
    pub fn progress(&self, diff: &DiffState) -> (usize, usize) {
        let items = self.all_items();
        let resolved_items = items
            .iter()
            .filter(|item| self.is_item_resolved(item, diff))
            .count();
        (
            self.staged_files.len() + resolved_items,
            self.staged_files.len() + items.len(),
        )
    }

    /// Whether every conflict in this commit is resolved (either buffered in memory or staged on disk)
    /// and none are malformed markers waiting on an external fix.
    pub fn all_resolved(&self, diff: &DiffState) -> bool {
        self.state.files.iter().all(|file| match &file.kind {
            UnmergedKind::Content => file
                .hunks
                .iter()
                .all(|h| diff.conflict_resolution(&file.path, h.index).is_some()),
            UnmergedKind::ModifyDelete { .. }
            | UnmergedKind::BothDeleted
            | UnmergedKind::Binary => self.special_resolutions.contains_key(&file.path),
            UnmergedKind::MalformedMarkers(_) => false,
        })
    }

    /// Matching active Agent proposal for a text hunk `(path, hunk_ix)`, verified against its fingerprint.
    pub fn proposal_for(&self, path: &str, hunk_ix: usize) -> Option<&ConflictProposal> {
        let hunk = self.state.file(path)?.hunks.get(hunk_ix)?;
        self.proposals
            .iter()
            .find(|p| !p.dismissed && p.path == path && p.hunk_hash == hunk.fingerprint)
    }

    /// Matching active Agent proposal for a special file conflict.
    pub fn proposal_for_special(&self, path: &str) -> Option<&ConflictProposal> {
        let key = format!("special:{path}");
        self.proposals
            .iter()
            .find(|p| !p.dismissed && p.path == path && p.hunk_hash == key)
    }

    /// Matching active Agent proposal for any unified `ConflictItem`.
    pub fn proposal_for_item(&self, item: &ConflictItem) -> Option<&ConflictProposal> {
        match item {
            ConflictItem::Hunk { path, hunk_ix } => self.proposal_for(path, *hunk_ix),
            ConflictItem::Special { path } => self.proposal_for_special(path),
        }
    }

    /// All active matching proposals for the current commit's conflict items, in source order.
    pub fn active_proposals(&self) -> Vec<(ConflictItem, ConflictProposal)> {
        self.all_items()
            .into_iter()
            .filter_map(|item| {
                let prop = self.proposal_for_item(&item)?.clone();
                Some((item, prop))
            })
            .collect()
    }

    /// Whether every conflicted file is already staged on disk and Git can continue immediately.
    #[cfg(test)]
    pub fn ready_to_continue(&self) -> bool {
        self.state.files.is_empty() && self.state.operation.can_continue()
    }

    /// Whether the commit can be applied right now (either all staged on disk, or all buffered in memory).
    pub fn can_apply_commit(&self, diff: &DiffState) -> bool {
        self.state.operation.can_continue()
            && (self.state.files.is_empty() || self.all_resolved(diff))
    }

    /// Collects all buffered resolved text files and buffered special-file resolutions ready to write.
    pub fn collect_buffered_resolutions(&self, diff: &DiffState) -> BufferedResolutions {
        let mut text_files = Vec::new();
        let mut special_files = Vec::new();
        for file in &self.state.files {
            match &file.kind {
                UnmergedKind::Content => {
                    if let Some(resolved) = diff.resolved_text(&file.path) {
                        text_files.push((file.path.clone(), resolved));
                    }
                }
                UnmergedKind::ModifyDelete { .. }
                | UnmergedKind::BothDeleted
                | UnmergedKind::Binary => {
                    if let Some(res) = self.special_resolutions.get(&file.path) {
                        special_files.push((file.path.clone(), *res));
                    }
                }
                UnmergedKind::MalformedMarkers(_) => {}
            }
        }
        BufferedResolutions {
            text_files,
            special_files,
        }
    }

    /// The path of a single ready text file for `⌘S` early staging, if one is active/ready.
    pub fn stageable_file(&self, diff: &DiffState) -> Option<String> {
        let candidate = self
            .active_item
            .as_ref()
            .map(|item| item.path())
            .or(self.selected_file.as_deref())
            .or_else(|| self.state.files.first().map(|f| f.path.as_str()));
        if let Some(path) = candidate
            && let Some(file) = self.state.file(path)
            && self.file_ready_to_stage(file, diff)
        {
            return Some(path.to_string());
        }
        self.state
            .files
            .iter()
            .find(|file| self.file_ready_to_stage(file, diff))
            .map(|file| file.path.clone())
    }

    fn file_ready_to_stage(&self, file: &ConflictedFile, diff: &DiffState) -> bool {
        match &file.kind {
            UnmergedKind::Content => file
                .hunks
                .iter()
                .all(|h| diff.conflict_resolution(&file.path, h.index).is_some()),
            UnmergedKind::ModifyDelete { .. }
            | UnmergedKind::BothDeleted
            | UnmergedKind::Binary => self.special_resolutions.contains_key(&file.path),
            UnmergedKind::MalformedMarkers(_) => false,
        }
    }
}

fn first_item(state: &ConflictState) -> Option<ConflictItem> {
    for file in &state.files {
        match &file.kind {
            UnmergedKind::Content if !file.hunks.is_empty() => {
                return Some(ConflictItem::Hunk {
                    path: file.path.clone(),
                    hunk_ix: 0,
                });
            }
            UnmergedKind::ModifyDelete { .. }
            | UnmergedKind::BothDeleted
            | UnmergedKind::Binary
            | UnmergedKind::MalformedMarkers(_) => {
                return Some(ConflictItem::Special {
                    path: file.path.clone(),
                });
            }
            _ => {}
        }
    }
    None
}

fn build_diff_files(state: &ConflictState) -> Vec<DiffFile> {
    state
        .files
        .iter()
        .filter_map(|file| match &file.kind {
            UnmergedKind::Content => {
                let text = file.text.as_deref()?;
                DiffFile::parse_conflicts(file.path.clone(), text)
                    .ok()
                    .or_else(|| Some(DiffFile::unchanged(file.path.clone(), text)))
            }
            UnmergedKind::MalformedMarkers(_) => {
                let text = file.text.as_deref().unwrap_or("");
                Some(DiffFile::unchanged(file.path.clone(), text))
            }
            UnmergedKind::ModifyDelete { .. }
            | UnmergedKind::BothDeleted
            | UnmergedKind::Binary => None,
        })
        .collect()
}

/// Ensures non-empty custom text keeps the file's trailing newline convention so splicing into
/// `resolved_text` never joins the last line onto the next source line.
pub(crate) fn normalize_custom_resolution(text: &str, sample: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let eol = if sample.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut normalized = text.replace("\r\n", "\n");
    if eol == "\r\n" {
        normalized = normalized.replace('\n', "\r\n");
    }
    if !normalized.ends_with('\n') {
        normalized.push_str(eol);
    }
    normalized
}

fn seed_text(hunk: &ConflictHunk, kind: SeedKind) -> String {
    match kind {
        SeedKind::Current => hunk.current.clone(),
        SeedKind::Incoming => hunk.incoming.clone(),
        SeedKind::Both => format!("{}{}", hunk.current, hunk.incoming),
    }
}

#[derive(Clone, Copy)]
enum SeedKind {
    Current,
    Incoming,
    Both,
}

/// Human-readable operation description for the conflict header badge.
pub(crate) fn operation_badge(op: &ConflictOperation) -> String {
    match op {
        ConflictOperation::Merge { .. } => t!("Merge").into_owned(),
        ConflictOperation::Rebase {
            step: Some((cur, total)),
            ..
        } => t!("Rebase · %{cur} of %{total}", cur = cur, total = total).into_owned(),
        ConflictOperation::Rebase { step: None, .. } => t!("Rebase").into_owned(),
        ConflictOperation::CherryPick => t!("Cherry-pick").into_owned(),
        ConflictOperation::Revert => t!("Revert").into_owned(),
        ConflictOperation::Unmerged => t!("Conflicts").into_owned(),
    }
}

pub(crate) fn continue_label(op: &ConflictOperation, has_more_commits: bool) -> String {
    match op {
        ConflictOperation::Merge { .. } => t!("Finish Merge").into_owned(),
        ConflictOperation::Rebase { .. } if has_more_commits => t!("Apply & Continue").into_owned(),
        ConflictOperation::Rebase { .. } => t!("Apply & Finish").into_owned(),
        ConflictOperation::CherryPick if has_more_commits => t!("Apply & Continue").into_owned(),
        ConflictOperation::CherryPick => t!("Finish Cherry-pick").into_owned(),
        ConflictOperation::Revert if has_more_commits => t!("Apply & Continue").into_owned(),
        ConflictOperation::Revert => t!("Finish Revert").into_owned(),
        ConflictOperation::Unmerged => t!("Continue").into_owned(),
    }
}

pub(crate) fn abort_label(op: &ConflictOperation) -> String {
    let _ = op;
    t!("Abort…").into_owned()
}

/// Prompt sent to the Agent panel when asking about a single conflict hunk.
pub(crate) fn ask_hunk_message(
    target: &str,
    state: &ConflictState,
    file: &ConflictedFile,
    hunk: &ConflictHunk,
) -> String {
    let commit_note = state
        .stopped_commit
        .as_ref()
        .map(|c| {
            format!(
                "Active commit being replayed: {} — \"{}\"\n",
                c.short_sha, c.subject
            )
        })
        .unwrap_or_default();
    let base_section = hunk
        .base
        .as_deref()
        .map(|b| {
            format!(
                "Base (common ancestor):\n```\n{}\n```\n\n",
                b.trim_end_matches('\n')
            )
        })
        .unwrap_or_default();
    format!(
        "Help me resolve conflict hunk #{} in `{}` (lines {}-{}) for `{}` (worktree `{}`).\n\
         {commit_note}\n\
         Current ({}):\n```\n{}\n```\n\n\
         {base_section}\
         Incoming ({}):\n```\n{}\n```\n\n\
         Inspect the surrounding code and callers first, explain what each side is doing, and call \
         `propose_resolution` with your recommended resolution if it is clear—or explain the tradeoff here \
         if it requires a judgment call.",
        hunk.index,
        file.path,
        hunk.start_line,
        hunk.end_line.saturating_sub(1),
        target,
        state.root.display(),
        state.sides.current_title,
        hunk.current.trim_end_matches('\n'),
        state.sides.incoming_title,
        hunk.incoming.trim_end_matches('\n'),
    )
}

/// Prompt sent to the Agent panel when asking about all unresolved conflicts in the current commit.
pub(crate) fn ask_all_message(target: &str, state: &ConflictState) -> String {
    let files: Vec<&str> = state.files.iter().map(|f| f.path.as_str()).collect();
    let commit_note = state
        .stopped_commit
        .as_ref()
        .map(|c| format!(" for commit {} (\"{}\")", c.short_sha, c.subject))
        .unwrap_or_default();
    format!(
        "Help me resolve the remaining {} conflicts{commit_note} in `{}` (worktree `{}`): {}.\n\n\
         Call the `conflicts` tool to read the commit context and each conflict with its Base/Current/Incoming sides, \
         inspect relevant callers and tests, and call `propose_resolution` for each conflict whose resolution is clear. \
         Summarize what you proposed and highlight any conflicts that need my decision.",
        state.operation.kind_name().to_lowercase(),
        target,
        state.root.display(),
        files.join(", "),
    )
}

fn short_resolution_label(res: DiffConflictResolution, sides: &conflicts::SideLabels) -> String {
    match res {
        DiffConflictResolution::Current => sides.current_title.clone(),
        DiffConflictResolution::Incoming => sides.incoming_title.clone(),
        DiffConflictResolution::Both => t!("Both").into_owned(),
        DiffConflictResolution::Custom => t!("Edited").into_owned(),
        _ => t!("Resolved").into_owned(),
    }
}

fn short_special_label(res: SpecialResolution, sides: &conflicts::SideLabels) -> String {
    match res {
        SpecialResolution::KeepFile => t!("Keep file").into_owned(),
        SpecialResolution::DeleteFile => t!("Delete file").into_owned(),
        SpecialResolution::KeepCurrent => sides.current_title.clone(),
        SpecialResolution::KeepIncoming => sides.incoming_title.clone(),
    }
}

// ============================================================================
// ChangesView integration methods
// ============================================================================

impl ChangesView {
    /// Whether an inline custom conflict editor, commit message editor, or proposal interrogation
    /// input is currently open.
    pub fn is_editing_conflict(&self) -> bool {
        self.conflicts.as_ref().is_some_and(|mode| {
            mode.editing.is_some() || mode.editing_message || mode.interrogating.is_some()
        })
    }

    /// Enters Resolve Conflicts mode on `state` (for a PR worktree or local clone).
    pub fn enter_conflict_mode(
        &mut self,
        state: ConflictState,
        session: Option<PrResolveSession>,
        cx: &mut Context<Self>,
    ) {
        let root = state.root.clone();
        let topic = self.conflict_topic();
        crate::copies::set_conflict_folder(topic, Some(root), cx);
        // Resolving conflicts has the changes' place, so what was shown in it, or beside the diff, goes.
        self.base_compare = None;
        self.annotate = None;
        self.log = None;
        let mut mode = ConflictMode::new(state, session, &self.state, cx);
        mode.proposals = self
            .queue
            .read(cx)
            .conflict_proposals(&self.conflict_subject_key(), cx);
        self.conflicts = Some(mode);
        self.showing_conflicts_ready(cx);
        self.ensure_active_conflict_metadata(cx);
        self.maybe_auto_propose_commit(cx);
        cx.notify();
    }

    /// Enters the Ready to Push completion screen directly after a PR merge/rebase finished cleanly
    /// with no conflicts.
    pub fn enter_ready_to_push(&mut self, session: PrResolveSession, cx: &mut Context<Self>) {
        let operation = match session.strategy {
            ResolveStrategy::Merge => ConflictOperation::Merge {
                incoming: Some(format!("origin/{}", session.base)),
            },
            ResolveStrategy::Rebase => ConflictOperation::Rebase {
                onto: Some(format!("origin/{}", session.base)),
                step: None,
            },
        };
        let op_name = operation.kind_name().to_string();
        let state = ConflictState {
            root: session.worktree.clone(),
            branch: session.branch.clone(),
            operation,
            files: Vec::new(),
            commits: Vec::new(),
            stopped_commit: None,
            commit_message: None,
            sides: conflicts::SideLabels {
                current_title: session.branch.clone(),
                current_detail: Some("HEAD".to_string()),
                incoming_title: format!("origin/{}", session.base),
                incoming_detail: None,
            },
        };
        let mut mode = ConflictMode::new(state, Some(session.clone()), &self.state, cx);
        self.base_compare = None;
        self.annotate = None;
        self.log = None;
        mode.file_view = false;
        mode.commit_ready_screen = false;
        mode.ready_to_push = Some(ReadyToPush {
            session,
            op_name,
            clean: true,
            preview: None,
            pushing: false,
            error: None,
        });
        self.conflicts = Some(mode);
        self.showing_conflicts_ready(cx);
        self.load_push_preview(cx);
        cx.notify();
    }

    /// When `Settings › Agent › Resolving conflicts` is set to `Propose per commit`, automatically
    /// sends the current commit's conflicts to the Agent once per commit key.
    fn maybe_auto_propose_commit(&mut self, cx: &mut Context<Self>) {
        if crate::settings::current(cx).conflict_agent != ConflictAgent::PerCommit {
            return;
        }
        let Some((key, prompt)) = self.conflicts.as_ref().and_then(|mode| {
            if mode.state.files.is_empty() {
                return None;
            }
            let key = mode.commit_key();
            if mode.auto_asked_key.as_deref() == Some(key.as_str()) {
                return None;
            }
            let subject = self.conflict_agent_target();
            Some((key, ask_all_message(&subject, &mode.state)))
        }) else {
            return;
        };
        if let Some(mode) = &mut self.conflicts {
            mode.auto_asked_key = Some(key);
        }
        let pull = self.conflict_topic();
        cx.emit(Replied {
            pull,
            message: prompt,
            show_panel: true,
        });
    }

    /// Topic string matching the Agent panel's conversation name (`owner/repo#number` or local name).
    pub(crate) fn conflict_topic(&self) -> String {
        self.name().to_string()
    }

    /// Database subject key for conflict proposals (matches `redpen_mcp::conflict_target`).
    pub(crate) fn conflict_subject_key(&self) -> String {
        self.subject_key()
    }

    /// Called when `DiffState` emits `DiffEvent::ConflictResolved` (e.g. from File view clicks).
    pub(crate) fn on_conflict_resolved(&mut self, path: String, ix: usize, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        mode.active_item = Some(ConflictItem::Hunk {
            path: path.clone(),
            hunk_ix: ix,
        });
        mode.focused_hunk = Some((path.clone(), ix));
        mode.selected_file = Some(path.clone());
        mode.result_diff_preview = None;
        let diff = self.state.read(cx);
        let any_resolved = mode.state.file(&path).is_some_and(|file| {
            file.hunks
                .iter()
                .any(|hunk| diff.conflict_resolution(&path, hunk.index).is_some())
        });
        if any_resolved {
            mode.dirty_files.insert(path);
        } else {
            mode.dirty_files.remove(&path);
        }
        cx.notify();
    }

    /// Advances to the next unresolved conflict after deciding one, or straight to the
    /// Commit Ready checkpoint when every conflict in this commit has been decided.
    fn advance_after_decision(&mut self, cx: &mut Context<Self>) {
        let diff = self.state.read(cx);
        let Some(mode) = &self.conflicts else {
            return;
        };
        let items = mode.all_items();
        if items.is_empty() || mode.all_resolved(diff) {
            if let Some(mode) = &mut self.conflicts {
                mode.commit_ready_screen = true;
                mode.plan_screen = false;
                mode.inspecting_applied = None;
                mode.editing = None;
                mode.interrogating = None;
            }
            self.load_result_diff_preview(cx);
            cx.notify();
            return;
        }
        let start = mode
            .active_item
            .as_ref()
            .and_then(|cur| items.iter().position(|it| it == cur))
            .map_or(0, |pos| pos + 1);
        let next = (0..items.len())
            .map(|offset| &items[(start + offset) % items.len()])
            .find(|item| !mode.is_item_resolved(item, diff))
            .cloned();
        if let Some(target) = next {
            self.focus_conflict_item(target, cx);
        }
    }

    /// Focuses a specific `ConflictItem` (leaving Commit Ready / applied-commit inspection).
    fn focus_conflict_item(&mut self, item: ConflictItem, cx: &mut Context<Self>) {
        let scroll_target = match &item {
            ConflictItem::Hunk { path, hunk_ix } => Some((path.clone(), Some(*hunk_ix))),
            ConflictItem::Special { path } => Some((path.clone(), None)),
        };
        if let Some(mode) = &mut self.conflicts {
            mode.commit_ready_screen = false;
            mode.plan_screen = false;
            mode.inspecting_applied = None;
            mode.active_item = Some(item);
            mode.sync_selection_from_active();
        }
        if let Some((path, hunk)) = scroll_target {
            if let Some(ix) = hunk {
                self.merge_scroll_to(&path, ix);
                self.state
                    .update(cx, |diff, cx| diff.scroll_to_conflict(&path, ix, cx));
            } else {
                self.state
                    .update(cx, |diff, cx| diff.scroll_to_file(&path, cx));
            }
        }
        self.ensure_active_conflict_metadata(cx);
        cx.notify();
    }

    /// Lazily loads preview metadata for the active special conflict or merge-file commits.
    fn ensure_active_conflict_metadata(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = &self.conflicts else {
            return;
        };
        let root = mode.state.root.clone();
        if let Some(ConflictItem::Special { path }) = &mode.active_item
            && !mode.special_preview_cache.contains_key(path)
            && let Some(file) = mode.state.file(path).cloned()
        {
            let path_key = path.clone();
            let root_bg = root.clone();
            let task =
                cx.background_spawn(async move { conflicts::special_preview(&root_bg, &file) });
            cx.spawn(async move |this, cx| {
                let preview = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(mode) = &mut this.conflicts {
                        mode.special_preview_cache.insert(path_key, preview);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if mode.show_commit_context {
            self.load_commit_context_data(cx);
        }
    }

    /// Loads original commit patch (for rebase/cherry-pick/revert) or merge-side commits (for merge).
    fn load_commit_context_data(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = &self.conflicts else {
            return;
        };
        let root = mode.state.root.clone();
        if let Some(commit) = &mode.state.stopped_commit {
            let sha = commit.sha.clone();
            if !mode.commit_patch_cache.contains_key(&sha) {
                let sha_bg = sha.clone();
                let task =
                    cx.background_spawn(
                        async move { conflicts::original_commit_patch(&root, &sha_bg) },
                    );
                cx.spawn(async move |this, cx| {
                    if let Ok(patch) = task.await {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(mode) = &mut this.conflicts {
                                mode.commit_patch_cache.insert(sha, patch);
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
            }
        } else if matches!(mode.state.operation, ConflictOperation::Merge { .. })
            && let Some(path) = mode
                .active_item
                .as_ref()
                .map(|i| i.path().to_string())
                .or_else(|| mode.selected_file.clone())
            && !mode.merge_commits_cache.contains_key(&path)
        {
            let path_bg = path.clone();
            let task =
                cx.background_spawn(async move { conflicts::merge_file_commits(&root, &path_bg) });
            cx.spawn(async move |this, cx| {
                let summaries = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(mode) = &mut this.conflicts {
                        mode.merge_commits_cache.insert(path, summaries);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn load_applied_commit_patch(&mut self, sha: String, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        mode.inspecting_applied = Some(sha.clone());
        if mode.commit_patch_cache.contains_key(&sha) {
            cx.notify();
            return;
        }
        let root = mode.state.root.clone();
        let sha_bg = sha.clone();
        let task =
            cx.background_spawn(async move { conflicts::original_commit_patch(&root, &sha_bg) });
        cx.spawn(async move |this, cx| {
            if let Ok(patch) = task.await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(mode) = &mut this.conflicts {
                        mode.commit_patch_cache.insert(sha, patch);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn load_result_diff_preview(&mut self, cx: &mut Context<Self>) {
        let Some((root, buffered)) = self.conflicts.as_ref().map(|mode| {
            let diff = self.state.read(cx);
            (
                mode.state.root.clone(),
                mode.collect_buffered_resolutions(diff),
            )
        }) else {
            return;
        };
        let task = cx.background_spawn(async move {
            conflicts::preview_commit_diff(&root, &buffered.text_files, &buffered.special_files)
        });
        cx.spawn(async move |this, cx| {
            let preview = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(mode) = &mut this.conflicts {
                    mode.result_diff_preview = Some(preview);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Moves focus to the next (`forward == true`) or previous conflict item across all files
    /// (including special conflicts). When `unresolved_only` is true, skips already-decided items.
    pub fn conflict_step(&mut self, forward: bool, unresolved_only: bool, cx: &mut Context<Self>) {
        let diff = self.state.read(cx);
        let Some(mode) = &self.conflicts else {
            return;
        };
        let all = mode.all_items();
        if all.is_empty() {
            return;
        }
        let candidates: Vec<ConflictItem> = if unresolved_only {
            all.iter()
                .filter(|item| !mode.is_item_resolved(item, diff))
                .cloned()
                .collect()
        } else {
            all
        };
        if candidates.is_empty() {
            if let Some(mode) = &mut self.conflicts {
                mode.commit_ready_screen = true;
            }
            cx.notify();
            return;
        }
        let target = match &mode.active_item {
            Some(current) if !mode.commit_ready_screen => {
                match candidates.iter().position(|h| h == current) {
                    Some(pos) if forward => candidates[(pos + 1) % candidates.len()].clone(),
                    Some(pos) => {
                        candidates[(pos + candidates.len() - 1) % candidates.len()].clone()
                    }
                    None if forward => candidates[0].clone(),
                    None => candidates[candidates.len() - 1].clone(),
                }
            }
            _ if forward => candidates[0].clone(),
            _ => candidates[candidates.len() - 1].clone(),
        };
        self.focus_conflict_item(target, cx);
    }

    /// Toggles the sticky common Base (3-way ancestor) visibility in the focused view (`b`).
    pub fn conflict_toggle_base(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        mode.show_base = !mode.show_base;
        let show = mode.show_base;
        crate::restore::set_conflict_show_base(show, cx);
        cx.notify();
    }

    /// Toggles between Focused conflict-by-conflict view and Full File `Diff` view (`v`).
    pub fn conflict_toggle_view(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        if mode.ready_to_push.is_some() {
            return;
        }
        mode.file_view = !mode.file_view;
        let file_view = mode.file_view;
        let focus = mode.focused_hunk.clone();
        crate::restore::set_conflict_file_view(file_view, cx);
        if file_view && let Some((path, ix)) = focus {
            self.merge_scroll_to(&path, ix);
            self.state
                .update(cx, |diff, cx| diff.scroll_to_conflict(&path, ix, cx));
        }
        cx.notify();
    }

    /// Sets Focused (`false`) or File (`true`) view explicitly from the segmented control.
    fn conflict_set_file_view(&mut self, file_view: bool, cx: &mut Context<Self>) {
        if self
            .conflicts
            .as_ref()
            .is_some_and(|mode| mode.file_view != file_view)
        {
            self.conflict_toggle_view(cx);
        }
    }

    /// Toggles the Original Commit Diff (for rebase/cherry-pick/revert) or Merge Commits drawer (`o`).
    pub fn conflict_toggle_commit_context(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        if mode.ready_to_push.is_some() {
            return;
        }
        mode.show_commit_context = !mode.show_commit_context;
        let show = mode.show_commit_context;
        if show {
            self.load_commit_context_data(cx);
        }
        cx.notify();
    }

    /// Applies `resolution` (or clears it with `None`) to the currently active conflict item
    /// (text hunk or special file conflict), then auto-advances to the next unresolved conflict.
    pub fn conflict_choose(
        &mut self,
        resolution: Option<DiffConflictResolution>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self
            .conflicts
            .as_ref()
            .and_then(|mode| mode.active_item.clone())
        else {
            return;
        };
        match item {
            ConflictItem::Hunk { path, hunk_ix } => {
                self.conflict_choose_hunk(path, hunk_ix, resolution, window, cx);
            }
            ConflictItem::Special { path } => {
                let kind = self
                    .conflicts
                    .as_ref()
                    .and_then(|m| m.state.file(&path))
                    .map(|f| f.kind.clone());
                let mapped = match (kind, resolution) {
                    (_, None) => {
                        self.conflict_choose_special(path, None, window, cx);
                        return;
                    }
                    (
                        Some(UnmergedKind::ModifyDelete { .. }),
                        Some(DiffConflictResolution::Current),
                    ) => Some(SpecialResolution::KeepFile),
                    (
                        Some(UnmergedKind::ModifyDelete { .. }),
                        Some(DiffConflictResolution::Incoming),
                    ) => Some(SpecialResolution::DeleteFile),
                    (Some(UnmergedKind::BothDeleted), Some(DiffConflictResolution::Current)) => {
                        Some(SpecialResolution::DeleteFile)
                    }
                    (Some(UnmergedKind::Binary), Some(DiffConflictResolution::Current)) => {
                        Some(SpecialResolution::KeepCurrent)
                    }
                    (Some(UnmergedKind::Binary), Some(DiffConflictResolution::Incoming)) => {
                        Some(SpecialResolution::KeepIncoming)
                    }
                    _ => None,
                };
                if let Some(special) = mapped {
                    self.conflict_choose_special(path, Some(special), window, cx);
                }
            }
        }
    }

    /// Ensures `self.state` (`DiffState`) still holds the parsed conflicted files matching
    /// `self.conflicts`, rebuilding it if anything ever replaced `DiffState` underneath.
    fn ensure_conflict_diff_loaded(&mut self, cx: &mut Context<Self>) {
        let needs_reload = self.conflicts.as_ref().is_some_and(|mode| {
            let diff = self.state.read(cx);
            mode.state.files.iter().any(|file| {
                file.kind == UnmergedKind::Content
                    && !file.hunks.is_empty()
                    && !diff.files().iter().any(|df| {
                        df.path().as_str() == file.path && df.conflicts().len() == file.hunks.len()
                    })
            })
        });
        if needs_reload && let Some(mode) = &self.conflicts {
            let diff_files = build_diff_files(&mode.state);
            self.state
                .update(cx, |diff, cx| diff.set_files(diff_files, cx));
        }
    }

    fn conflict_choose_hunk(
        &mut self,
        path: String,
        ix: usize,
        resolution: Option<DiffConflictResolution>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resolve_hunk(path, ix, resolution, true, window, cx);
    }

    /// Pushes a side into the focused conflict's Result from its gutter arrow. Unlike the keys, it stays
    /// on the conflict, so the other side can be pushed in after it, as in JetBrains' merge.
    fn conflict_push_side(
        &mut self,
        path: String,
        ix: usize,
        resolution: DiffConflictResolution,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resolve_hunk(path, ix, Some(resolution), false, window, cx);
    }

    fn resolve_hunk(
        &mut self,
        path: String,
        ix: usize,
        resolution: Option<DiffConflictResolution>,
        advance: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_conflict_diff_loaded(cx);
        let previous = self.state.read(cx).conflict_resolution(&path, ix);
        let previous_custom = self.state.read(cx).custom_resolution(&path, ix).cloned();
        let sides = self.conflicts.as_ref().map(|m| m.state.sides.clone());
        self.state.update(cx, |diff, cx| {
            diff.resolve_conflict(&path, ix, resolution, cx);
        });
        self.on_conflict_resolved(path.clone(), ix, cx);
        if let Some(res) = resolution {
            if advance {
                self.advance_after_decision(cx);
            }
            let label = match (res, sides.as_ref()) {
                (DiffConflictResolution::Current, Some(s)) => {
                    t!("Kept %{side}", side = s.current_title)
                }
                (DiffConflictResolution::Incoming, Some(s)) => {
                    t!("Kept %{side}", side = s.incoming_title)
                }
                (DiffConflictResolution::Both, _) => t!("Kept both changes"),
                (DiffConflictResolution::Custom, _) => t!("Applied edited resolution"),
                _ => t!("Resolved conflict"),
            }
            .into_owned();
            let view = cx.entity().downgrade();
            Toast::new(label)
                .key("conflict-hunk")
                .undo(move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.state.update(cx, |diff, cx| {
                            if previous == Some(DiffConflictResolution::Custom) {
                                if let Some(text) = previous_custom.clone() {
                                    diff.resolve_conflict_custom(&path, ix, text, cx);
                                }
                            } else {
                                diff.resolve_conflict(&path, ix, previous, cx);
                            }
                        });
                        this.on_conflict_resolved(path.clone(), ix, cx);
                        this.focus_conflict_item(
                            ConflictItem::Hunk {
                                path: path.clone(),
                                hunk_ix: ix,
                            },
                            cx,
                        );
                    });
                })
                .show(window, cx);
        }
    }

    /// Buffers a resolution for a special file (`ModifyDelete`, `BothDeleted`, `Binary`) in memory,
    /// reversible until `Apply Commit & Continue` (`⌘↩`) or early staging (`⌘S`), then auto-advances.
    pub(crate) fn conflict_choose_special(
        &mut self,
        path: String,
        resolution: Option<SpecialResolution>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        let previous = mode.special_resolutions.get(&path).copied();
        let sides = mode.state.sides.clone();
        match resolution {
            Some(res) => {
                mode.special_resolutions.insert(path.clone(), res);
            }
            None => {
                mode.special_resolutions.remove(&path);
            }
        }
        mode.result_diff_preview = None;
        if let Some(res) = resolution {
            self.advance_after_decision(cx);
            let label = format!(
                "{} — {}",
                short_special_label(res, &sides),
                path.rsplit_once('/').map_or(path.as_str(), |(_, n)| n)
            );
            let view = cx.entity().downgrade();
            Toast::new(label)
                .key("conflict-hunk")
                .undo(move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(mode) = &mut this.conflicts {
                            match previous {
                                Some(prev) => {
                                    mode.special_resolutions.insert(path.clone(), prev);
                                }
                                None => {
                                    mode.special_resolutions.remove(&path);
                                }
                            }
                            mode.result_diff_preview = None;
                        }
                        this.focus_conflict_item(ConflictItem::Special { path: path.clone() }, cx);
                    });
                })
                .show(window, cx);
        }
        cx.notify();
    }

    /// Opens the inline custom editor for `(path, ix)`, or for the focused hunk when `target` is `None`.
    pub fn conflict_start_edit(
        &mut self,
        target: Option<(String, usize)>,
        prefill: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, ix)) = target.or_else(|| {
            self.conflicts
                .as_ref()
                .and_then(|mode| mode.focused_hunk.clone())
        }) else {
            return;
        };
        let initial = prefill.unwrap_or_else(|| {
            if let Some(custom) = self.state.read(cx).custom_resolution(&path, ix) {
                return custom.to_string();
            }
            let Some(mode) = &self.conflicts else {
                return String::new();
            };
            let Some(hunk) = mode.state.file(&path).and_then(|f| f.hunks.get(ix)) else {
                return String::new();
            };
            match self.state.read(cx).conflict_resolution(&path, ix) {
                Some(DiffConflictResolution::Current) => hunk.current.clone(),
                Some(DiffConflictResolution::Incoming) => hunk.incoming.clone(),
                // Unresolved, the Result shows the base, so writing it starts there, as JetBrains' does.
                None => hunk
                    .base
                    .clone()
                    .unwrap_or_else(|| format!("{}{}", hunk.current, hunk.incoming)),
                Some(DiffConflictResolution::Both) => format!("{}{}", hunk.current, hunk.incoming),
                _ => hunk.current.clone(),
            }
        });
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 16)
                .placeholder(t!("Edit the resolved code for this conflict…").into_owned())
        });
        input.update(cx, |input, cx| input.set_value(initial, window, cx));
        let typed = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter {
                secondary: true, ..
            } = event
            {
                this.conflict_apply_edit(window, cx);
            }
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        if let Some(mode) = &mut self.conflicts {
            mode.commit_ready_screen = false;
            mode.active_item = Some(ConflictItem::Hunk {
                path: path.clone(),
                hunk_ix: ix,
            });
            mode.focused_hunk = Some((path.clone(), ix));
            mode.selected_file = Some(path.clone());
            mode.editing = Some(EditingConflict {
                path: path.clone(),
                hunk_ix: ix,
                input,
                warning: None,
                _typed: typed,
            });
        }
        self.merge_scroll_to(&path, ix);
        self.state
            .update(cx, |diff, cx| diff.scroll_to_conflict(&path, ix, cx));
        cx.notify();
    }

    /// Applies the inline custom editor's text to its conflict hunk and auto-advances.
    pub fn conflict_apply_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .conflicts
            .as_ref()
            .is_some_and(|mode| mode.editing.is_none() && mode.editing_message)
        {
            if let Some(mode) = &mut self.conflicts {
                mode.editing_message = false;
            }
            self.state.focus_handle(cx).focus(window, cx);
            cx.notify();
            return;
        }
        let Some((path, ix, raw)) = self.conflicts.as_ref().and_then(|mode| {
            let edit = mode.editing.as_ref()?;
            Some((
                edit.path.clone(),
                edit.hunk_ix,
                edit.input.read(cx).value().to_string(),
            ))
        }) else {
            return;
        };
        if conflicts::has_conflict_markers(&raw) {
            if let Some(edit) = self.conflicts.as_mut().and_then(|m| m.editing.as_mut()) {
                edit.warning = Some(
                    t!(
                        "Remove the remaining conflict markers (<<<<<<< / >>>>>>>) before applying."
                    )
                    .into_owned(),
                );
            }
            cx.notify();
            return;
        }
        let previous = self.state.read(cx).conflict_resolution(&path, ix);
        let previous_custom = self.state.read(cx).custom_resolution(&path, ix).cloned();
        let sample = self
            .conflicts
            .as_ref()
            .and_then(|m| m.state.file(&path))
            .and_then(|f| f.text.as_deref())
            .unwrap_or("");
        let normalized = normalize_custom_resolution(&raw, sample);
        self.ensure_conflict_diff_loaded(cx);
        self.state.update(cx, |diff, cx| {
            diff.resolve_conflict_custom(&path, ix, normalized, cx);
        });
        if let Some(mode) = &mut self.conflicts {
            mode.editing = None;
        }
        self.on_conflict_resolved(path.clone(), ix, cx);
        self.advance_after_decision(cx);
        self.state.focus_handle(cx).focus(window, cx);
        let view = cx.entity().downgrade();
        Toast::new(t!("Applied edited resolution").into_owned())
            .key("conflict-hunk")
            .undo(move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.state.update(cx, |diff, cx| {
                        if previous == Some(DiffConflictResolution::Custom) {
                            if let Some(text) = previous_custom.clone() {
                                diff.resolve_conflict_custom(&path, ix, text, cx);
                            }
                        } else {
                            diff.resolve_conflict(&path, ix, previous, cx);
                        }
                    });
                    this.on_conflict_resolved(path.clone(), ix, cx);
                    this.focus_conflict_item(
                        ConflictItem::Hunk {
                            path: path.clone(),
                            hunk_ix: ix,
                        },
                        cx,
                    );
                });
            })
            .show(window, cx);
    }

    /// Cancels the inline custom conflict editor, commit message editor, or proposal interrogation input.
    pub fn conflict_cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mode) = &mut self.conflicts {
            mode.editing = None;
            mode.editing_message = false;
            mode.interrogating = None;
        }
        self.state.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Toggles the step-by-step Agent Plan flow (`p`) showing all proposals connected downward.
    pub fn conflict_toggle_plan(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        if mode.plan_screen {
            mode.plan_screen = false;
            mode.interrogating = None;
        } else {
            mode.plan_screen = true;
            mode.file_view = false;
            mode.commit_ready_screen = false;
            mode.inspecting_applied = None;
            mode.editing = None;
        }
        cx.notify();
    }

    /// Applies every active Agent proposal for the current commit in one batch, with a single
    /// Undo toast, then moves straight to Commit Ready (if all conflicts are now covered) or to
    /// the first remaining unresolved conflict.
    pub fn conflict_apply_all_proposals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active: Vec<(ConflictItem, ConflictProposal, String)> = self
            .conflicts
            .as_ref()
            .map(|mode| {
                mode.active_proposals()
                    .into_iter()
                    .map(|(item, prop)| {
                        let sample = mode
                            .state
                            .file(item.path())
                            .and_then(|f| f.text.as_deref())
                            .unwrap_or("")
                            .to_string();
                        (item, prop, sample)
                    })
                    .collect()
            })
            .unwrap_or_default();

        if active.is_empty() {
            Toast::new(t!("No agent proposals to apply for this commit.").into_owned())
                .key("conflict-hunk")
                .show(window, cx);
            return;
        }

        // Snapshot previous state so one Undo restores every applied conflict cleanly.
        let mut prev_hunks: Vec<(
            String,
            usize,
            Option<DiffConflictResolution>,
            Option<SharedString>,
        )> = Vec::new();
        let mut prev_specials: Vec<(String, Option<SpecialResolution>)> = Vec::new();
        let mut applied_count = 0usize;
        let mut applied_ids = Vec::new();

        // Guard against any external DiffState reset before applying hunk resolutions.
        self.ensure_conflict_diff_loaded(cx);

        for (item, proposal, sample) in active {
            match item {
                ConflictItem::Hunk { path, hunk_ix } => {
                    let prev_res = self.state.read(cx).conflict_resolution(&path, hunk_ix);
                    let prev_custom = self
                        .state
                        .read(cx)
                        .custom_resolution(&path, hunk_ix)
                        .cloned();
                    let applied = match proposal.choice {
                        ProposalChoice::Current => {
                            self.state.update(cx, |diff, cx| {
                                diff.resolve_conflict(
                                    &path,
                                    hunk_ix,
                                    Some(DiffConflictResolution::Current),
                                    cx,
                                );
                            });
                            true
                        }
                        ProposalChoice::Incoming => {
                            self.state.update(cx, |diff, cx| {
                                diff.resolve_conflict(
                                    &path,
                                    hunk_ix,
                                    Some(DiffConflictResolution::Incoming),
                                    cx,
                                );
                            });
                            true
                        }
                        ProposalChoice::Both => {
                            self.state.update(cx, |diff, cx| {
                                diff.resolve_conflict(
                                    &path,
                                    hunk_ix,
                                    Some(DiffConflictResolution::Both),
                                    cx,
                                );
                            });
                            true
                        }
                        ProposalChoice::Custom => {
                            let text = normalize_custom_resolution(
                                proposal.code.as_deref().unwrap_or(""),
                                &sample,
                            );
                            self.state.update(cx, |diff, cx| {
                                diff.resolve_conflict_custom(&path, hunk_ix, text, cx);
                            });
                            true
                        }
                        ProposalChoice::KeepFile | ProposalChoice::DeleteFile => false,
                    };
                    if applied
                        && self
                            .state
                            .read(cx)
                            .conflict_resolution(&path, hunk_ix)
                            .is_some()
                    {
                        prev_hunks.push((path.clone(), hunk_ix, prev_res, prev_custom));
                        if let Some(mode) = &mut self.conflicts {
                            mode.dirty_files.insert(path);
                        }
                        applied_ids.push(proposal.id);
                        applied_count += 1;
                    }
                }
                ConflictItem::Special { path } => {
                    let mapped = match proposal.choice {
                        ProposalChoice::KeepFile => Some(SpecialResolution::KeepFile),
                        ProposalChoice::DeleteFile => Some(SpecialResolution::DeleteFile),
                        ProposalChoice::Current => Some(SpecialResolution::KeepCurrent),
                        ProposalChoice::Incoming => Some(SpecialResolution::KeepIncoming),
                        _ => None,
                    };
                    if let Some(res) = mapped
                        && let Some(mode) = &mut self.conflicts
                    {
                        let prev = mode.special_resolutions.insert(path.clone(), res);
                        prev_specials.push((path, prev));
                        applied_ids.push(proposal.id);
                        applied_count += 1;
                    }
                }
            }
        }

        for id in &applied_ids {
            self.queue.read(cx).dismiss_conflict_proposal(*id, cx);
        }
        if let Some(mode) = &mut self.conflicts {
            mode.proposals.retain(|p| !applied_ids.contains(&p.id));
            mode.interrogating = None;
            mode.plan_screen = false;
            mode.result_diff_preview = None;
        }

        // Advance either straight to Commit Ready (all done!) or to the first uncovered conflict.
        let diff = self.state.read(cx);
        let all_done = self
            .conflicts
            .as_ref()
            .is_some_and(|mode| mode.all_resolved(diff));
        let remaining_unresolved = self.conflicts.as_ref().map_or(0, |mode| {
            mode.all_items()
                .iter()
                .filter(|item| !mode.is_item_resolved(item, diff))
                .count()
        });
        if all_done {
            if let Some(mode) = &mut self.conflicts {
                mode.commit_ready_screen = true;
            }
            self.load_result_diff_preview(cx);
        } else {
            let first_unresolved = self.conflicts.as_ref().and_then(|mode| {
                mode.all_items()
                    .into_iter()
                    .find(|item| !mode.is_item_resolved(item, diff))
            });
            if let Some(item) = first_unresolved {
                self.focus_conflict_item(item, cx);
            }
        }

        let label = if remaining_unresolved > 0 {
            if applied_count == 1 {
                t!(
                    "Applied 1 proposal — %{left} conflict left",
                    left = remaining_unresolved
                )
                .into_owned()
            } else {
                t!(
                    "Applied %{count} proposals — %{left} left",
                    count = applied_count,
                    left = remaining_unresolved
                )
                .into_owned()
            }
        } else if applied_count == 1 {
            t!("Applied 1 agent proposal — ready to apply commit").into_owned()
        } else {
            t!(
                "Applied %{count} agent proposals — ready to apply commit",
                count = applied_count
            )
            .into_owned()
        };
        let view = cx.entity().downgrade();
        Toast::new(label)
            .key("conflict-hunk")
            .undo(move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.state.update(cx, |diff, cx| {
                        for (path, ix, prev_res, prev_custom) in &prev_hunks {
                            if *prev_res == Some(DiffConflictResolution::Custom) {
                                if let Some(text) = prev_custom {
                                    diff.resolve_conflict_custom(path, *ix, text.clone(), cx);
                                }
                            } else {
                                diff.resolve_conflict(path, *ix, *prev_res, cx);
                            }
                        }
                    });
                    if let Some(mode) = &mut this.conflicts {
                        for (path, prev) in &prev_specials {
                            match prev {
                                Some(res) => {
                                    mode.special_resolutions.insert(path.clone(), *res);
                                }
                                None => {
                                    mode.special_resolutions.remove(path);
                                }
                            }
                        }
                        mode.commit_ready_screen = false;
                        mode.result_diff_preview = None;
                    }
                    cx.notify();
                });
            })
            .show(window, cx);
        cx.notify();
    }

    fn conflict_dismiss_all_proposals(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self
            .conflicts
            .as_ref()
            .map(|mode| {
                mode.active_proposals()
                    .into_iter()
                    .map(|(_, p)| p.id)
                    .collect()
            })
            .unwrap_or_default();
        for id in &ids {
            self.queue.read(cx).dismiss_conflict_proposal(*id, cx);
        }
        if let Some(mode) = &mut self.conflicts {
            mode.proposals.retain(|p| !ids.contains(&p.id));
            mode.plan_screen = false;
            mode.interrogating = None;
        }
        cx.notify();
    }

    /// Applies one proposal while staying on the Agent Plan view unless every conflict in the
    /// commit is now resolved (in which case it advances to Commit Ready).
    fn conflict_apply_proposal_from_plan(
        &mut self,
        item: ConflictItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            ConflictItem::Hunk { path, hunk_ix } => {
                self.conflict_apply_proposal(Some((path, hunk_ix)), window, cx);
            }
            ConflictItem::Special { path } => {
                self.conflict_apply_special_proposal(path, window, cx);
            }
        }
        let diff = self.state.read(cx);
        let stay_on_plan = self
            .conflicts
            .as_ref()
            .is_some_and(|mode| !mode.all_resolved(diff) && !mode.active_proposals().is_empty());
        if stay_on_plan && let Some(mode) = &mut self.conflicts {
            mode.plan_screen = true;
            mode.commit_ready_screen = false;
        }
        cx.notify();
    }

    /// Opens an inline interrogation box on a proposal card so the user can question the Agent
    /// about that specific resolution.
    fn conflict_start_interrogate(
        &mut self,
        proposal_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.conflict_start_prompt(
            PromptTarget::Proposal(proposal_id),
            t!("Ask the agent about this proposal…").into_owned(),
            window,
            cx,
        );
    }

    /// Opens an inline guidance box on a `Needs your decision` card in the Agent Plan so the user
    /// can tell the Agent their behavioral preference and have it post a proposal in place.
    fn conflict_start_guide_item(
        &mut self,
        item: ConflictItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.conflict_start_prompt(
            PromptTarget::Item(item),
            t!("Tell the agent how to resolve this (e.g. keep 250ms and 16 workers)…").into_owned(),
            window,
            cx,
        );
    }

    fn conflict_start_prompt(
        &mut self,
        target: PromptTarget,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let already = self
            .conflicts
            .as_ref()
            .and_then(|m| m.interrogating.as_ref())
            .is_some_and(|i| i.target == target);
        if already {
            if let Some(mode) = &mut self.conflicts {
                mode.interrogating = None;
            }
            self.state.focus_handle(cx).focus(window, cx);
            cx.notify();
            return;
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 5)
                .submit_on_enter(true)
                .placeholder(placeholder)
        });
        let typed = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.conflict_send_interrogation(window, cx);
            }
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        if let Some(mode) = &mut self.conflicts {
            mode.interrogating = Some(PromptingAgent {
                target,
                input,
                _typed: typed,
            });
        }
        cx.notify();
    }

    /// Resolves an undecided conflict directly from the Agent Plan, staying on the plan until
    /// every conflict in the commit is resolved (when it advances to Commit Ready).
    fn conflict_choose_from_plan(
        &mut self,
        item: ConflictItem,
        resolution: DiffConflictResolution,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            ConflictItem::Hunk { path, hunk_ix } => {
                self.conflict_choose_hunk(path, hunk_ix, Some(resolution), window, cx);
            }
            ConflictItem::Special { path } => {
                let kind = self
                    .conflicts
                    .as_ref()
                    .and_then(|m| m.state.file(&path))
                    .map(|f| f.kind.clone());
                let mapped = match (kind, resolution) {
                    (Some(UnmergedKind::ModifyDelete { .. }), DiffConflictResolution::Current) => {
                        Some(SpecialResolution::KeepFile)
                    }
                    (Some(UnmergedKind::ModifyDelete { .. }), DiffConflictResolution::Incoming) => {
                        Some(SpecialResolution::DeleteFile)
                    }
                    (Some(UnmergedKind::BothDeleted), DiffConflictResolution::Current) => {
                        Some(SpecialResolution::DeleteFile)
                    }
                    (Some(UnmergedKind::Binary), DiffConflictResolution::Current) => {
                        Some(SpecialResolution::KeepCurrent)
                    }
                    (Some(UnmergedKind::Binary), DiffConflictResolution::Incoming) => {
                        Some(SpecialResolution::KeepIncoming)
                    }
                    _ => None,
                };
                if let Some(special) = mapped {
                    self.conflict_choose_special(path, Some(special), window, cx);
                }
            }
        }
        let diff = self.state.read(cx);
        let stay_on_plan = self
            .conflicts
            .as_ref()
            .is_some_and(|mode| !mode.all_resolved(diff));
        if stay_on_plan && let Some(mode) = &mut self.conflicts {
            mode.plan_screen = true;
            mode.commit_ready_screen = false;
        }
        cx.notify();
    }

    /// Sends the user's inline question or decision guidance to the Agent panel.
    fn conflict_send_interrogation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path_label, message)) = self.conflicts.as_ref().and_then(|mode| {
            let inter = mode.interrogating.as_ref()?;
            let text = inter.input.read(cx).value().trim().to_string();
            if text.is_empty() {
                return None;
            }
            let target = self.conflict_agent_target();
            let worktree = mode.state.root.display();
            match &inter.target {
                PromptTarget::Proposal(id) => {
                    let proposal = mode.proposals.iter().find(|p| p.id == *id)?;
                    let code_block = proposal
                        .code
                        .as_deref()
                        .map(|c| {
                            format!("\nProposed code:\n```\n{}\n```\n", c.trim_end_matches('\n'))
                        })
                        .unwrap_or_default();
                    let msg = format!(
                        "Question about your conflict proposal #{} for `{}` (hunk #{}) in `{target}` (worktree `{worktree}`):\n\
                         Proposed choice: `{}`\n\
                         Your rationale: {}{code_block}\n\
                         My question: {text}\n\n\
                         Answer directly. If this changes your recommendation, call `propose_resolution` again to update the proposal in place.",
                        proposal.id,
                        proposal.path,
                        proposal.hunk_index,
                        proposal.choice.key(),
                        proposal.rationale,
                    );
                    Some((proposal.path.clone(), msg))
                }
                PromptTarget::Item(ConflictItem::Hunk { path, hunk_ix }) => {
                    let file = mode.state.file(path)?;
                    let hunk = file.hunks.get(*hunk_ix)?;
                    let base_section = hunk
                        .base
                        .as_deref()
                        .map(|b| {
                            format!(
                                "Base (common ancestor):\n```\n{}\n```\n\n",
                                b.trim_end_matches('\n')
                            )
                        })
                        .unwrap_or_default();
                    let msg = format!(
                        "Guidance for conflict hunk #{} in `{}` (lines {}-{}) of `{target}` (worktree `{worktree}`):\n\n\
                         Current ({}):\n```\n{}\n```\n\n\
                         {base_section}\
                         Incoming ({}):\n```\n{}\n```\n\n\
                         My decision: {text}\n\n\
                         Write the exact resolved code following my decision and call `propose_resolution` for this hunk so I can apply it in Red Pen.",
                        hunk.index,
                        file.path,
                        hunk.start_line,
                        hunk.end_line.saturating_sub(1),
                        mode.state.sides.current_title,
                        hunk.current.trim_end_matches('\n'),
                        mode.state.sides.incoming_title,
                        hunk.incoming.trim_end_matches('\n'),
                    );
                    Some((file.path.clone(), msg))
                }
                PromptTarget::Item(ConflictItem::Special { path }) => {
                    let file = mode.state.file(path)?;
                    let msg = format!(
                        "Guidance for file-level conflict `{}` ({:?}) in `{target}` (worktree `{worktree}`):\n\n\
                         My decision: {text}\n\n\
                         Call `propose_resolution` (hunk_index 0) following my decision so I can apply it in Red Pen.",
                        file.path, file.kind,
                    );
                    Some((file.path.clone(), msg))
                }
            }
        }) else {
            return;
        };
        if let Some(mode) = &mut self.conflicts {
            mode.interrogating = None;
        }
        self.state.focus_handle(cx).focus(window, cx);
        cx.emit(Replied {
            pull: self.conflict_topic(),
            message,
            show_panel: true,
        });
        Toast::new(t!("Sent guidance to Agent for %{path}", path = path_label).into_owned())
            .key("conflict-ask")
            .show(window, cx);
        cx.notify();
    }

    /// Opens the optional commit message editor on the Commit Ready checkpoint.
    fn conflict_toggle_message_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        if mode.editing_message {
            mode.editing_message = false;
            self.state.focus_handle(cx).focus(window, cx);
            cx.notify();
            return;
        }
        if mode.message_input.is_none() {
            let initial = mode.state.commit_message.clone().unwrap_or_default();
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 10)
                    .placeholder(t!("Commit message…").into_owned())
            });
            input.update(cx, |input, cx| input.set_value(initial, window, cx));
            mode.message_input = Some(input);
        }
        if let Some(input) = &mode.message_input {
            input.read(cx).focus_handle(cx).focus(window, cx);
        }
        mode.editing_message = true;
        cx.notify();
    }

    /// Applies the active Agent proposal on `(path, ix)` (or the active conflict item when `None`).
    pub fn conflict_apply_proposal(
        &mut self,
        target: Option<(String, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target.is_none()
            && let Some(ConflictItem::Special { path }) = self
                .conflicts
                .as_ref()
                .and_then(|mode| mode.active_item.clone())
        {
            self.conflict_apply_special_proposal(path, window, cx);
            return;
        }
        let Some((path, ix)) = target.or_else(|| {
            self.conflicts
                .as_ref()
                .and_then(|mode| mode.focused_hunk.clone())
        }) else {
            return;
        };
        let Some((proposal, sample)) = self.conflicts.as_ref().and_then(|mode| {
            let p = mode.proposal_for(&path, ix)?.clone();
            let sample = mode
                .state
                .file(&path)
                .and_then(|f| f.text.as_deref())
                .unwrap_or("")
                .to_string();
            Some((p, sample))
        }) else {
            return;
        };
        let previous = self.state.read(cx).conflict_resolution(&path, ix);
        let previous_custom = self.state.read(cx).custom_resolution(&path, ix).cloned();
        self.ensure_conflict_diff_loaded(cx);
        match proposal.choice {
            ProposalChoice::Current => {
                self.state.update(cx, |diff, cx| {
                    diff.resolve_conflict(&path, ix, Some(DiffConflictResolution::Current), cx);
                });
            }
            ProposalChoice::Incoming => {
                self.state.update(cx, |diff, cx| {
                    diff.resolve_conflict(&path, ix, Some(DiffConflictResolution::Incoming), cx);
                });
            }
            ProposalChoice::Both => {
                self.state.update(cx, |diff, cx| {
                    diff.resolve_conflict(&path, ix, Some(DiffConflictResolution::Both), cx);
                });
            }
            ProposalChoice::Custom => {
                let text =
                    normalize_custom_resolution(proposal.code.as_deref().unwrap_or(""), &sample);
                self.state.update(cx, |diff, cx| {
                    diff.resolve_conflict_custom(&path, ix, text, cx);
                });
            }
            ProposalChoice::KeepFile | ProposalChoice::DeleteFile => return,
        }
        self.queue
            .read(cx)
            .dismiss_conflict_proposal(proposal.id, cx);
        if let Some(mode) = &mut self.conflicts {
            mode.proposals.retain(|p| p.id != proposal.id);
        }
        self.on_conflict_resolved(path.clone(), ix, cx);
        self.advance_after_decision(cx);
        let view = cx.entity().downgrade();
        Toast::new(t!("Applied %{by}'s resolution", by = proposal.by).into_owned())
            .key("conflict-hunk")
            .undo(move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.state.update(cx, |diff, cx| {
                        if previous == Some(DiffConflictResolution::Custom) {
                            if let Some(text) = previous_custom.clone() {
                                diff.resolve_conflict_custom(&path, ix, text, cx);
                            }
                        } else {
                            diff.resolve_conflict(&path, ix, previous, cx);
                        }
                    });
                    this.on_conflict_resolved(path.clone(), ix, cx);
                    this.focus_conflict_item(
                        ConflictItem::Hunk {
                            path: path.clone(),
                            hunk_ix: ix,
                        },
                        cx,
                    );
                });
            })
            .show(window, cx);
    }

    fn conflict_apply_special_proposal(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proposal) = self
            .conflicts
            .as_ref()
            .and_then(|mode| mode.proposal_for_special(&path).cloned())
        else {
            return;
        };
        let mapped = match proposal.choice {
            ProposalChoice::KeepFile => SpecialResolution::KeepFile,
            ProposalChoice::DeleteFile => SpecialResolution::DeleteFile,
            ProposalChoice::Current => SpecialResolution::KeepCurrent,
            ProposalChoice::Incoming => SpecialResolution::KeepIncoming,
            _ => return,
        };
        self.queue
            .read(cx)
            .dismiss_conflict_proposal(proposal.id, cx);
        if let Some(mode) = &mut self.conflicts {
            mode.proposals.retain(|p| p.id != proposal.id);
        }
        self.conflict_choose_special(path, Some(mapped), window, cx);
    }

    /// Dismisses an Agent proposal by id.
    pub fn conflict_dismiss_proposal(&mut self, id: i64, cx: &mut Context<Self>) {
        self.queue.read(cx).dismiss_conflict_proposal(id, cx);
        if let Some(mode) = &mut self.conflicts {
            mode.proposals.retain(|p| p.id != id);
        }
        cx.notify();
    }

    /// Builds a message for the Agent panel about one conflict hunk.
    pub fn conflict_ask_hunk_prompt(&self, target: Option<(String, usize)>) -> Option<String> {
        let mode = self.conflicts.as_ref()?;
        let (path, ix) = target.or_else(|| mode.focused_hunk.clone())?;
        let file = mode.state.file(&path)?;
        let hunk = file.hunks.get(ix)?;
        let subject = self.conflict_agent_target();
        Some(ask_hunk_message(&subject, &mode.state, file, hunk))
    }

    /// Builds a message for the Agent panel about all remaining unresolved conflicts in this commit.
    pub fn conflict_ask_all_prompt(&self) -> Option<String> {
        let mode = self.conflicts.as_ref()?;
        let subject = self.conflict_agent_target();
        Some(ask_all_message(&subject, &mode.state))
    }

    fn conflict_agent_target(&self) -> String {
        if let Some(pull) = self.of_pull() {
            format!("{}#{}", pull.repo, pull.number)
        } else if let Some(mode) = &self.conflicts {
            mode.state.root.to_string_lossy().into_owned()
        } else {
            self.name().to_string()
        }
    }

    /// Writes and stages a single resolved file (or all buffered files when on Commit Ready)
    /// without continuing the commit—useful for running tests before committing.
    pub fn conflict_stage_file(
        &mut self,
        path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mode) = &self.conflicts else {
            return;
        };
        if mode.running.is_some() {
            return;
        }
        let diff = self.state.read(cx);
        // On the Commit Ready card (or when staging with no explicit path and everything is resolved),
        // write & stage all buffered files at once without continuing yet.
        if path.is_none() && (mode.commit_ready_screen || mode.all_resolved(diff)) {
            let buffered = mode.collect_buffered_resolutions(diff);
            let text_files = buffered.text_files;
            let special_files = buffered.special_files;
            if text_files.is_empty() && special_files.is_empty() {
                return;
            }
            let root = mode.state.root.clone();
            let staged_paths: Vec<String> = text_files
                .iter()
                .map(|(p, _)| p.clone())
                .chain(special_files.iter().map(|(p, _)| p.clone()))
                .collect();
            let task = cx.background_spawn(async move {
                conflicts::stage_all(&root, &text_files, &special_files)?;
                conflicts::detect(&root)
            });
            let run = cx.spawn_in(window, async move |this, cx| {
                let result = task.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(mode) = &mut this.conflicts {
                        mode.running = None;
                    }
                    match result {
                        Ok(Some(next)) => {
                            let count = staged_paths.len();
                            if let Some(mode) = &mut this.conflicts {
                                for p in &staged_paths {
                                    mode.dirty_files.remove(p);
                                    mode.special_resolutions.remove(p);
                                    if !mode.staged_files.contains(p) {
                                        mode.staged_files.push(p.clone());
                                    }
                                }
                                mode.refresh_from(next, &this.state, cx);
                            }
                            let msg = if count == 1 {
                                t!("Staged %{path}", path = staged_paths[0]).into_owned()
                            } else {
                                t!("Staged %{count} files", count = count).into_owned()
                            };
                            Toast::new(msg).key("conflict-stage").show(window, cx);
                        }
                        Ok(None) => this.finish_conflict_mode(window, cx),
                        Err(error) => {
                            Toast::error(format!("{error}"))
                                .key("conflict-stage")
                                .show(window, cx);
                        }
                    }
                    cx.notify();
                });
            });
            if let Some(mode) = &mut self.conflicts {
                mode.running = Some(run);
            }
            cx.notify();
            return;
        }

        let target_path = path.or_else(|| mode.stageable_file(diff));
        let Some(target_path) = target_path else {
            Toast::error(
                t!("Resolve every conflict in the file before saving and staging.").into_owned(),
            )
            .key("conflict-stage")
            .show(window, cx);
            return;
        };
        let root = mode.state.root.clone();
        if let Some(special) = mode.special_resolutions.get(&target_path).copied() {
            let staging_path = target_path.clone();
            let task = cx.background_spawn(async move {
                conflicts::resolve_special(&root, &staging_path, special)?;
                conflicts::detect(&root)
            });
            let run = cx.spawn_in(window, async move |this, cx| {
                let result = task.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(mode) = &mut this.conflicts {
                        mode.running = None;
                    }
                    match result {
                        Ok(Some(next)) => {
                            if let Some(mode) = &mut this.conflicts {
                                mode.special_resolutions.remove(&target_path);
                                if !mode.staged_files.contains(&target_path) {
                                    mode.staged_files.push(target_path.clone());
                                }
                                mode.refresh_from(next, &this.state, cx);
                            }
                            Toast::new(t!("Staged %{path}", path = target_path).into_owned())
                                .key("conflict-stage")
                                .show(window, cx);
                        }
                        Ok(None) => this.finish_conflict_mode(window, cx),
                        Err(error) => {
                            Toast::error(format!("{error}"))
                                .key("conflict-stage")
                                .show(window, cx);
                        }
                    }
                    cx.notify();
                });
            });
            if let Some(mode) = &mut self.conflicts {
                mode.running = Some(run);
            }
            cx.notify();
            return;
        }

        let Some(resolved) = diff.resolved_text(&target_path) else {
            Toast::error(
                t!("Resolve every conflict in the file before saving and staging.").into_owned(),
            )
            .key("conflict-stage")
            .show(window, cx);
            return;
        };
        if conflicts::has_conflict_markers(&resolved) {
            Toast::error(
                t!("Conflict markers remain in %{path}.", path = target_path).into_owned(),
            )
            .key("conflict-stage")
            .show(window, cx);
            return;
        }
        let staging_path = target_path.clone();
        let task = cx.background_spawn(async move {
            conflicts::write_and_stage(&root, &staging_path, &resolved)?;
            conflicts::detect(&root)
        });
        let run = cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(mode) = &mut this.conflicts {
                    mode.running = None;
                }
                match result {
                    Ok(Some(next)) => {
                        if let Some(mode) = &mut this.conflicts {
                            mode.dirty_files.remove(&target_path);
                            if !mode.staged_files.contains(&target_path) {
                                mode.staged_files.push(target_path.clone());
                            }
                            mode.refresh_from(next, &this.state, cx);
                        }
                        Toast::new(t!("Staged %{path}", path = target_path).into_owned())
                            .key("conflict-stage")
                            .show(window, cx);
                    }
                    Ok(None) => this.finish_conflict_mode(window, cx),
                    Err(error) => {
                        Toast::error(format!("{error}"))
                            .key("conflict-stage")
                            .show(window, cx);
                    }
                }
                cx.notify();
            });
        });
        if let Some(mode) = &mut self.conflicts {
            mode.running = Some(run);
        }
        cx.notify();
    }

    /// Writes and stages all buffered resolutions for the current commit, then runs
    /// `git merge/rebase/cherry-pick/revert --continue` (using any edited commit message).
    /// When on the Ready to Push screen, pushes the resolved branch instead.
    pub fn conflict_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = &self.conflicts else {
            return;
        };
        if mode.ready_to_push.is_some() {
            self.conflict_push_ready(window, cx);
            return;
        }
        if mode.running.is_some() {
            return;
        }
        if mode.empty_commit_pending && mode.state.operation.can_skip() {
            self.conflict_skip_commit(window, cx);
            return;
        }
        let diff = self.state.read(cx);
        if !mode.can_apply_commit(diff) {
            Toast::error(
                t!("Resolve every conflict in this commit before continuing.").into_owned(),
            )
            .key("conflict-continue")
            .show(window, cx);
            self.conflict_step(true, true, cx);
            return;
        }
        let root = mode.state.root.clone();
        let op = mode.state.operation.clone();
        let buffered = mode.collect_buffered_resolutions(diff);
        let text_files = buffered.text_files;
        let special_files = buffered.special_files;
        let edited_message = mode.message_input.as_ref().and_then(|input| {
            let val = input.read(cx).value().trim().to_string();
            let orig = mode.state.commit_message.as_deref().unwrap_or("").trim();
            (!val.is_empty() && val != orig).then_some(val)
        });
        let task = cx.background_spawn(async move {
            if text_files.is_empty() && special_files.is_empty() {
                conflicts::continue_operation_with_message(&root, &op, edited_message.as_deref())
            } else {
                conflicts::stage_and_continue(
                    &root,
                    &op,
                    &text_files,
                    &special_files,
                    edited_message.as_deref(),
                )
            }
        });
        let run = cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.handle_continue_result(result, window, cx);
            });
        });
        if let Some(mode) = &mut self.conflicts {
            mode.running = Some(run);
        }
        cx.notify();
    }

    /// Skips the current commit during a rebase, cherry-pick, or revert.
    pub fn conflict_skip_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, op)) = self.conflicts.as_ref().and_then(|mode| {
            if !mode.state.operation.can_skip() || mode.running.is_some() {
                return None;
            }
            Some((mode.state.root.clone(), mode.state.operation.clone()))
        }) else {
            return;
        };
        let task = cx.background_spawn(async move { conflicts::skip_operation(&root, &op) });
        let run = cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.handle_continue_result(result, window, cx);
            });
        });
        if let Some(mode) = &mut self.conflicts {
            mode.running = Some(run);
        }
        cx.notify();
    }

    fn handle_continue_result(
        &mut self,
        result: Result<ContinueOutcome, conflicts::ConflictError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(mode) = &mut self.conflicts {
            mode.running = None;
        }
        match result {
            Ok(ContinueOutcome::Done) => {
                self.finish_conflict_mode(window, cx);
            }
            Ok(ContinueOutcome::NextStep(next)) => {
                let count = next.total_conflicts();
                let notice = match (&next.operation, &next.stopped_commit) {
                    (
                        ConflictOperation::Rebase {
                            step: Some((cur, total)),
                            ..
                        },
                        Some(commit),
                    ) => t!(
                        "Commit %{cur} of %{total}: %{subject} (%{count} conflicts)",
                        cur = cur,
                        total = total,
                        subject = commit.subject,
                        count = count
                    )
                    .into_owned(),
                    (
                        ConflictOperation::Rebase {
                            step: Some((cur, total)),
                            ..
                        },
                        None,
                    ) => t!(
                        "Moved to commit %{cur} of %{total} — %{count} conflicts",
                        cur = cur,
                        total = total,
                        count = count
                    )
                    .into_owned(),
                    _ => t!(
                        "Next commit has %{count} conflicts to resolve",
                        count = count
                    )
                    .into_owned(),
                };
                if let Some(mode) = &mut self.conflicts {
                    mode.staged_files.clear();
                    mode.dirty_files.clear();
                    mode.special_resolutions.clear();
                    mode.context_extra.clear();
                    mode.editing = None;
                    mode.interrogating = None;
                    mode.editing_message = false;
                    mode.message_input = None;
                    mode.show_result_diff = false;
                    mode.result_diff_preview = None;
                    mode.empty_commit_pending = false;
                    mode.commit_ready_screen = false;
                    mode.plan_screen = false;
                    mode.inspecting_applied = None;
                    mode.refresh_from(next, &this_state_or_placeholder(&self.state), cx);
                }
                self.ensure_active_conflict_metadata(cx);
                self.maybe_auto_propose_commit(cx);
                Toast::new(notice).key("conflict-step").show(window, cx);
            }
            Ok(ContinueOutcome::EmptyCommit(empty_state)) => {
                if let Some(mode) = &mut self.conflicts {
                    mode.empty_commit_pending = true;
                    mode.commit_ready_screen = true;
                    mode.special_resolutions.clear();
                    mode.dirty_files.clear();
                    mode.refresh_from(empty_state, &this_state_or_placeholder(&self.state), cx);
                }
                Toast::new(
                    t!("This commit's changes are already on the target branch — you can skip it.")
                        .into_owned(),
                )
                .key("conflict-step")
                .show(window, cx);
            }
            Err(error) => {
                Toast::error(format!("{error}"))
                    .key("conflict-continue")
                    .show(window, cx);
            }
        }
        cx.notify();
    }

    /// Prompts to abort the active merge/rebase/cherry-pick/revert and rolls back on confirmation.
    pub fn conflict_abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, branch, op, session)) = self.conflicts.as_ref().and_then(|mode| {
            if mode.ready_to_push.is_some()
                || !mode.state.operation.can_abort()
                || mode.running.is_some()
            {
                return None;
            }
            Some((
                mode.state.root.clone(),
                mode.state.branch.clone(),
                mode.state.operation.clone(),
                mode.session.clone(),
            ))
        }) else {
            return;
        };
        let action_button = match op {
            ConflictOperation::Merge { .. } => t!("Abort Merge"),
            ConflictOperation::Rebase { .. } => t!("Abort Rebase"),
            ConflictOperation::CherryPick => t!("Abort Cherry-pick"),
            ConflictOperation::Revert => t!("Abort Revert"),
            ConflictOperation::Unmerged => t!("Abort"),
        }
        .into_owned();
        let title = t!(
            "Abort %{op} on “%{branch}”?",
            op = op.kind_name().to_lowercase(),
            branch = branch
        )
        .into_owned();
        let detail = t!(
            "All conflict resolutions from this %{op} will be discarded and the branch returned to where it started.",
            op = op.kind_name().to_lowercase()
        )
        .into_owned();
        let this = cx.entity().downgrade();
        crate::confirm::confirm(
            title,
            detail,
            action_button,
            true,
            window,
            cx,
            move |window, cx| {
                let (root, op, session) = (root.clone(), op.clone(), session.clone());
                let _ = this.update(cx, |this, cx| this.run_abort(root, op, session, window, cx));
            },
        );
    }

    fn run_abort(
        &mut self,
        root: PathBuf,
        op: ConflictOperation,
        session: Option<PrResolveSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .conflicts
            .as_ref()
            .is_none_or(|mode| mode.running.is_some())
        {
            return;
        }
        let run = cx.spawn_in(window, async move |this, cx| {
            let aborted = cx
                .background_executor()
                .spawn(async move {
                    conflicts::abort_operation(&root, &op)?;
                    if let Some(session) = &session {
                        let _ = conflicts::cleanup_session(session);
                    }
                    Ok::<_, conflicts::ConflictError>(())
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(mode) = &mut this.conflicts {
                    mode.running = None;
                }
                match aborted {
                    Ok(()) => {
                        let topic = this.conflict_topic();
                        crate::copies::set_conflict_folder(topic, None, cx);
                        this.queue
                            .read(cx)
                            .clear_conflict_proposals(&this.conflict_subject_key(), cx);
                        this.conflicts = None;
                        this.restore_pull_diff(cx);
                        this.reread(cx);
                        Toast::new(t!("Aborted").into_owned())
                            .key("conflict-abort")
                            .show(window, cx);
                    }
                    Err(error) => {
                        Toast::error(format!("{error}"))
                            .key("conflict-abort")
                            .show(window, cx);
                    }
                }
                cx.notify();
            });
        });
        if let Some(mode) = &mut self.conflicts {
            mode.running = Some(run);
        }
        cx.notify();
    }

    fn finish_conflict_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let topic = self.conflict_topic();
        crate::copies::set_conflict_folder(topic, None, cx);
        self.queue
            .read(cx)
            .clear_conflict_proposals(&self.conflict_subject_key(), cx);

        let has_session = self
            .conflicts
            .as_ref()
            .is_some_and(|mode| mode.session.is_some());
        if has_session {
            if let Some(mode) = &mut self.conflicts
                && let Some(session) = mode.session.clone()
            {
                let op_name = mode.state.operation.kind_name().to_string();
                for step in &mut mode.state.commits {
                    step.status = CommitStatus::Applied;
                }
                mode.state.files.clear();
                mode.state.stopped_commit = None;
                mode.dirty_files.clear();
                mode.special_resolutions.clear();
                mode.staged_files.clear();
                mode.active_item = None;
                mode.focused_hunk = None;
                mode.selected_file = None;
                mode.commit_ready_screen = false;
                mode.plan_screen = false;
                mode.empty_commit_pending = false;
                mode.file_view = false;
                mode.show_commit_context = false;
                mode.inspecting_applied = None;
                mode.editing_message = false;
                mode.message_input = None;
                mode.editing = None;
                mode.interrogating = None;
                mode.proposals.clear();
                mode.running = None;
                mode.ready_to_push = Some(ReadyToPush {
                    session,
                    op_name,
                    clean: false,
                    preview: None,
                    pushing: false,
                    error: None,
                });
            }
            self.state.focus_handle(cx).focus(window, cx);
            self.load_push_preview(cx);
            cx.notify();
            return;
        }

        let Some(mode) = self.conflicts.take() else {
            return;
        };
        let op_name = mode.state.operation.kind_name();
        self.restore_pull_diff(cx);
        Toast::new(t!("%{op} finished", op = op_name).into_owned())
            .key("conflict-done")
            .show(window, cx);
        self.reread(cx);
        cx.notify();
    }

    /// Loads a `git log --stat` summary for the Ready to Push completion card.
    fn load_push_preview(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self
            .conflicts
            .as_ref()
            .and_then(|mode| mode.ready_to_push.as_ref())
            .map(|ready| ready.session.clone())
        else {
            return;
        };
        let task = cx.background_spawn(async move { conflicts::push_preview(&session) });
        cx.spawn(async move |this, cx| {
            let preview = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(ready) = this
                    .conflicts
                    .as_mut()
                    .and_then(|mode| mode.ready_to_push.as_mut())
                {
                    ready.preview = Some(
                        preview.unwrap_or_else(|| t!("Ready to push to origin.").into_owned()),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Pushes the resolved PR branch from the Ready to Push screen, cleans up any managed
    /// worktree, exits Resolve Conflicts mode, and refreshes the pull request.
    pub fn conflict_push_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self
            .conflicts
            .as_ref()
            .and_then(|mode| mode.ready_to_push.as_ref())
            .and_then(|ready| (!ready.pushing).then(|| ready.session.clone()))
        else {
            return;
        };
        if let Some(ready) = self
            .conflicts
            .as_mut()
            .and_then(|mode| mode.ready_to_push.as_mut())
        {
            ready.pushing = true;
            ready.error = None;
        }
        cx.notify();

        let pull = self.of_pull().cloned();
        let queue = self.queue.clone();
        let account = pull.as_ref().and_then(|p| {
            crate::database::accounts(cx)
                .into_iter()
                .find(|acc| acc.id == p.account)
        });
        let branch = session.branch.clone();
        let repo_for_auth = pull.as_ref().map(|p| p.repo.clone());
        let task = cx.background_spawn(async move {
            let remote = account
                .as_ref()
                .zip(repo_for_auth.as_deref())
                .map(|(acc, repo)| redpen_forges::remote(acc, repo));
            let auth = remote.as_ref().and_then(|r| r.authorization.as_deref());
            conflicts::push_resolved(&session, auth)?;
            let _ = conflicts::cleanup_session(&session);
            Ok::<_, conflicts::ConflictError>(())
        });
        let run = cx.spawn_in(window, async move |this, cx| {
            let pushed = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(mode) = &mut this.conflicts {
                    mode.running = None;
                }
                match pushed {
                    Ok(()) => {
                        this.conflicts = None;
                        this.restore_pull_diff(cx);
                        Toast::new(t!("Pushed %{branch}", branch = branch).into_owned())
                            .key("conflict-push")
                            .show(window, cx);
                        if let Some(pull) = pull {
                            let refreshing =
                                queue.update(cx, |queue, cx| queue.refresh_one(&pull, cx));
                            cx.spawn(async move |_, _| refreshing.await).detach();
                        }
                    }
                    Err(error) => {
                        if let Some(ready) = this
                            .conflicts
                            .as_mut()
                            .and_then(|mode| mode.ready_to_push.as_mut())
                        {
                            ready.pushing = false;
                            ready.error = Some(format!("{error}"));
                        }
                    }
                }
                cx.notify();
            });
        });
        if let Some(mode) = &mut self.conflicts {
            mode.running = Some(run);
        }
    }

    /// Leaves the Ready to Push screen without pushing. For a managed worktree, confirms before
    /// discarding the unpushed commit and removing the temporary worktree.
    pub fn conflict_discard_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self
            .conflicts
            .as_ref()
            .and_then(|mode| mode.ready_to_push.as_ref())
            .and_then(|ready| (!ready.pushing).then(|| ready.session.clone()))
        else {
            return;
        };
        if !session.managed {
            self.conflicts = None;
            self.restore_pull_diff(cx);
            Toast::new(
                t!("Resolved locally — push from your clone whenever you're ready.").into_owned(),
            )
            .key("conflict-done")
            .show(window, cx);
            cx.notify();
            return;
        }
        let branch = session.branch.clone();
        let title = t!("Discard resolved changes on “%{branch}”?", branch = branch).into_owned();
        let detail = t!(
            "The resolved branch hasn't been pushed yet. Discarding removes the temporary worktree and leaves origin/%{branch} unchanged.",
            branch = branch
        )
        .into_owned();
        let this = cx.entity().downgrade();
        crate::confirm::confirm(
            title,
            detail,
            t!("Discard").into_owned(),
            true,
            window,
            cx,
            move |window, cx| {
                let session = session.clone();
                let _ = this.update(cx, |this, cx| {
                    let task = cx.background_spawn(async move {
                        let _ = conflicts::cleanup_session(&session);
                    });
                    let run = cx.spawn_in(window, async move |this, cx| {
                        task.await;
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.conflicts = None;
                            this.restore_pull_diff(cx);
                            Toast::new(t!("Discarded").into_owned())
                                .key("conflict-discard")
                                .show(window, cx);
                            cx.notify();
                        });
                    });
                    if let Some(mode) = &mut this.conflicts {
                        mode.running = Some(run);
                    }
                    cx.notify();
                });
            },
        );
    }

    // ========================================================================
    // Rendering: Header, Sidebar, Focused Side-by-Side View, Commit Ready Card
    // ========================================================================

    /// Renders the Resolve Conflicts mode header bar.
    pub(crate) fn render_conflict_heading(
        &self,
        agent_button: impl IntoElement,
        close_button: Option<impl IntoElement>,
        cx: &Context<Self>,
    ) -> Div {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        if let Some(ready) = &mode.ready_to_push {
            let arrow = match ready.session.strategy {
                ResolveStrategy::Rebase => "→",
                ResolveStrategy::Merge => "←",
            };
            let base = format!("origin/{}", ready.session.base);
            let branch = ready.session.branch.clone();
            let subtitle = if ready.clean {
                t!(
                    "No conflicts — ready to push to origin/%{branch} · ⌘↩ push",
                    branch = branch
                )
                .into_owned()
            } else {
                t!(
                    "All conflicts resolved — review and push to origin/%{branch} · ⌘↩ push",
                    branch = branch
                )
                .into_owned()
            };
            let dismiss_label = if ready.session.managed {
                t!("Discard…").into_owned()
            } else {
                t!("Close").into_owned()
            };
            return v_flex()
                .px_4()
                .py_2()
                .gap_1()
                .border_b_1()
                .border_color(shell::hairline(theme))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            shell::badge(Tag::success())
                                .child(Icon::new(IconName::Check).xsmall())
                                .child(t!("Ready to Push").into_owned()),
                        )
                        .child(div().flex_none().child(shell::code_chip(branch, cx)))
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(arrow),
                        )
                        .child(div().flex_none().child(shell::code_chip(base, cx)))
                        .child(div().flex_1())
                        .child(
                            Button::new("conflict-ready-discard-header")
                                .small()
                                .ghost()
                                .disabled(ready.pushing)
                                .label(dismiss_label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.conflict_discard_ready(window, cx)
                                })),
                        )
                        .child(agent_button)
                        .children(close_button),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(subtitle),
                );
        }
        let diff = self.state.read(cx);
        let (resolved, total) = mode.progress(diff);
        let can_apply = mode.can_apply_commit(diff);
        let busy = mode.running.is_some();
        let has_more_commits = mode
            .state
            .commits
            .iter()
            .any(|c| c.status == CommitStatus::Pending);
        let agent_mode = crate::settings::current(cx).conflict_agent;

        let incoming_chip = match &mode.state.operation {
            ConflictOperation::Merge {
                incoming: Some(name),
            } => Some(name.clone()),
            ConflictOperation::Rebase {
                onto: Some(name), ..
            } => Some(name.clone()),
            _ => None,
        };

        // Keep only one filled primary button per decision surface: when the Commit Ready or
        // Agent Plan card owns the primary button, the header button steps back to outline.
        let header_primary = mode.editing.is_none()
            && !mode.editing_message
            && mode.interrogating.is_none()
            && ((!mode.commit_ready_screen && !mode.plan_screen) || mode.file_view);

        let primary_cta = if mode.empty_commit_pending && mode.state.operation.can_skip() {
            Button::new("conflict-skip-header")
                .small()
                .when_else(header_primary, |b| b.primary(), |b| b.outline())
                .disabled(busy)
                .label(t!("Skip Commit").into_owned())
                .on_click(cx.listener(|this, _, window, cx| this.conflict_skip_commit(window, cx)))
        } else {
            Button::new("conflict-continue")
                .small()
                .when_else(
                    header_primary && can_apply,
                    |b| b.primary(),
                    |b| b.outline(),
                )
                .disabled(busy || !can_apply)
                .label(continue_label(&mode.state.operation, has_more_commits))
                .on_click(cx.listener(|this, _, window, cx| this.conflict_continue(window, cx)))
        };

        let progress_line = if mode.empty_commit_pending {
            t!("Commit is empty after resolution — ready to skip.").into_owned()
        } else if total == 0 || resolved == total {
            t!("All conflicts resolved — ready to apply.").into_owned()
        } else if total == 1 {
            t!("%{resolved} of 1 conflict resolved", resolved = resolved).into_owned()
        } else {
            t!(
                "%{resolved} of %{total} conflicts resolved",
                resolved = resolved,
                total = total
            )
            .into_owned()
        };

        let view_switch = TabBar::new("conflict-view-mode")
            .segmented()
            .xsmall()
            .selected_index(usize::from(mode.file_view))
            .children([
                Tab::new().label(t!("Focused").into_owned()),
                Tab::new().label(t!("File").into_owned()),
            ])
            .on_click(cx.listener(|this, at: &usize, _, cx| {
                this.conflict_set_file_view(*at == 1, cx);
            }));

        v_flex()
            .px_4()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(shell::hairline(theme))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        shell::badge(Tag::warning())
                            .child(Icon::new(IconName::GitMerge).xsmall())
                            .child(operation_badge(&mode.state.operation)),
                    )
                    .child(div().flex_none().child(shell::code_chip(mode.state.branch.clone(), cx)))
                    .when_some(incoming_chip, |row, incoming| {
                        let arrow = if matches!(mode.state.operation, ConflictOperation::Rebase { .. }) {
                            "→"
                        } else {
                            "←"
                        };
                        row.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(arrow),
                        )
                        .child(div().flex_none().child(shell::code_chip(incoming, cx)))
                    })
                    .child(div().flex_1())
                    .child(view_switch)
                    .when(agent_mode != ConflictAgent::Manual, |row| {
                        row.child(
                            crate::changes::Hinted {
                                button: Button::new("conflict-ask-all")
                                    .small()
                                    .outline()
                                    .label(t!("Ask Agent").into_owned()),
                                id: ElementId::from("conflict-ask-all-hint"),
                                title: t!("Ask the Agent about This Commit").into_owned(),
                                detail: t!(
                                    "Sends every conflict in this commit with its context to the agent."
                                )
                                .into_owned(),
                                key: Some("shift-a"),
                            }
                            .on_click(|_, window, cx| {
                                window.dispatch_action(
                                    Box::new(crate::shortcuts::RunAction {
                                        name: "conflicts.ask-all",
                                    }),
                                    cx,
                                );
                            }),
                        )
                    })
                    .child(primary_cta)
                    .when(mode.state.operation.can_abort(), |row| {
                        row.child(
                            Button::new("conflict-abort")
                                .small()
                                .ghost()
                                .disabled(busy)
                                .label(abort_label(&mode.state.operation))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.conflict_abort(window, cx)
                                })),
                        )
                    })
                    .child(agent_button)
                    .children(close_button),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(progress_line)
                    .child("·")
                    .child(
                        t!("1 current · 2 incoming · 3 both · e edit · b base · v file · ⌘↩ apply")
                            .into_owned(),
                    ),
            )
    }

    /// Renders the recessed sidebar with (1) the Commit Queue for multi-commit operations and
    /// (2) the per-conflict item queue grouped under each file in the current commit.
    pub(crate) fn render_conflict_files(&self, cx: &Context<Self>) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        let diff = self.state.read(cx);
        let (resolved, total) = mode.progress(diff);

        // Section 1: Commit Queue (multi-commit rebase / cherry-pick / revert).
        let commit_section = (!mode.state.commits.is_empty()).then(|| {
            let rows = mode.state.commits.iter().enumerate().map(|(ix, step)| {
                let is_current = step.status == CommitStatus::Current;
                let is_applied = step.status == CommitStatus::Applied;
                let is_inspecting = mode.inspecting_applied.as_deref() == Some(step.sha.as_str());
                let icon = match step.status {
                    CommitStatus::Applied => Icon::new(IconName::Check)
                        .xsmall()
                        .text_color(theme.success)
                        .into_any_element(),
                    CommitStatus::Current => div()
                        .size_2()
                        .rounded_full()
                        .bg(theme.warning)
                        .into_any_element(),
                    CommitStatus::Pending => div()
                        .size_2()
                        .rounded_full()
                        .border_1()
                        .border_color(theme.muted_foreground)
                        .into_any_element(),
                };
                let sha_click = step.sha.clone();
                h_flex()
                    .id(SharedString::from(format!(
                        "commit-step-{ix}-{}",
                        step.short_sha
                    )))
                    .mx_1()
                    .rounded_md()
                    .px_2p5()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .when(is_current && mode.inspecting_applied.is_none(), |row| {
                        row.bg(theme.list_active)
                    })
                    .when(is_inspecting, |row| row.bg(theme.list_active))
                    .when(is_applied || is_current, |row| {
                        row.hover(|r| r.bg(theme.list_hover))
                    })
                    .when(is_applied, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| {
                            this.load_applied_commit_patch(sha_click.clone(), cx);
                        }))
                    })
                    .when(is_current, |row| {
                        row.on_click(cx.listener(|this, _, _, cx| {
                            if let Some(mode) = &mut this.conflicts {
                                mode.inspecting_applied = None;
                                cx.notify();
                            }
                        }))
                    })
                    .child(div().w_3().flex().justify_center().flex_none().child(icon))
                    .child(
                        div()
                            .flex_none()
                            .font_family(theme.mono_font_family.clone())
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(step.short_sha.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .when(is_current, |d| d.font_medium().text_color(theme.foreground))
                            .when(!is_current, |d| d.text_color(theme.muted_foreground))
                            .child(if step.subject.is_empty() {
                                step.short_sha.clone()
                            } else {
                                step.subject.clone()
                            }),
                    )
                    .into_any_element()
            });

            v_flex()
                .pb_2()
                .border_b_1()
                .border_color(shell::hairline(theme))
                .child(
                    div()
                        .px_3()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .font_medium()
                        .text_color(theme.muted_foreground)
                        .child(
                            t!("Commits (%{count})", count = mode.state.commits.len()).into_owned(),
                        ),
                )
                .children(rows)
        });

        // Section 2: Conflicts in this commit, grouped by file with each conflict selectable.
        let mut conflict_rows: Vec<AnyElement> = Vec::new();
        for file in &mode.state.files {
            let short_name = file
                .path
                .rsplit_once('/')
                .map_or(file.path.as_str(), |(_, name)| name)
                .to_string();
            let folder_hint = file.path.rsplit_once('/').map(|(dir, _)| dir.to_string());

            match &file.kind {
                UnmergedKind::Content => {
                    // File heading row
                    conflict_rows.push(
                        v_flex()
                            .px_3()
                            .pt_2()
                            .pb_0p5()
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(theme.foreground)
                                    .child(short_name),
                            )
                            .when_some(folder_hint, |col, dir| {
                                col.child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(dir),
                                )
                            })
                            .into_any_element(),
                    );
                    // One row per conflict hunk
                    for hunk in &file.hunks {
                        let item = ConflictItem::Hunk {
                            path: file.path.clone(),
                            hunk_ix: hunk.index,
                        };
                        let is_selected = !mode.commit_ready_screen
                            && mode.inspecting_applied.is_none()
                            && mode.active_item.as_ref() == Some(&item);
                        let res = diff.conflict_resolution(&file.path, hunk.index);
                        let has_proposal = mode.proposal_for(&file.path, hunk.index).is_some();
                        let status_chip = match res {
                            Some(r) => div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.success)
                                .truncate()
                                .max_w(rems(6.5))
                                .child(short_resolution_label(r, &mode.state.sides))
                                .into_any_element(),
                            None => div()
                                .size_2()
                                .rounded_full()
                                .bg(theme.warning)
                                .flex_none()
                                .into_any_element(),
                        };
                        let click_item = item.clone();
                        conflict_rows.push(
                            h_flex()
                                .id(SharedString::from(format!(
                                    "conflict-hunk-{}-{}",
                                    file.path, hunk.index
                                )))
                                .mx_1()
                                .rounded_md()
                                .pl_5()
                                .pr_2p5()
                                .py_1()
                                .gap_1p5()
                                .items_center()
                                .when(is_selected, |row| row.bg(theme.list_active))
                                .hover(|row| row.bg(theme.list_hover))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.focus_conflict_item(click_item.clone(), cx);
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(if res.is_some() {
                                            theme.muted_foreground
                                        } else {
                                            theme.foreground
                                        })
                                        .child(format!("L{}", hunk.start_line)),
                                )
                                .when(has_proposal && res.is_none(), |row| {
                                    row.child(
                                        Icon::new(IconName::Bot).xsmall().text_color(theme.info),
                                    )
                                })
                                .child(status_chip)
                                .into_any_element(),
                        );
                    }
                }
                UnmergedKind::ModifyDelete { .. }
                | UnmergedKind::BothDeleted
                | UnmergedKind::Binary
                | UnmergedKind::MalformedMarkers(_) => {
                    let item = ConflictItem::Special {
                        path: file.path.clone(),
                    };
                    let is_selected = !mode.commit_ready_screen
                        && mode.inspecting_applied.is_none()
                        && mode.active_item.as_ref() == Some(&item);
                    let buffered = mode.special_resolutions.get(&file.path).copied();
                    let has_proposal = mode.proposal_for_special(&file.path).is_some();
                    let indicator = match (buffered, &file.kind) {
                        (Some(res), _) => div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.success)
                            .child(short_special_label(res, &mode.state.sides))
                            .into_any_element(),
                        (None, UnmergedKind::ModifyDelete { .. }) => div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.warning)
                            .child(t!("Mod/Del").into_owned())
                            .into_any_element(),
                        (None, UnmergedKind::BothDeleted) => div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.danger)
                            .child(t!("Deleted").into_owned())
                            .into_any_element(),
                        (None, UnmergedKind::Binary) => div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("Binary").into_owned())
                            .into_any_element(),
                        (None, UnmergedKind::MalformedMarkers(_)) => {
                            Icon::new(IconName::TriangleAlert)
                                .xsmall()
                                .text_color(theme.danger)
                                .into_any_element()
                        }
                        _ => div().into_any_element(),
                    };
                    let click_item = item.clone();
                    conflict_rows.push(
                        h_flex()
                            .id(SharedString::from(format!(
                                "conflict-special-{}",
                                file.path
                            )))
                            .mx_1()
                            .mt_1()
                            .rounded_md()
                            .px_2p5()
                            .py_1p5()
                            .gap_2()
                            .items_center()
                            .when(is_selected, |row| row.bg(theme.list_active))
                            .hover(|row| row.bg(theme.list_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.focus_conflict_item(click_item.clone(), cx);
                            }))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div().truncate().text_xs().font_medium().child(short_name),
                                    )
                                    .when_some(folder_hint, |col, dir| {
                                        col.child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(dir),
                                        )
                                    }),
                            )
                            .when(has_proposal && buffered.is_none(), |row| {
                                row.child(Icon::new(IconName::Bot).xsmall().text_color(theme.info))
                            })
                            .child(indicator)
                            .into_any_element(),
                    );
                }
            }
        }

        // Already-staged files in this commit
        for path in &mode.staged_files {
            let short_name = path
                .rsplit_once('/')
                .map_or(path.as_str(), |(_, name)| name)
                .to_string();
            conflict_rows.push(
                h_flex()
                    .id(SharedString::from(format!("staged-file-{path}")))
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .items_center()
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .child(short_name),
                    )
                    .child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .text_color(theme.success),
                    )
                    .into_any_element(),
            );
        }

        // Commit Ready shortcut row once all conflicts are resolved
        let ready_row = mode.can_apply_commit(diff).then(|| {
            let selected = mode.commit_ready_screen && mode.inspecting_applied.is_none();
            h_flex()
                .id("conflict-commit-ready-row")
                .mx_1()
                .mt_2()
                .rounded_md()
                .px_2p5()
                .py_1p5()
                .gap_2()
                .items_center()
                .when(selected, |row| row.bg(theme.list_active))
                .hover(|row| row.bg(theme.list_hover))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(mode) = &mut this.conflicts {
                        mode.commit_ready_screen = true;
                        mode.plan_screen = false;
                        mode.inspecting_applied = None;
                    }
                    this.load_result_diff_preview(cx);
                    cx.notify();
                }))
                .child(
                    Icon::new(IconName::Check)
                        .xsmall()
                        .text_color(theme.success),
                )
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(t!("Review & Apply Commit").into_owned()),
                )
        });

        let active_proposals = mode.active_proposals();
        let total_items = mode.all_items().len();
        let plan_row = (!active_proposals.is_empty()).then(|| {
            let selected = mode.plan_screen && mode.inspecting_applied.is_none();
            h_flex()
                .id("conflict-agent-plan-row")
                .mx_1()
                .mb_1()
                .rounded_md()
                .px_2p5()
                .py_1p5()
                .gap_2()
                .items_center()
                .when(selected, |row| row.bg(theme.list_active))
                .hover(|row| row.bg(theme.list_hover))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(mode) = &mut this.conflicts {
                        mode.plan_screen = true;
                        mode.file_view = false;
                        mode.commit_ready_screen = false;
                        mode.inspecting_applied = None;
                        cx.notify();
                    }
                }))
                .child(Icon::new(IconName::Bot).xsmall().text_color(theme.info))
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(t!("Agent Plan").into_owned()),
                )
                .child(div().text_xs().text_color(theme.info).child(format!(
                    "{}/{}",
                    active_proposals.len(),
                    total_items
                )))
        });

        shell::recessed(cx)
            .id("conflict-files")
            .h_full()
            .border_r_1()
            .overflow_y_scrollbar()
            .children(commit_section)
            .child(
                v_flex()
                    .px_3()
                    .pt_2()
                    .pb_1p5()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(if total == 0 {
                                t!("Ready to continue").into_owned()
                            } else {
                                t!(
                                    "Conflicts (%{resolved}/%{total})",
                                    resolved = resolved,
                                    total = total
                                )
                                .into_owned()
                            }),
                    )
                    .when(total > 0, |col| {
                        col.child(
                            div().h_1().w_full().rounded_full().bg(theme.muted).child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(theme.success)
                                    .w(relative((resolved as f32 / total as f32).clamp(0.0, 1.0))),
                            ),
                        )
                    }),
            )
            .children(plan_row)
            .children(conflict_rows)
            .children(ready_row)
            .into_any_element()
    }

    /// Renders the focused conflict-by-conflict workspace (or Commit Ready checkpoint / applied commit preview).
    pub(crate) fn render_conflict_focused(
        &self,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();

        if mode.ready_to_push.is_some() {
            return v_flex()
                .size_full()
                .bg(theme.background)
                .child(
                    div()
                        .id("conflict-ready-push-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(self.render_ready_to_push_card(cx)),
                )
                .into_any_element();
        }

        if let Some(sha) = &mode.inspecting_applied {
            return self.render_applied_commit_preview(sha, cx);
        }

        let commit_strip = self.render_commit_context_strip(cx);
        let active_proposals = mode.active_proposals();
        let total_items = mode.all_items().len();
        let plan_banner = (!mode.plan_screen
            && !mode.commit_ready_screen
            && !active_proposals.is_empty())
        .then(|| {
            let count = active_proposals.len();
            let summary = if count == total_items {
                if count == 1 {
                    t!("Agent proposed a resolution for this commit's conflict.").into_owned()
                } else {
                    t!(
                        "Agent proposed resolutions for all %{count} conflicts in this commit.",
                        count = count
                    )
                    .into_owned()
                }
            } else {
                t!(
                    "Agent proposed %{count} of %{total} conflicts in this commit.",
                    count = count,
                    total = total_items
                )
                .into_owned()
            };
            h_flex()
                .px_4()
                .py_1p5()
                .gap_2()
                .items_center()
                .bg(theme.info.opacity(0.08))
                .border_b_1()
                .border_color(shell::hairline(theme))
                .child(Icon::new(IconName::Bot).xsmall().text_color(theme.info))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_medium()
                        .text_color(theme.foreground)
                        .child(summary),
                )
                .child(
                    Button::new("conflict-open-plan")
                        .xsmall()
                        .outline()
                        .label(t!("View Plan").into_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.conflict_toggle_plan(cx))),
                )
                .child(
                    Button::new("conflict-banner-apply-all")
                        .xsmall()
                        .primary()
                        .label(t!("Apply All (%{count})", count = count).into_owned())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.conflict_apply_all_proposals(window, cx)
                        })),
                )
        });

        let body = if mode.plan_screen {
            self.render_agent_plan(cx)
        } else if mode.commit_ready_screen || mode.state.files.is_empty() {
            self.render_commit_ready_card(cx)
        } else {
            let items = mode.all_items();
            let active = mode.active_item.clone().or_else(|| items.first().cloned());
            match active {
                Some(ConflictItem::Hunk { path, hunk_ix }) => {
                    let pos = items
                        .iter()
                        .position(|i| {
                            matches!(i, ConflictItem::Hunk { path: p, hunk_ix: ix } if p == &path && *ix == hunk_ix)
                        })
                        .unwrap_or(0);
                    self.render_focused_hunk(&path, hunk_ix, pos + 1, items.len(), window, cx)
                }
                Some(ConflictItem::Special { path }) => {
                    let pos = items
                        .iter()
                        .position(|i| matches!(i, ConflictItem::Special { path: p } if p == &path))
                        .unwrap_or(0);
                    self.render_focused_special(&path, pos + 1, items.len(), cx)
                }
                None => self.render_commit_ready_card(cx),
            }
        };

        v_flex()
            .size_full()
            .bg(theme.background)
            .children(commit_strip)
            .children(plan_banner)
            .child(
                div()
                    .id("conflict-focused-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .into_any_element()
    }

    /// Compact commit context bar above the focused conflict (active commit SHA + subject +
    /// expandable Original Commit Diff for rebase/cherry-pick/revert, or contributing commits for merge).
    fn render_commit_context_strip(&self, cx: &Context<Self>) -> Option<Div> {
        let mode = self.conflicts.as_ref()?;
        let theme = cx.theme();

        let (summary_line, toggle_label, detail_drawer) =
            if let Some(commit) = &mode.state.stopped_commit {
                let step_prefix = match mode.state.operation {
                    ConflictOperation::Rebase {
                        step: Some((cur, total)),
                        ..
                    } => format!("Commit {cur} of {total} · "),
                    _ => String::new(),
                };
                let label = format!("{step_prefix}{} — {}", commit.short_sha, commit.subject);
                let drawer = mode.show_commit_context.then(|| {
                    let patch = mode
                        .commit_patch_cache
                        .get(&commit.sha)
                        .cloned()
                        .unwrap_or_else(|| t!("Loading original commit diff…").into_owned());
                    render_patch_box(&patch, cx)
                });
                (label, t!("Original Diff").into_owned(), drawer)
            } else if matches!(mode.state.operation, ConflictOperation::Merge { .. }) {
                let path = mode
                    .active_item
                    .as_ref()
                    .map(|i| i.path().to_string())
                    .or_else(|| mode.selected_file.clone())
                    .unwrap_or_default();
                let label = t!(
                    "Merging %{incoming} into %{current}",
                    incoming = mode.state.sides.incoming_title,
                    current = mode.state.sides.current_title
                )
                .into_owned();
                let drawer = mode.show_commit_context.then(|| {
                    let (cur_commits, inc_commits) = mode
                        .merge_commits_cache
                        .get(&path)
                        .cloned()
                        .unwrap_or_default();
                    render_merge_commits_box(
                        &mode.state.sides.current_title,
                        &cur_commits,
                        &mode.state.sides.incoming_title,
                        &inc_commits,
                        cx,
                    )
                    .into_any_element()
                });
                (label, t!("Commits").into_owned(), drawer)
            } else {
                return None;
            };

        let can_skip = mode.state.operation.can_skip();
        let busy = mode.running.is_some();

        Some(
            v_flex()
                .bg(shell::recessed_colour(theme))
                .border_b_1()
                .border_color(shell::hairline(theme))
                .child(
                    h_flex()
                        .px_4()
                        .py_1p5()
                        .gap_2()
                        .items_center()
                        .child(
                            Icon::new(IconName::GitCommitHorizontal)
                                .xsmall()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_medium()
                                .text_color(theme.foreground)
                                .child(summary_line),
                        )
                        .child(
                            Button::new("conflict-toggle-commit-context")
                                .xsmall()
                                .ghost()
                                .icon(if mode.show_commit_context {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .label(toggle_label)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.conflict_toggle_commit_context(cx)
                                })),
                        )
                        .when(can_skip, |row| {
                            row.child(
                                Button::new("conflict-skip-strip")
                                    .xsmall()
                                    .ghost()
                                    .disabled(busy)
                                    .label(t!("Skip Commit").into_owned())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.conflict_skip_commit(window, cx)
                                    })),
                            )
                        }),
                )
                .children(detail_drawer),
        )
    }

    /// Renders the step-by-step Agent Plan flow (`proposal 1 ↓ proposal 2 ↓ … ↓ finish`) showing
    /// every conflict in the current commit, allowing one-click Apply All, selective Apply,
    /// Inspect, or inline interrogation of any proposal.
    fn render_agent_plan(&self, cx: &Context<Self>) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        let diff = self.state.read(cx);
        let items = mode.all_items();
        let active_proposals = mode.active_proposals();
        let proposal_count = active_proposals.len();
        let has_more_commits = mode
            .state
            .commits
            .iter()
            .any(|c| c.status == CommitStatus::Pending);
        let next_pending = mode
            .state
            .commits
            .iter()
            .find(|c| c.status == CommitStatus::Pending);

        let subtitle = if proposal_count == 0 {
            t!("No active agent proposals for this commit.").into_owned()
        } else if proposal_count == items.len() {
            t!(
                "%{count} of %{total} conflicts covered — apply all or pick step by step.",
                count = proposal_count,
                total = items.len()
            )
            .into_owned()
        } else {
            let uncovered = items.len().saturating_sub(proposal_count);
            t!(
                "%{count} of %{total} conflicts covered · %{uncovered} still need your decision.",
                count = proposal_count,
                total = items.len(),
                uncovered = uncovered
            )
            .into_owned()
        };

        let header = h_flex()
            .gap_2()
            .items_center()
            .child(Icon::new(IconName::Bot).small().text_color(theme.info))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_base()
                            .font_medium()
                            .text_color(theme.foreground)
                            .child(t!("Agent Plan").into_owned()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(subtitle),
                    ),
            )
            .when(proposal_count > 0, |row| {
                row.child(
                    Button::new("plan-apply-all")
                        .small()
                        .primary()
                        .label(t!("Apply All (%{count})", count = proposal_count).into_owned())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.conflict_apply_all_proposals(window, cx)
                        })),
                )
                .child(
                    Button::new("plan-dismiss-all")
                        .small()
                        .ghost()
                        .label(t!("Dismiss All").into_owned())
                        .on_click(
                            cx.listener(|this, _, _, cx| this.conflict_dismiss_all_proposals(cx)),
                        ),
                )
            })
            .child(
                Button::new("plan-back")
                    .small()
                    .outline()
                    .label(t!("Back to Conflicts").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.conflict_toggle_plan(cx))),
            );

        let arrow_connector = || {
            h_flex()
                .w_full()
                .justify_center()
                .py_0p5()
                .child(
                    Icon::new(IconName::ArrowDown)
                        .small()
                        .text_color(theme.muted_foreground),
                )
                .into_any_element()
        };

        let mut flow: Vec<AnyElement> = Vec::new();
        for (idx, item) in items.iter().enumerate() {
            if idx > 0 {
                flow.push(arrow_connector());
            }
            let step_no = idx + 1;
            let resolved = mode.is_item_resolved(item, diff);
            let proposal = mode.proposal_for_item(item);
            let location = match item {
                ConflictItem::Hunk { path, hunk_ix } => {
                    let line = mode
                        .state
                        .file(path)
                        .and_then(|f| f.hunks.get(*hunk_ix))
                        .map_or(1, |h| h.start_line);
                    format!("{path}:{line}")
                }
                ConflictItem::Special { path } => path.clone(),
            };
            let inspect_item = item.clone();

            let card = if let Some(prop) = proposal {
                let p_id = prop.id;
                let choice_label = match prop.choice {
                    ProposalChoice::Current => {
                        t!("Keep %{side}", side = mode.state.sides.current_title)
                    }
                    ProposalChoice::Incoming => {
                        t!("Keep %{side}", side = mode.state.sides.incoming_title)
                    }
                    ProposalChoice::Both => t!("Keep Both"),
                    ProposalChoice::Custom => t!("Custom Edit"),
                    ProposalChoice::KeepFile => t!("Keep File"),
                    ProposalChoice::DeleteFile => t!("Delete File"),
                }
                .into_owned();
                let preview_code: Option<String> = match (item, prop.choice) {
                    (_, ProposalChoice::Custom) => prop.code.clone(),
                    (ConflictItem::Hunk { path, hunk_ix }, ProposalChoice::Current) => mode
                        .state
                        .file(path)
                        .and_then(|f| f.hunks.get(*hunk_ix))
                        .map(|h| h.current.clone()),
                    (ConflictItem::Hunk { path, hunk_ix }, ProposalChoice::Incoming) => mode
                        .state
                        .file(path)
                        .and_then(|f| f.hunks.get(*hunk_ix))
                        .map(|h| h.incoming.clone()),
                    (ConflictItem::Hunk { path, hunk_ix }, ProposalChoice::Both) => mode
                        .state
                        .file(path)
                        .and_then(|f| f.hunks.get(*hunk_ix))
                        .map(|h| format!("{}{}", h.current, h.incoming)),
                    _ => None,
                };
                let apply_item = item.clone();
                let is_asking = mode
                    .interrogating
                    .as_ref()
                    .is_some_and(|i| i.target == PromptTarget::Proposal(p_id));
                let ask_box = is_asking.then(|| {
                    let inter = mode.interrogating.as_ref().expect("checked");
                    self.render_interrogate_box(&inter.input, cx)
                });
                v_flex()
                    .w_full()
                    .p_3p5()
                    .gap_2()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(if is_asking { theme.info } else { theme.border })
                    .bg(theme.background)
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .size_5()
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .bg(theme.info.opacity(0.16))
                                    .text_xs()
                                    .font_medium()
                                    .text_color(theme.info)
                                    .child(format!("{step_no}")),
                            )
                            .child(shell::code_chip(location, cx))
                            .child(shell::badge(Tag::info()).child(choice_label))
                            .when(resolved, |r| {
                                r.child(
                                    shell::badge(Tag::success())
                                        .child(Icon::new(IconName::Check).xsmall())
                                        .child(t!("Applied").into_owned()),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                Button::new(SharedString::from(format!("plan-apply-{p_id}")))
                                    .xsmall()
                                    .outline()
                                    .label(t!("Apply").into_owned())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.conflict_apply_proposal_from_plan(
                                            apply_item.clone(),
                                            window,
                                            cx,
                                        )
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("plan-inspect-{p_id}")))
                                    .xsmall()
                                    .ghost()
                                    .label(t!("Inspect").into_owned())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.focus_conflict_item(inspect_item.clone(), cx)
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("plan-ask-{p_id}")))
                                    .xsmall()
                                    .when_else(is_asking, |b| b.outline(), |b| b.ghost())
                                    .label(t!("Ask…").into_owned())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.conflict_start_interrogate(p_id, window, cx)
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("plan-dismiss-{p_id}")))
                                    .xsmall()
                                    .ghost()
                                    .label(t!("Dismiss").into_owned())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.conflict_dismiss_proposal(p_id, cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(prop.rationale.clone()),
                    )
                    .when_some(preview_code, |col, code| {
                        let clipped: String = code.lines().take(12).collect::<Vec<_>>().join("\n");
                        col.child(
                            div()
                                .rounded(theme.radius)
                                .bg(theme.group_box)
                                .border_1()
                                .border_color(shell::hairline(theme))
                                .child(render_plain_code_block(&clipped, cx)),
                        )
                    })
                    .children(ask_box)
                    .into_any_element()
            } else {
                // Already manually resolved or left for the user's decision.
                let status_label = if resolved {
                    match item {
                        ConflictItem::Hunk { path, hunk_ix } => diff
                            .conflict_resolution(path, *hunk_ix)
                            .map(|r| short_resolution_label(r, &mode.state.sides))
                            .unwrap_or_else(|| t!("Resolved").into_owned()),
                        ConflictItem::Special { path } => mode
                            .special_resolutions
                            .get(path)
                            .map(|r| short_special_label(*r, &mode.state.sides))
                            .unwrap_or_else(|| t!("Resolved").into_owned()),
                    }
                } else {
                    t!("Needs your decision").into_owned()
                };
                let is_guiding = mode
                    .interrogating
                    .as_ref()
                    .is_some_and(|i| i.target == PromptTarget::Item(item.clone()));
                let guide_box = is_guiding.then(|| {
                    let inter = mode.interrogating.as_ref().expect("checked");
                    self.render_interrogate_box(&inter.input, cx)
                });
                let guide_item = item.clone();
                let pick_cur_item = item.clone();
                let pick_inc_item = item.clone();

                // Compact side-by-side preview right inside an undecided text hunk step so you
                // can decide or guide the Agent without leaving the plan.
                let undecided_preview = (!resolved)
                    .then(|| match item {
                        ConflictItem::Hunk { path, hunk_ix } => {
                            let hunk = mode.state.file(path)?.hunks.get(*hunk_ix)?;
                            let cur_clip: String =
                                hunk.current.lines().take(6).collect::<Vec<_>>().join("\n");
                            let inc_clip: String =
                                hunk.incoming.lines().take(6).collect::<Vec<_>>().join("\n");
                            Some(
                                h_flex()
                                    .w_full()
                                    .rounded(theme.radius)
                                    .border_1()
                                    .border_color(shell::hairline(theme))
                                    .bg(theme.background)
                                    .overflow_hidden()
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .border_r_1()
                                            .border_color(shell::hairline(theme))
                                            .child(
                                                div()
                                                    .px_2p5()
                                                    .py_1()
                                                    .text_xs()
                                                    .font_medium()
                                                    .bg(theme.success.opacity(0.10))
                                                    .child(mode.state.sides.current_title.clone()),
                                            )
                                            .child(render_plain_code_block(&cur_clip, cx)),
                                    )
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .px_2p5()
                                                    .py_1()
                                                    .text_xs()
                                                    .font_medium()
                                                    .bg(theme.info.opacity(0.10))
                                                    .child(mode.state.sides.incoming_title.clone()),
                                            )
                                            .child(render_plain_code_block(&inc_clip, cx)),
                                    ),
                            )
                        }
                        ConflictItem::Special { .. } => None,
                    })
                    .flatten();

                let quick_pick_labels = (!resolved).then(|| match item {
                    ConflictItem::Hunk { .. } => (
                        t!("Keep %{side}", side = mode.state.sides.current_title).into_owned(),
                        Some(
                            t!("Keep %{side}", side = mode.state.sides.incoming_title).into_owned(),
                        ),
                    ),
                    ConflictItem::Special { path } => {
                        match mode.state.file(path).map(|f| &f.kind) {
                            Some(UnmergedKind::ModifyDelete { .. }) => (
                                t!("Keep File").into_owned(),
                                Some(t!("Delete File").into_owned()),
                            ),
                            Some(UnmergedKind::BothDeleted) => {
                                (t!("Delete File").into_owned(), None)
                            }
                            Some(UnmergedKind::Binary) => (
                                t!("Keep %{side}", side = mode.state.sides.current_title)
                                    .into_owned(),
                                Some(
                                    t!("Keep %{side}", side = mode.state.sides.incoming_title)
                                        .into_owned(),
                                ),
                            ),
                            _ => (String::new(), None),
                        }
                    }
                });

                v_flex()
                    .w_full()
                    .p_3()
                    .gap_2()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(if is_guiding {
                        theme.info
                    } else {
                        shell::hairline(theme)
                    })
                    .bg(theme.group_box)
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .size_5()
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .bg(if resolved {
                                        theme.success.opacity(0.16)
                                    } else {
                                        theme.warning.opacity(0.18)
                                    })
                                    .text_xs()
                                    .font_medium()
                                    .text_color(if resolved {
                                        theme.success
                                    } else {
                                        theme.warning
                                    })
                                    .child(format!("{step_no}")),
                            )
                            .child(shell::code_chip(location, cx))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if resolved {
                                        theme.success
                                    } else {
                                        theme.warning
                                    })
                                    .child(status_label),
                            )
                            .child(div().flex_1())
                            .when(!resolved, |row| {
                                row.child(
                                    Button::new(SharedString::from(format!(
                                        "plan-guide-{step_no}"
                                    )))
                                    .xsmall()
                                    .when_else(is_guiding, |b| b.outline(), |b| b.ghost())
                                    .icon(IconName::Bot)
                                    .label(t!("Guide Agent…").into_owned())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.conflict_start_guide_item(
                                            guide_item.clone(),
                                            window,
                                            cx,
                                        )
                                    })),
                                )
                            })
                            .child(
                                Button::new(SharedString::from(format!("plan-open-{step_no}")))
                                    .xsmall()
                                    .outline()
                                    .label(if resolved {
                                        t!("Review").into_owned()
                                    } else {
                                        t!("Open").into_owned()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.focus_conflict_item(inspect_item.clone(), cx)
                                    })),
                            ),
                    )
                    .children(undecided_preview)
                    .when_some(
                        quick_pick_labels.filter(|(first, _)| !first.is_empty()),
                        |col, (first, second)| {
                            col.child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "plan-pick-cur-{step_no}"
                                        )))
                                        .xsmall()
                                        .outline()
                                        .label(first)
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.conflict_choose_from_plan(
                                                    pick_cur_item.clone(),
                                                    DiffConflictResolution::Current,
                                                    window,
                                                    cx,
                                                )
                                            }),
                                        ),
                                    )
                                    .when_some(second, |row, sec_label| {
                                        row.child(
                                            Button::new(SharedString::from(format!(
                                                "plan-pick-inc-{step_no}"
                                            )))
                                            .xsmall()
                                            .outline()
                                            .label(sec_label)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.conflict_choose_from_plan(
                                                    pick_inc_item.clone(),
                                                    DiffConflictResolution::Incoming,
                                                    window,
                                                    cx,
                                                )
                                            })),
                                        )
                                    }),
                            )
                        },
                    )
                    .children(guide_box)
                    .into_any_element()
            };

            flow.push(card);
        }

        // Final arrow + finish cap showing what happens once these steps are applied.
        if !items.is_empty() {
            flow.push(arrow_connector());
            let next_detail = match next_pending {
                Some(next) => t!(
                    "Then: %{action} → next commit %{sha} (%{subject})",
                    action = continue_label(&mode.state.operation, has_more_commits),
                    sha = next.short_sha,
                    subject = next.subject
                )
                .into_owned(),
                None => t!(
                    "Then: %{action} — done with conflicts",
                    action = continue_label(&mode.state.operation, has_more_commits)
                )
                .into_owned(),
            };
            flow.push(
                h_flex()
                    .w_full()
                    .px_3p5()
                    .py_2p5()
                    .gap_2()
                    .items_center()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(shell::hairline(theme))
                    .bg(theme.group_box)
                    .child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .text_color(theme.success),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.foreground)
                            .child(next_detail),
                    )
                    .when(mode.can_apply_commit(diff), |row| {
                        row.child(
                            Button::new("plan-finish-now")
                                .xsmall()
                                .primary()
                                .label(continue_label(&mode.state.operation, has_more_commits))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.conflict_continue(window, cx)
                                })),
                        )
                    })
                    .when(!mode.can_apply_commit(diff) && proposal_count > 0, |row| {
                        row.child(
                            Button::new("plan-apply-all-bottom")
                                .xsmall()
                                .outline()
                                .label(
                                    t!("Apply All (%{count})", count = proposal_count).into_owned(),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.conflict_apply_all_proposals(window, cx)
                                })),
                        )
                    })
                    .into_any_element(),
            );
        }

        v_flex()
            .w_full()
            .max_w(rems(58.0))
            .p_5()
            .gap_3()
            .child(header)
            .child(v_flex().w_full().gap_1().children(flow))
            .into_any_element()
    }

    fn render_interrogate_box(&self, input: &Entity<TextareaState>, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        v_flex()
            .key_context("ConflictEditor")
            .pt_2()
            .gap_1p5()
            .border_t_1()
            .border_color(shell::hairline(theme))
            .child(Textarea::new(input))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("↩ Send to Agent · ⎋ Cancel").into_owned()),
                    )
                    .child(
                        Button::new("interrogate-cancel")
                            .xsmall()
                            .ghost()
                            .label(t!("Cancel").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.conflict_cancel_edit(window, cx)
                            })),
                    )
                    .child(
                        Button::new("interrogate-send")
                            .xsmall()
                            .primary()
                            .label(t!("Send").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.conflict_send_interrogation(window, cx)
                            })),
                    ),
            )
    }

    /// Renders a read-only preview of an already-applied commit clicked in the sidebar commit queue.
    fn render_applied_commit_preview(&self, sha: &str, cx: &Context<Self>) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        let step = mode.state.commits.iter().find(|c| c.sha == sha);
        let heading = step
            .map(|c| format!("{} — {}", c.short_sha, c.subject))
            .unwrap_or_else(|| sha.to_string());
        let patch = mode
            .commit_patch_cache
            .get(sha)
            .cloned()
            .unwrap_or_else(|| t!("Loading commit…").into_owned());
        v_flex()
            .size_full()
            .bg(theme.background)
            .child(
                h_flex()
                    .px_4()
                    .py_2p5()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(shell::hairline(theme))
                    .child(Icon::new(IconName::Check).small().text_color(theme.success))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_medium()
                            .child(
                                t!("Applied commit: %{heading}", heading = heading).into_owned(),
                            ),
                    )
                    .child(
                        Button::new("back-to-active-commit")
                            .small()
                            .outline()
                            .label(t!("Back to Active Commit").into_owned())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(mode) = &mut this.conflicts {
                                    mode.inspecting_applied = None;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .id("applied-commit-patch")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p_4()
                    .child(render_patch_box(&patch, cx)),
            )
            .into_any_element()
    }

    /// Renders one focused text conflict hunk with expandable context, sticky collapsible Base,
    /// side-by-side Current vs Incoming (auto-stacking when narrow), intra-line highlights,
    /// Agent proposal card, inline custom editor, and decision bar.
    fn render_focused_hunk(
        &self,
        path: &str,
        hunk_ix: usize,
        position: usize,
        total_items: usize,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        let diff = self.state.read(cx);
        let Some(file) = mode.state.file(path) else {
            return self.render_commit_ready_card(cx);
        };
        let Some(hunk) = file.hunks.get(hunk_ix) else {
            return self.render_commit_ready_card(cx);
        };

        let text = file.text.as_deref().unwrap_or("");
        let (extra_before, extra_after) = mode
            .context_extra
            .get(&(path.to_string(), hunk_ix))
            .copied()
            .unwrap_or((0, 0));
        let before_radius = DEFAULT_CONTEXT_LINES + extra_before;
        let after_radius = DEFAULT_CONTEXT_LINES + extra_after;
        let all_lines: Vec<&str> = text.split_inclusive('\n').collect();
        let before_end = hunk.start_line.saturating_sub(1).min(all_lines.len());
        let before_start = before_end.saturating_sub(before_radius);
        let after_start = hunk.end_line.saturating_sub(1).min(all_lines.len());
        let after_end = (after_start + after_radius).min(all_lines.len());
        let more_before = before_start > 0;
        let more_after = after_end < all_lines.len();

        let resolution = diff.conflict_resolution(path, hunk_ix);
        let proposal = mode.proposal_for(path, hunk_ix);
        let is_editing = mode
            .editing
            .as_ref()
            .is_some_and(|e| e.path == path && e.hunk_ix == hunk_ix);
        let has_base = hunk.base.is_some();
        let agent_mode = crate::settings::current(cx).conflict_agent;

        // Side by side when the three panes fit, measured at the last paint; until then, worked out from the
        // window and the panes that may be beside the changes.
        let measured = mode.focused_width.clone();
        let side_by_side = measured.get().unwrap_or_else(|| {
            let viewport_rems =
                f32::from(window.viewport_size().width) / f32::from(window.rem_size());
            let files_rems = if crate::restore::files_hidden(cx) {
                0.0
            } else {
                crate::restore::files_width(cx).unwrap_or(14.0)
            };
            viewport_rems - files_rems
        }) >= SIDE_BY_SIDE_MIN_REMS;
        let measure = canvas(
            move |bounds, window, _| {
                let rems = f32::from(bounds.size.width) / f32::from(window.rem_size());
                let before = measured.replace(Some(rems));
                // Crossing the line changes the layout, so draw again with the new width.
                if before.is_none_or(|before| {
                    (before >= SIDE_BY_SIDE_MIN_REMS) != (rems >= SIDE_BY_SIDE_MIN_REMS)
                }) {
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let path_owned = path.to_string();
        let path_cur = path_owned.clone();
        let path_inc = path_owned.clone();
        let path_both = path_owned.clone();
        let path_edit = path_owned.clone();
        let path_ask = path_owned.clone();
        let path_more_before = path_owned.clone();
        let path_more_after = path_owned.clone();

        // Top meta bar for this conflict item
        let item_header = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(theme.muted_foreground)
                    .child(
                        t!(
                            "Conflict %{pos} of %{total}",
                            pos = position,
                            total = total_items
                        )
                        .into_owned(),
                    ),
            )
            .child(shell::code_chip(format!("{path}:{}", hunk.start_line), cx))
            .when_some(resolution, |row, res| {
                row.child(
                    shell::badge(Tag::success())
                        .child(Icon::new(IconName::Check).xsmall())
                        .child(short_resolution_label(res, &mode.state.sides)),
                )
            })
            .child(div().flex_1())
            .when(has_base, |row| {
                row.child(
                    Button::new("conflict-toggle-base")
                        .xsmall()
                        .when_else(mode.show_base, |b| b.outline(), |b| b.ghost())
                        .label(if mode.show_base {
                            t!("Hide Base").into_owned()
                        } else {
                            t!("Show Base").into_owned()
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.conflict_toggle_base(cx))),
                )
            })
            .child(
                Button::new("conflict-item-prev")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronLeft)
                    .accessibility_label(t!("Previous Conflict").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.conflict_step(false, false, cx))),
            )
            .child(
                Button::new("conflict-item-next")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronRight)
                    .accessibility_label(t!("Next Conflict").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.conflict_step(true, false, cx))),
            );

        // Context lines above
        let context_above = (before_start < before_end).then(|| {
            v_flex()
                .w_full()
                .border_b_1()
                .border_color(shell::hairline(theme))
                .bg(shell::recessed_colour(theme))
                .when(more_before, |col| {
                    col.child(
                        h_flex()
                            .px_3()
                            .py_1()
                            .border_b_1()
                            .border_color(shell::hairline(theme))
                            .child(
                                Button::new("conflict-more-before")
                                    .xsmall()
                                    .ghost()
                                    .label(
                                        t!("+ Show %{n} lines above", n = CONTEXT_STEP_LINES)
                                            .into_owned(),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(mode) = &mut this.conflicts {
                                            let entry = mode
                                                .context_extra
                                                .entry((path_more_before.clone(), hunk_ix))
                                                .or_insert((0, 0));
                                            entry.0 += CONTEXT_STEP_LINES;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                })
                .child(render_context_lines(
                    &all_lines[before_start..before_end],
                    before_start + 1,
                    cx,
                ))
        });

        // Sticky collapsible Base (common ancestor) pane
        let base_pane = (mode.show_base && has_base).then(|| {
            let base_text = hunk.base.as_deref().unwrap_or("");
            v_flex()
                .w_full()
                .border_b_1()
                .border_color(shell::hairline(theme))
                .bg(theme.group_box)
                .child(
                    h_flex()
                        .px_3()
                        .py_1()
                        .gap_2()
                        .items_center()
                        .border_b_1()
                        .border_color(shell::hairline(theme))
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(theme.muted_foreground)
                                .child(t!("Base (common ancestor)").into_owned()),
                        ),
                )
                .child(render_plain_code_block(base_text, cx))
        });

        let comparison = self.render_hunk_panes(
            path,
            hunk,
            side_by_side,
            PaneLines {
                current: hunk.start_line + 1,
                result: hunk.start_line,
                incoming: hunk.start_line + 1,
            },
            cx,
        );

        // Context lines below
        let context_below = (after_start < after_end).then(|| {
            v_flex()
                .w_full()
                .border_t_1()
                .border_color(shell::hairline(theme))
                .bg(shell::recessed_colour(theme))
                .child(render_context_lines(
                    &all_lines[after_start..after_end],
                    after_start + 1,
                    cx,
                ))
                .when(more_after, |col| {
                    col.child(
                        h_flex()
                            .px_3()
                            .py_1()
                            .border_t_1()
                            .border_color(shell::hairline(theme))
                            .child(
                                Button::new("conflict-more-after")
                                    .xsmall()
                                    .ghost()
                                    .label(
                                        t!("+ Show %{n} lines below", n = CONTEXT_STEP_LINES)
                                            .into_owned(),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(mode) = &mut this.conflicts {
                                            let entry = mode
                                                .context_extra
                                                .entry((path_more_after.clone(), hunk_ix))
                                                .or_insert((0, 0));
                                            entry.1 += CONTEXT_STEP_LINES;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                })
        });

        // While the Result is being written, what helps write it: where to start from and how to finish.
        let editor_bar = is_editing.then(|| {
            let edit = mode.editing.as_ref().expect("editing checked");
            self.render_inline_editor_card(edit, hunk, proposal.and_then(|p| p.code.as_deref()), cx)
        });

        // Agent proposal card (when not editing)
        let proposal_card = (!is_editing)
            .then(|| proposal.map(|p| self.render_proposal_card(path, hunk_ix, p, cx)))
            .flatten();

        // Action bar for choosing a resolution
        let action_bar = (!is_editing).then(|| {
            let cur_label =
                t!("1 Keep %{side}", side = mode.state.sides.current_title).into_owned();
            let inc_label =
                t!("2 Keep %{side}", side = mode.state.sides.incoming_title).into_owned();
            h_flex()
                .gap_2()
                .flex_wrap()
                .items_center()
                .child(
                    Button::new("choose-current")
                        .small()
                        .outline()
                        .label(cur_label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.conflict_choose_hunk(
                                path_cur.clone(),
                                hunk_ix,
                                Some(DiffConflictResolution::Current),
                                window,
                                cx,
                            )
                        })),
                )
                .child(
                    Button::new("choose-incoming")
                        .small()
                        .outline()
                        .label(inc_label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.conflict_choose_hunk(
                                path_inc.clone(),
                                hunk_ix,
                                Some(DiffConflictResolution::Incoming),
                                window,
                                cx,
                            )
                        })),
                )
                .child(
                    Button::new("choose-both")
                        .small()
                        .outline()
                        .label(t!("3 Keep Both").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.conflict_choose_hunk(
                                path_both.clone(),
                                hunk_ix,
                                Some(DiffConflictResolution::Both),
                                window,
                                cx,
                            )
                        })),
                )
                .child(
                    Button::new("choose-edit")
                        .small()
                        .ghost()
                        .label(t!("Edit…").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.conflict_start_edit(
                                Some((path_edit.clone(), hunk_ix)),
                                None,
                                window,
                                cx,
                            )
                        })),
                )
                .when(agent_mode != ConflictAgent::Manual, |row| {
                    row.child(div().flex_1()).child(
                        Button::new("choose-ask-hunk")
                            .small()
                            .ghost()
                            .icon(IconName::Bot)
                            .label(t!("Ask Agent").into_owned())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(prompt) =
                                    this.conflict_ask_hunk_prompt(Some((path_ask.clone(), hunk_ix)))
                                {
                                    cx.emit(Replied {
                                        pull: this.conflict_topic(),
                                        message: prompt,
                                        show_panel: true,
                                    });
                                }
                            })),
                    )
                })
        });

        v_flex()
            .relative()
            .w_full()
            .p_4()
            .gap_3()
            .child(measure)
            .child(item_header)
            .child(
                v_flex()
                    .w_full()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .children(context_above)
                    .children(base_pane)
                    .child(comparison)
                    .children(context_below),
            )
            .children(editor_bar)
            .children(proposal_card)
            .children(action_bar)
            .into_any_element()
    }

    /// Renders a focused decision card for `ModifyDelete`, `BothDeleted`, `Binary`, or `MalformedMarkers`.
    fn render_focused_special(
        &self,
        path: &str,
        position: usize,
        total_items: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        let Some(file) = mode.state.file(path) else {
            return self.render_commit_ready_card(cx);
        };
        let buffered = mode.special_resolutions.get(path).copied();
        let preview = mode.special_preview_cache.get(path);
        let proposal = mode.proposal_for_special(path);
        let path_owned = path.to_string();

        let item_header = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(theme.muted_foreground)
                    .child(
                        t!(
                            "Conflict %{pos} of %{total}",
                            pos = position,
                            total = total_items
                        )
                        .into_owned(),
                    ),
            )
            .child(shell::code_chip(path_owned.clone(), cx))
            .when_some(buffered, |row, res| {
                row.child(
                    shell::badge(Tag::success())
                        .child(Icon::new(IconName::Check).xsmall())
                        .child(short_special_label(res, &mode.state.sides)),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("conflict-special-prev")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronLeft)
                    .accessibility_label(t!("Previous Conflict").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.conflict_step(false, false, cx))),
            )
            .child(
                Button::new("conflict-special-next")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronRight)
                    .accessibility_label(t!("Next Conflict").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.conflict_step(true, false, cx))),
            );

        let (summary, detail_block, actions) = match &file.kind {
            UnmergedKind::ModifyDelete { kept } => {
                let message = match kept {
                    ConflictSide::Current => t!(
                        "Modified in %{cur} and deleted in %{inc}.",
                        cur = mode.state.sides.current_title,
                        inc = mode.state.sides.incoming_title
                    ),
                    ConflictSide::Incoming => t!(
                        "Deleted in %{cur} and modified in %{inc}.",
                        cur = mode.state.sides.current_title,
                        inc = mode.state.sides.incoming_title
                    ),
                }
                .into_owned();
                let detail = preview.and_then(|p| {
                    p.kept_diff
                        .as_deref()
                        .map(|d| render_patch_box(d, cx).into_any_element())
                        .or_else(|| {
                            p.kept_text
                                .as_deref()
                                .map(|t| render_plain_code_block(t, cx).into_any_element())
                        })
                });
                let p_keep = path_owned.clone();
                let p_del = path_owned.clone();
                let p_undo = path_owned.clone();
                let row = h_flex()
                    .gap_2()
                    .child(
                        Button::new("focused-special-keep")
                            .small()
                            .when_else(
                                buffered == Some(SpecialResolution::KeepFile),
                                |b| b.primary(),
                                |b| b.outline(),
                            )
                            .label(t!("1 Keep File").into_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.conflict_choose_special(
                                    p_keep.clone(),
                                    Some(SpecialResolution::KeepFile),
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new("focused-special-delete")
                            .small()
                            .outline()
                            .danger()
                            .label(t!("2 Delete File").into_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.conflict_choose_special(
                                    p_del.clone(),
                                    Some(SpecialResolution::DeleteFile),
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .when(buffered.is_some(), |r| {
                        r.child(
                            Button::new("focused-special-undo")
                                .small()
                                .ghost()
                                .label(t!("Undo").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_choose_special(p_undo.clone(), None, window, cx)
                                })),
                        )
                    });
                (message, detail, row)
            }
            UnmergedKind::BothDeleted => {
                let message = t!("Deleted on both sides.").into_owned();
                let p_del = path_owned.clone();
                let row = h_flex().gap_2().child(
                    Button::new("focused-special-both-delete")
                        .small()
                        .outline()
                        .danger()
                        .label(t!("1 Confirm Delete").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.conflict_choose_special(
                                p_del.clone(),
                                Some(SpecialResolution::DeleteFile),
                                window,
                                cx,
                            )
                        })),
                );
                (message, None, row)
            }
            UnmergedKind::Binary => {
                let message = t!("Binary file — choose which version to keep.").into_owned();
                let detail = preview.map(|p| {
                    h_flex()
                        .gap_4()
                        .p_3()
                        .rounded(theme.radius)
                        .bg(theme.group_box)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!(
                            "{}: {}",
                            mode.state.sides.current_title,
                            format_bytes(p.current_bytes)
                        ))
                        .child(format!(
                            "{}: {}",
                            mode.state.sides.incoming_title,
                            format_bytes(p.incoming_bytes)
                        ))
                        .when_some(p.base_bytes, |r, b| {
                            r.child(format!("Base: {}", format_bytes(Some(b))))
                        })
                        .into_any_element()
                });
                let p_cur = path_owned.clone();
                let p_inc = path_owned.clone();
                let row = h_flex()
                    .gap_2()
                    .child(
                        Button::new("focused-bin-cur")
                            .small()
                            .outline()
                            .label(
                                t!("1 Keep %{side}", side = mode.state.sides.current_title)
                                    .into_owned(),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.conflict_choose_special(
                                    p_cur.clone(),
                                    Some(SpecialResolution::KeepCurrent),
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new("focused-bin-inc")
                            .small()
                            .outline()
                            .label(
                                t!("2 Keep %{side}", side = mode.state.sides.incoming_title)
                                    .into_owned(),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.conflict_choose_special(
                                    p_inc.clone(),
                                    Some(SpecialResolution::KeepIncoming),
                                    window,
                                    cx,
                                )
                            })),
                    );
                (message, detail, row)
            }
            UnmergedKind::MalformedMarkers(why) => {
                let message = t!(
                    "Malformed conflict markers (%{why}). Fix this file in an external editor and return here.",
                    why = why
                )
                .into_owned();
                let detail = file
                    .text
                    .as_deref()
                    .map(|text| render_plain_code_block(text, cx).into_any_element());
                let row = h_flex().gap_2().child(
                    Button::new("focused-malformed-reload")
                        .small()
                        .outline()
                        .label(t!("Reload").into_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.reread(cx))),
                );
                (message, detail, row)
            }
            UnmergedKind::Content => unreachable!("handled by render_focused_hunk"),
        };

        let proposal_card = proposal.map(|p| {
            let p_path = path_owned.clone();
            let p_id = p.id;
            let choice_label = match p.choice {
                ProposalChoice::KeepFile => t!("Keep File"),
                ProposalChoice::DeleteFile => t!("Delete File"),
                ProposalChoice::Current => t!("Keep Current"),
                ProposalChoice::Incoming => t!("Keep Incoming"),
                _ => t!("Apply"),
            }
            .into_owned();
            v_flex()
                .p_3()
                .gap_2()
                .rounded(theme.radius_lg)
                .bg(theme.group_box)
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Icon::new(IconName::Bot).xsmall().text_color(theme.info))
                        .child(
                            div().text_xs().font_medium().child(
                                t!(
                                    "%{by} suggests: %{choice}",
                                    by = p.by,
                                    choice = choice_label
                                )
                                .into_owned(),
                            ),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new(SharedString::from(format!("apply-sp-{p_id}")))
                                .xsmall()
                                .primary()
                                .label(t!("Apply").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_apply_special_proposal(p_path.clone(), window, cx)
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("dismiss-sp-{p_id}")))
                                .xsmall()
                                .ghost()
                                .label(t!("Dismiss").into_owned())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.conflict_dismiss_proposal(p_id, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(p.rationale.clone()),
                )
        });

        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .child(item_header)
            .child(
                v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .small()
                                    .text_color(theme.warning),
                            )
                            .child(div().text_sm().font_medium().child(summary)),
                    )
                    .children(detail_block)
                    .children(proposal_card)
                    .child(actions),
            )
            .into_any_element()
    }

    /// Renders the persistent Ready to Push completion screen after a PR merge/rebase finishes locally.
    fn render_ready_to_push_card(&self, cx: &Context<Self>) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let ready = mode.ready_to_push.as_ref().expect("in ready-to-push state");
        let theme = cx.theme();
        let branch = ready.session.branch.clone();
        let base = ready.session.base.clone();
        let remote_ref = format!("origin/{branch}");

        let title = if ready.clean {
            match ready.session.strategy {
                ResolveStrategy::Merge => t!("Merged cleanly — ready to push").into_owned(),
                ResolveStrategy::Rebase => t!("Rebased cleanly — ready to push").into_owned(),
            }
        } else {
            t!("%{op} complete — ready to push", op = ready.op_name).into_owned()
        };

        let destination_text = match ready.session.strategy {
            ResolveStrategy::Merge => t!(
                "Pushes the merge commit resolving conflicts with %{base} to",
                base = base
            )
            .into_owned(),
            ResolveStrategy::Rebase => t!(
                "Rebased onto %{base}. Pushes using --force-with-lease to",
                base = base
            )
            .into_owned(),
        };

        let push_label = if ready.pushing {
            t!("Pushing…").into_owned()
        } else {
            match ready.session.strategy {
                ResolveStrategy::Merge => t!("Push %{branch}", branch = branch).into_owned(),
                ResolveStrategy::Rebase => t!("Force-Push %{branch}", branch = branch).into_owned(),
            }
        };

        let dismiss_label = if ready.session.managed {
            t!("Discard…").into_owned()
        } else {
            t!("Close Without Pushing").into_owned()
        };

        let preview_text = ready
            .preview
            .as_deref()
            .unwrap_or("Loading commit summary…");

        v_flex()
            .w_full()
            .max_w(rems(56.0))
            .mx_auto()
            .p_6()
            .gap_4()
            .child(
                v_flex()
                    .p_5()
                    .gap_4()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        h_flex()
                            .gap_2p5()
                            .items_center()
                            .child(Icon::new(IconName::Check).small().text_color(theme.success))
                            .child(div().text_base().font_medium().child(title)),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .flex_wrap()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(destination_text)
                            .child(shell::code_chip(remote_ref, cx)),
                    )
                    .child(
                        v_flex()
                            .gap_1p5()
                            .pt_2()
                            .border_t_1()
                            .border_color(shell::hairline(theme))
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(theme.muted_foreground)
                                    .child(t!("What will be pushed").into_owned()),
                            )
                            .child(render_patch_box(preview_text, cx)),
                    )
                    .when_some(ready.error.as_ref(), |col, error| {
                        col.child(
                            v_flex()
                                .px_3()
                                .py_2()
                                .gap_1()
                                .rounded_md()
                                .border_1()
                                .border_color(theme.danger.opacity(0.45))
                                .bg(theme.danger.opacity(0.08))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(theme.danger)
                                        .child(t!("Push failed").into_owned()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(theme.mono_font_family.clone())
                                        .text_color(theme.foreground)
                                        .child(error.clone()),
                                ),
                        )
                    })
                    .child(
                        h_flex()
                            .pt_2()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("ready-push-branch")
                                    .small()
                                    .primary()
                                    .icon(IconName::ArrowUp)
                                    .disabled(ready.pushing)
                                    .label(push_label)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.conflict_push_ready(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("ready-discard-branch")
                                    .small()
                                    .ghost()
                                    .disabled(ready.pushing)
                                    .label(dismiss_label)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.conflict_discard_ready(window, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(t!("⌘↩ to push").into_owned()),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Renders the Commit Ready checkpoint card once every conflict in this commit is resolved.
    fn render_commit_ready_card(&self, cx: &Context<Self>) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        let diff = self.state.read(cx);
        let busy = mode.running.is_some();
        let has_more_commits = mode
            .state
            .commits
            .iter()
            .any(|c| c.status == CommitStatus::Pending);

        let title = if mode.empty_commit_pending {
            t!("Commit is empty after resolution").into_owned()
        } else if let Some(commit) = &mode.state.stopped_commit {
            t!(
                "Ready to apply %{sha}: %{subject}",
                sha = commit.short_sha,
                subject = commit.subject
            )
            .into_owned()
        } else {
            t!(
                "Ready to finish %{op}",
                op = mode.state.operation.kind_name().to_lowercase()
            )
            .into_owned()
        };

        let mut summary_rows: Vec<AnyElement> = Vec::new();
        for file in &mode.state.files {
            let detail = match &file.kind {
                UnmergedKind::Content => {
                    let count = file.hunks.len();
                    if count == 1 {
                        t!("1 conflict resolved").into_owned()
                    } else {
                        t!("%{count} conflicts resolved", count = count).into_owned()
                    }
                }
                _ => mode
                    .special_resolutions
                    .get(&file.path)
                    .map(|r| short_special_label(*r, &mode.state.sides))
                    .unwrap_or_else(|| t!("Pending").into_owned()),
            };
            let target_item = match &file.kind {
                UnmergedKind::Content => ConflictItem::Hunk {
                    path: file.path.clone(),
                    hunk_ix: 0,
                },
                _ => ConflictItem::Special {
                    path: file.path.clone(),
                },
            };
            summary_rows.push(
                h_flex()
                    .id(SharedString::from(format!("ready-file-{}", file.path)))
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .items_center()
                    .rounded_md()
                    .hover(|r| r.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.focus_conflict_item(target_item.clone(), cx);
                    }))
                    .child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .text_color(theme.success),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_family(theme.mono_font_family.clone())
                            .child(file.path.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(detail),
                    )
                    .into_any_element(),
            );
        }
        for path in &mode.staged_files {
            summary_rows.push(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .items_center()
                    .child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .text_color(theme.success),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_family(theme.mono_font_family.clone())
                            .child(path.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("Staged").into_owned()),
                    )
                    .into_any_element(),
            );
        }

        // Read-only commit message by default with a quiet "Edit message…" toggle.
        let message_section = mode.state.operation.can_continue().then(|| {
            let display_msg = mode
                .message_input
                .as_ref()
                .map(|input| input.read(cx).value().to_string())
                .or_else(|| mode.state.commit_message.clone())
                .unwrap_or_default();
            let first_line = display_msg.lines().next().unwrap_or("").trim().to_string();
            v_flex()
                .gap_1p5()
                .pt_2()
                .border_t_1()
                .border_color(shell::hairline(theme))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(theme.muted_foreground)
                                .child(t!("Commit message").into_owned()),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("conflict-edit-msg-toggle")
                                .xsmall()
                                .ghost()
                                .label(if mode.editing_message {
                                    t!("Done").into_owned()
                                } else {
                                    t!("Edit message…").into_owned()
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.conflict_toggle_message_edit(window, cx)
                                })),
                        ),
                )
                .when_else(
                    mode.editing_message,
                    |col| {
                        col.when_some(mode.message_input.as_ref(), |c, input| {
                            c.child(
                                div()
                                    .key_context("ConflictEditor")
                                    .font_family(theme.mono_font_family.clone())
                                    .child(Textarea::new(input)),
                            )
                        })
                    },
                    |col| {
                        col.child(div().text_sm().text_color(theme.foreground).child(
                            if first_line.is_empty() {
                                t!("(Default Git commit message)").into_owned()
                            } else {
                                first_line
                            },
                        ))
                    },
                )
        });

        let diff_preview_section = (!mode.empty_commit_pending).then(|| {
            let preview_text = mode.result_diff_preview.as_deref().unwrap_or("");
            v_flex()
                .gap_1p5()
                .pt_2()
                .border_t_1()
                .border_color(shell::hairline(theme))
                .child(
                    h_flex().items_center().child(
                        Button::new("conflict-toggle-result-diff")
                            .xsmall()
                            .ghost()
                            .icon(if mode.show_result_diff {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .label(t!("Resulting Diff Preview").into_owned())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let need_load = if let Some(mode) = &mut this.conflicts {
                                    mode.show_result_diff = !mode.show_result_diff;
                                    mode.show_result_diff && mode.result_diff_preview.is_none()
                                } else {
                                    false
                                };
                                if need_load {
                                    this.load_result_diff_preview(cx);
                                }
                                cx.notify();
                            })),
                    ),
                )
                .when(mode.show_result_diff, |col| {
                    col.child(render_patch_box(
                        if preview_text.is_empty() {
                            "No changes relative to HEAD."
                        } else {
                            preview_text
                        },
                        cx,
                    ))
                })
        });

        let has_buffered = !mode.state.files.is_empty();
        let primary_action = if mode.empty_commit_pending && mode.state.operation.can_skip() {
            Button::new("ready-skip-commit")
                .small()
                .primary()
                .disabled(busy)
                .label(t!("Skip Commit").into_owned())
                .on_click(cx.listener(|this, _, window, cx| this.conflict_skip_commit(window, cx)))
        } else {
            Button::new("ready-apply-continue")
                .small()
                .primary()
                .disabled(busy || !mode.can_apply_commit(diff))
                .label(continue_label(&mode.state.operation, has_more_commits))
                .on_click(cx.listener(|this, _, window, cx| this.conflict_continue(window, cx)))
        };

        v_flex()
            .w_full()
            .max_w(rems(56.0))
            .p_6()
            .gap_4()
            .child(
                v_flex()
                    .p_5()
                    .gap_4()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        h_flex()
                            .gap_2p5()
                            .items_center()
                            .child(
                                Icon::new(if mode.empty_commit_pending {
                                    IconName::TriangleAlert
                                } else {
                                    IconName::Check
                                })
                                .small()
                                .text_color(
                                    if mode.empty_commit_pending {
                                        theme.warning
                                    } else {
                                        theme.success
                                    },
                                ),
                            )
                            .child(div().text_base().font_medium().child(title)),
                    )
                    .when(!summary_rows.is_empty(), |col| {
                        col.child(v_flex().gap_0p5().children(summary_rows))
                    })
                    .children(message_section)
                    .children(diff_preview_section)
                    .child(
                        h_flex()
                            .pt_2()
                            .gap_2()
                            .items_center()
                            .child(primary_action)
                            .when(has_buffered && !mode.empty_commit_pending, |row| {
                                row.child(
                                    Button::new("ready-stage-only")
                                        .small()
                                        .outline()
                                        .disabled(busy)
                                        .label(t!("Write & Stage Only").into_owned())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.conflict_stage_file(None, window, cx)
                                        })),
                                )
                            })
                            .when(
                                mode.state.operation.can_skip() && !mode.empty_commit_pending,
                                |row| {
                                    row.child(
                                        Button::new("ready-skip-secondary")
                                            .small()
                                            .ghost()
                                            .disabled(busy)
                                            .label(t!("Skip Commit").into_owned())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.conflict_skip_commit(window, cx)
                                            })),
                                    )
                                },
                            ),
                    ),
            )
            .into_any_element()
    }

    /// The file the File view shows: the one with the conflict being decided, else the one selected, else the
    /// first with conflicts in it.
    fn merge_path(&self) -> Option<String> {
        let mode = self.conflicts.as_ref()?;
        let text_file = |path: &str| {
            mode.state
                .file(path)
                .is_some_and(|file| file.kind == UnmergedKind::Content && !file.hunks.is_empty())
        };
        match &mode.active_item {
            Some(ConflictItem::Hunk { path, .. }) => Some(path.clone()),
            Some(ConflictItem::Special { path }) => text_file(path).then(|| path.clone()),
            None => mode
                .selected_file
                .clone()
                .filter(|path| text_file(path))
                .or_else(|| {
                    mode.state
                        .files
                        .iter()
                        .find(|file| text_file(&file.path))
                        .map(|file| file.path.clone())
                }),
        }
    }

    /// Reads the File view's file's two sides in the background and lays it out, unless it's laid out from
    /// the file as it is now or being read already.
    pub(crate) fn ensure_merge_layout(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.merge_path() else {
            return;
        };
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        let Some(file) = mode.state.file(&path).cloned() else {
            return;
        };
        let fresh = mode
            .merge_layouts
            .get(&path)
            .is_some_and(|(fingerprint, _)| *fingerprint == file.fingerprint);
        if fresh || !mode.merge_loading.insert(path.clone()) {
            return;
        }
        let root = mode.state.root.clone();
        let task = cx.background_spawn(async move {
            let (current, incoming) = conflicts::side_texts(&root, &file.path);
            let layout = merge::layout(
                file.text.as_deref().unwrap_or(""),
                &file.hunks,
                current.as_deref(),
                incoming.as_deref(),
            );
            (file.fingerprint, layout)
        });
        cx.spawn(async move |this, cx| {
            let (fingerprint, layout) = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(mode) = &mut this.conflicts {
                    mode.merge_loading.remove(&path);
                    // Folds opened are kept by block, which a new layout numbers afresh.
                    mode.merge_unfolded
                        .retain(|(unfolded, _), _| *unfolded != path);
                    mode.merge_layouts
                        .insert(path.clone(), (fingerprint, Rc::new(layout)));
                    if let Some((focused, ix)) = mode.focused_hunk.clone()
                        && focused == path
                    {
                        this.merge_scroll_to(&focused, ix);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Scrolls the File view so conflict `hunk` of `path` is at the top, when that file is laid out.
    fn merge_scroll_to(&self, path: &str, hunk: usize) {
        let Some(mode) = &self.conflicts else {
            return;
        };
        let Some((_, layout)) = mode.merge_layouts.get(path) else {
            return;
        };
        let items = merge_items(layout, |block| {
            mode.merge_unfolded
                .get(&(path.to_string(), block))
                .copied()
                .unwrap_or(0)
        });
        if let Some(ix) = items
            .iter()
            .position(|item| matches!(item, MergeItem::Conflict { hunk: h, .. } if *h == hunk))
        {
            mode.merge_scroll.scroll_to_top_of_item(ix);
        }
    }

    /// The File view: the file whole in three panes, Current, the Result and Incoming, lined up block by block
    /// in one scroll. What git merged from one side is shaded as that side's, each conflict is its three panes
    /// with their arrows, and unchanged lines between fold away. `None` when the file isn't one with conflicts
    /// in its text, which the plain diff shows instead.
    pub(crate) fn render_merge_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let path = self.merge_path()?;
        let mode = self.conflicts.as_ref()?;
        let file = mode.state.file(&path)?;
        let theme = cx.theme();
        let diff = self.state.read(cx);
        let sides = &mode.state.sides;

        let resolved = file
            .hunks
            .iter()
            .filter(|hunk| diff.conflict_resolution(&path, hunk.index).is_some())
            .count();
        let layout = mode
            .merge_layouts
            .get(&path)
            .map(|(_, layout)| layout.clone());
        let summary = match &layout {
            Some(layout) if layout.merged() > 0 => t!(
                "%{resolved} of %{total} conflicts resolved · %{merged} changes merged without a conflict",
                resolved = resolved,
                total = file.hunks.len(),
                merged = layout.merged()
            ),
            _ => t!(
                "%{resolved} of %{total} conflicts resolved",
                resolved = resolved,
                total = file.hunks.len()
            ),
        }
        .into_owned();
        let header = h_flex()
            .px_4()
            .py_2()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(shell::hairline(theme))
            .child(shell::code_chip(path.clone(), cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(summary),
            )
            .child(
                Button::new("merge-prev")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronLeft)
                    .accessibility_label(t!("Previous Conflict").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.conflict_step(false, false, cx))),
            )
            .child(
                Button::new("merge-next")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronRight)
                    .accessibility_label(t!("Next Conflict").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.conflict_step(true, false, cx))),
            );
        let title = |name: String, detail: Option<&str>| {
            h_flex()
                .flex_1()
                .min_w_0()
                .px_3()
                .gap_2()
                .child(div().flex_none().font_medium().child(name))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .children(detail.map(str::to_string)),
                )
        };
        let titles = h_flex()
            .h(rems(1.9))
            .items_center()
            .text_xs()
            .bg(shell::recessed_colour(theme))
            .border_b_1()
            .border_color(shell::hairline(theme))
            .child(title(
                sides.current_title.clone(),
                sides.current_detail.as_deref(),
            ))
            .child(div().flex_none().w(rems(1.75)))
            .child(title(t!("Result").into_owned(), None))
            .child(div().flex_none().w(rems(1.75)))
            .child(title(
                sides.incoming_title.clone(),
                sides.incoming_detail.as_deref(),
            ));

        let Some(layout) = layout else {
            return Some(
                v_flex()
                    .size_full()
                    .child(header)
                    .child(
                        div()
                            .p_4()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(t!("Reading both sides of the file…").into_owned()),
                    )
                    .into_any_element(),
            );
        };

        // Where each block starts in the Result, which moves as conflicts are resolved.
        let mut result_starts = Vec::with_capacity(layout.blocks.len());
        let mut next = 1;
        for block in &layout.blocks {
            result_starts.push(next);
            next += match block {
                Block::Same { result, .. } | Block::Merged { result, .. } => result.len(),
                Block::Conflict { hunk, .. } => file.hunks.get(*hunk).map_or(0, |hunk| {
                    resolved_len(
                        hunk,
                        diff.conflict_resolution(&path, hunk.index),
                        diff.custom_resolution(&path, hunk.index)
                            .map(|text| text.as_ref()),
                    )
                }),
            };
        }

        let items = merge_items(&layout, |block| {
            mode.merge_unfolded
                .get(&(path.clone(), block))
                .copied()
                .unwrap_or(0)
        });
        let children = items.into_iter().map(|item| match item {
            MergeItem::Same { block, lines } => {
                let Some(Block::Same {
                    current, incoming, ..
                }) = layout.blocks.get(block)
                else {
                    return div().into_any_element();
                };
                let result_start = result_starts[block];
                let Block::Same { result, .. } = &layout.blocks[block] else {
                    unreachable!("matched above");
                };
                v_flex()
                    .w_full()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .children(lines.map(|offset| {
                        let text = layout.result[result.start + offset].as_str();
                        h_flex()
                            .w_full()
                            .items_stretch()
                            .child(div().flex_1().min_w_0().child(merge_line(
                                current.start + offset + 1,
                                text,
                                cx,
                            )))
                            .child(merge_gutter(cx))
                            .child(div().flex_1().min_w_0().child(merge_line(
                                result_start + offset,
                                text,
                                cx,
                            )))
                            .child(merge_gutter(cx))
                            .child(div().flex_1().min_w_0().child(merge_line(
                                incoming.start + offset + 1,
                                text,
                                cx,
                            )))
                    }))
                    .into_any_element()
            }
            MergeItem::Fold { block, lines } => {
                let key = (path.clone(), block);
                h_flex()
                    .id(SharedString::from(format!("merge-fold-{block}")))
                    .w_full()
                    .h(rems(1.6))
                    .justify_center()
                    .items_center()
                    .bg(shell::recessed_colour(theme))
                    .border_y_1()
                    .border_color(shell::hairline(theme))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(|row| row.text_color(theme.foreground))
                    .child(if lines.len() > MERGE_UNFOLD_STEP {
                        t!(
                            "⋯ %{n} unchanged lines · show %{step} more",
                            n = lines.len(),
                            step = MERGE_UNFOLD_STEP
                        )
                        .into_owned()
                    } else {
                        t!("⋯ %{n} unchanged lines", n = lines.len()).into_owned()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(mode) = &mut this.conflicts {
                            *mode.merge_unfolded.entry(key.clone()).or_insert(0) +=
                                MERGE_UNFOLD_STEP;
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            }
            MergeItem::Merged { block } => {
                let Some(Block::Merged {
                    from,
                    current,
                    result,
                    incoming,
                }) = layout.blocks.get(block)
                else {
                    return div().into_any_element();
                };
                let tint = match from {
                    MergedFrom::Current => theme.success,
                    MergedFrom::Incoming => theme.info,
                    MergedFrom::Both => theme.warning,
                };
                let column = |lines: &[String], range: &Range<usize>, first: usize| {
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .py_0p5()
                        .bg(tint.opacity(if range.is_empty() { 0.04 } else { 0.10 }))
                        .children(
                            lines
                                .get(range.clone())
                                .unwrap_or_default()
                                .iter()
                                .enumerate()
                                .map(|(n, line)| merge_line(first + n, line, cx)),
                        )
                };
                // A muted arrow says which way git carried the change, where a conflict has its buttons.
                let carried = |shown: bool, arrow: &'static str| {
                    merge_gutter(cx)
                        .pt_0p5()
                        .bg(tint.opacity(0.10))
                        .text_color(tint)
                        .when(shown, |gutter| gutter.child(arrow))
                };
                h_flex()
                    .w_full()
                    .items_stretch()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(column(&layout.current, current, current.start + 1))
                    .child(carried(
                        matches!(from, MergedFrom::Current | MergedFrom::Both),
                        "»",
                    ))
                    .child(column(&layout.result, result, result_starts[block]))
                    .child(carried(
                        matches!(from, MergedFrom::Incoming | MergedFrom::Both),
                        "«",
                    ))
                    .child(column(&layout.incoming, incoming, incoming.start + 1))
                    .into_any_element()
            }
            MergeItem::Conflict { block, hunk } => {
                let Some(Block::Conflict {
                    current, incoming, ..
                }) = layout.blocks.get(block)
                else {
                    return div().into_any_element();
                };
                let Some(hunk) = file.hunks.get(hunk) else {
                    return div().into_any_element();
                };
                let focused = mode.focused_hunk.as_ref() == Some(&(path.clone(), hunk.index));
                let editing = mode
                    .editing
                    .as_ref()
                    .filter(|edit| edit.path == path && edit.hunk_ix == hunk.index);
                let proposal = mode.proposal_for(&path, hunk.index);
                v_flex()
                    .id(SharedString::from(format!("merge-conflict-{}", hunk.index)))
                    .w_full()
                    .my_1()
                    .border_y_1()
                    .border_color(if focused { theme.ring } else { theme.border })
                    .child(self.render_hunk_panes(
                        &path,
                        hunk,
                        true,
                        PaneLines {
                            current: current.start + 1,
                            result: result_starts[block],
                            incoming: incoming.start + 1,
                        },
                        cx,
                    ))
                    .children(editing.map(|edit| {
                        div().p_2().child(self.render_inline_editor_card(
                            edit,
                            hunk,
                            proposal.and_then(|p| p.code.as_deref()),
                            cx,
                        ))
                    }))
                    .when(editing.is_none(), |item| {
                        item.children(proposal.map(|proposal| {
                            div()
                                .p_2()
                                .child(self.render_proposal_card(&path, hunk.index, proposal, cx))
                        }))
                    })
                    .into_any_element()
            }
        });

        Some(
            v_flex()
                .size_full()
                .child(header)
                .child(titles)
                .child(
                    v_flex()
                        .id("merge-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&mode.merge_scroll)
                        .children(children),
                )
                .into_any_element(),
        )
    }

    /// A conflict's three panes, as JetBrains' merge lays them out: each side shaded where it differs from the
    /// base (or, with no base, from the other side), and between them the Result, which » and « fill. Side by
    /// side, or stacked with ↓ and ↑ when there isn't room; `lines` numbers each pane's first line.
    fn render_hunk_panes(
        &self,
        path: &str,
        hunk: &ConflictHunk,
        side_by_side: bool,
        lines: PaneLines,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        let diff = self.state.read(cx);
        let hunk_ix = hunk.index;
        let path_owned = path.to_string();
        let resolution = diff.conflict_resolution(path, hunk_ix);
        let is_editing = mode
            .editing
            .as_ref()
            .is_some_and(|e| e.path == path && e.hunk_ix == hunk_ix);
        let cur_lines: Vec<&str> = lines_or_empty(&hunk.current);
        let inc_lines: Vec<&str> = lines_or_empty(&hunk.incoming);
        let base_lines: Option<Vec<&str>> = hunk.base.as_deref().map(lines_or_empty);
        let cur_from: &[&str] = base_lines.as_deref().unwrap_or(&inc_lines);
        let inc_from: &[&str] = base_lines.as_deref().unwrap_or(&cur_lines);
        let cur_changes = conflicts::changed_lines(
            hunk.base.as_deref().unwrap_or(&hunk.incoming),
            &hunk.current,
        );
        let inc_changes = conflicts::changed_lines(
            hunk.base.as_deref().unwrap_or(&hunk.current),
            &hunk.incoming,
        );
        let push_current = pushed(resolution, Side::Current);
        let push_incoming = pushed(resolution, Side::Incoming);
        let push_button = |side: Side, stacked: bool| {
            let next = pushed(resolution, side);
            let path = path_owned.clone();
            let (id, label, tooltip) = match (side, stacked) {
                (Side::Current, false) => ("push-current", "»", t!("Accept Current Change")),
                (Side::Current, true) => ("push-current", "↓", t!("Accept Current Change")),
                (Side::Incoming, false) => ("push-incoming", "«", t!("Accept Incoming Change")),
                (Side::Incoming, true) => ("push-incoming", "↑", t!("Accept Incoming Change")),
            };
            Button::new(id)
                .xsmall()
                .ghost()
                .label(label)
                .tooltip(tooltip.into_owned())
                // While the Result is being written, pushing a side would change it under the editor.
                .disabled(next.is_none() || is_editing)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(next) = next {
                        this.conflict_push_side(path.clone(), hunk_ix, next, window, cx);
                    }
                }))
        };
        let current_pane = render_side_column(
            SidePane {
                id: "current-side",
                title: &mode.state.sides.current_title,
                detail: mode.state.sides.current_detail.as_deref(),
                lines: &cur_lines,
                from: cur_from,
                changes: &cur_changes,
                start_line_no: lines.current,
                tint: theme.success,
                chosen: matches!(
                    resolution,
                    Some(DiffConflictResolution::Current | DiffConflictResolution::Both)
                ),
            },
            (!side_by_side).then(|| push_button(Side::Current, true).into_any_element()),
            cx,
        );
        let incoming_pane = render_side_column(
            SidePane {
                id: "incoming-side",
                title: &mode.state.sides.incoming_title,
                detail: mode.state.sides.incoming_detail.as_deref(),
                lines: &inc_lines,
                from: inc_from,
                changes: &inc_changes,
                start_line_no: lines.incoming,
                tint: theme.info,
                chosen: matches!(
                    resolution,
                    Some(DiffConflictResolution::Incoming | DiffConflictResolution::Both)
                ),
            },
            (!side_by_side).then(|| push_button(Side::Incoming, true).into_any_element()),
            cx,
        );
        let editor = mode.editing.as_ref().filter(|_| is_editing);
        let result_pane = self.render_result_column(path, hunk, editor, lines.result, cx);
        let gutter = |button: Button, active: bool| {
            v_flex()
                .flex_none()
                .w(rems(1.75))
                .pt(rems(1.9))
                .items_center()
                .border_r_1()
                .border_color(shell::hairline(theme))
                .bg(if active {
                    shell::recessed_colour(theme)
                } else {
                    theme.transparent
                })
                .child(button)
        };

        if side_by_side {
            h_flex()
                .w_full()
                .items_stretch()
                .child(div().flex_1().min_w_0().child(current_pane))
                .child(
                    gutter(push_button(Side::Current, false), push_current.is_some()).border_l_1(),
                )
                .child(div().flex_1().min_w_0().child(result_pane))
                .child(
                    gutter(push_button(Side::Incoming, false), push_incoming.is_some())
                        .border_l_1(),
                )
                .child(div().flex_1().min_w_0().child(incoming_pane))
                .into_any_element()
        } else {
            v_flex()
                .w_full()
                .child(
                    div()
                        .w_full()
                        .border_b_1()
                        .border_color(shell::hairline(theme))
                        .child(current_pane),
                )
                .child(
                    div()
                        .w_full()
                        .border_b_1()
                        .border_color(shell::hairline(theme))
                        .child(result_pane),
                )
                .child(incoming_pane)
                .into_any_element()
        }
    }

    /// The middle pane: what this conflict resolves to, written in place while editing; unresolved, the
    /// base it started from, or a word on how to fill it.
    fn render_result_column(
        &self,
        path: &str,
        hunk: &ConflictHunk,
        editor: Option<&EditingConflict>,
        first_line: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let ix = hunk.index;
        let diff = self.state.read(cx);
        let resolution = diff.conflict_resolution(path, ix);
        let custom = diff.custom_resolution(path, ix).map(|text| text.as_ref());
        let sides = &self
            .conflicts
            .as_ref()
            .expect("in conflict mode")
            .state
            .sides;
        // Each part of the Result, shaded by the side it came from, as the side panes are.
        let parts: Vec<(&str, Option<Hsla>)> = match resolution {
            Some(DiffConflictResolution::Current) => vec![(&hunk.current, Some(theme.success))],
            Some(DiffConflictResolution::Incoming) => vec![(&hunk.incoming, Some(theme.info))],
            Some(DiffConflictResolution::Both) => vec![
                (&hunk.current, Some(theme.success)),
                (&hunk.incoming, Some(theme.info)),
            ],
            Some(DiffConflictResolution::Custom) => vec![(custom.unwrap_or(""), None)],
            _ => Vec::new(),
        };
        let path_undo = path.to_string();
        let path_edit = path.to_string();
        let header = h_flex()
            .h(rems(1.9))
            .px_3()
            .gap_2()
            .items_center()
            .bg(if resolution.is_some() {
                theme.success.opacity(0.10)
            } else {
                theme.danger.opacity(0.08)
            })
            .border_b_1()
            .border_color(shell::hairline(theme))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_medium()
                    .text_color(theme.foreground)
                    .child(t!("Result").into_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(match (editor.is_some(), resolution) {
                        (true, _) => t!("Editing").into_owned(),
                        (false, Some(res)) => short_resolution_label(res, sides),
                        (false, None) => t!("Unresolved").into_owned(),
                    }),
            )
            .when(editor.is_none(), |row| {
                row.child(
                    Button::new("result-edit")
                        .xsmall()
                        .ghost()
                        .label(t!("Edit").into_owned())
                        .tooltip(t!("Edit Conflict…").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.conflict_start_edit(
                                Some((path_edit.clone(), ix)),
                                None,
                                window,
                                cx,
                            )
                        })),
                )
            })
            .when(editor.is_none() && resolution.is_some(), |row| {
                row.child(
                    Button::new("result-undo")
                        .xsmall()
                        .ghost()
                        .label(t!("Undo").into_owned())
                        .tooltip(t!("Undo Conflict Resolution").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.conflict_choose_hunk(path_undo.clone(), ix, None, window, cx)
                        })),
                )
            });

        let body = if let Some(edit) = editor {
            div()
                .key_context("ConflictEditor")
                .w_full()
                .p_1p5()
                .font_family(theme.mono_font_family.clone())
                .child(Textarea::new(&edit.input))
                .into_any_element()
        } else {
            let path_click = path.to_string();
            let lines: Vec<(String, Option<Hsla>)> = parts
                .iter()
                .flat_map(|(text, tint)| {
                    lines_or_empty(text)
                        .into_iter()
                        .map(move |line| (line.to_string(), *tint))
                })
                .collect();
            let unresolved = resolution.is_none();
            let shown: Vec<(String, Option<Hsla>)> = if unresolved {
                hunk.base
                    .as_deref()
                    .map(|base| {
                        lines_or_empty(base)
                            .into_iter()
                            .map(|line| (line.to_string(), None))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                lines
            };
            v_flex()
                .id("result-body")
                .w_full()
                .py_1()
                .cursor_text()
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .when(unresolved, |col| {
                    col.child(
                        div()
                            .px_3()
                            .pb_1()
                            .font_family(theme.font_family.clone())
                            .italic()
                            .text_color(theme.muted_foreground)
                            .child(if hunk.base.is_some() {
                                t!("Not resolved yet: the base is shown. Push a side in, or click to write it.")
                                    .into_owned()
                            } else {
                                t!("Not resolved yet. Push a side in, or click to write it.")
                                    .into_owned()
                            }),
                    )
                })
                .when(!unresolved && shown.is_empty(), |col| {
                    col.child(
                        div()
                            .px_3()
                            .italic()
                            .text_color(theme.muted_foreground)
                            .child(t!("(deleted / empty)").into_owned()),
                    )
                })
                .children(shown.into_iter().enumerate().map(|(n, (line, tint))| {
                    h_flex()
                        .w_full()
                        .px_2p5()
                        .gap_2()
                        .items_start()
                        .when_some(tint, |row, tint| row.bg(tint.opacity(0.10)))
                        .child(
                            div()
                                .w_8()
                                .flex_none()
                                .text_right()
                                .text_color(theme.muted_foreground)
                                .child(format!("{}", first_line + n)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(if unresolved {
                                    theme.muted_foreground
                                } else {
                                    theme.foreground
                                })
                                .child(if line.is_empty() { " ".to_string() } else { line }),
                        )
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.conflict_start_edit(Some((path_click.clone(), ix)), None, window, cx)
                }))
                .into_any_element()
        };

        v_flex()
            .id("result-side")
            .w_full()
            .h_full()
            .when(resolution.is_none() && editor.is_none(), |col| {
                col.bg(theme.danger.opacity(0.04))
            })
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_inline_editor_card(
        &self,
        edit: &EditingConflict,
        hunk: &ConflictHunk,
        proposal_code: Option<&str>,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let edit_path = &edit.path;
        let edit_ix = edit.hunk_ix;
        let input = &edit.input;
        let warning = edit.warning.as_deref();
        let seed_button = |id: &'static str, label: String, text: String| {
            let input = input.clone();
            shell::chip(false, cx)
                .id(SharedString::from(format!(
                    "seed-{id}-{edit_path}-{edit_ix}"
                )))
                .child(label)
                .on_click(move |_, window, cx| {
                    input.update(cx, |state, cx| {
                        state.set_value(text.clone(), window, cx);
                    });
                })
        };
        v_flex()
            .key_context("ConflictEditor")
            .p_3()
            .gap_2()
            .rounded(theme.radius_lg)
            .bg(theme.group_box)
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(t!("Start from:").into_owned()),
                    )
                    .child(seed_button(
                        "cur",
                        t!("Current").into_owned(),
                        seed_text(hunk, SeedKind::Current),
                    ))
                    .child(seed_button(
                        "inc",
                        t!("Incoming").into_owned(),
                        seed_text(hunk, SeedKind::Incoming),
                    ))
                    .child(seed_button(
                        "both",
                        t!("Both").into_owned(),
                        seed_text(hunk, SeedKind::Both),
                    ))
                    .when_some(hunk.base.clone(), |row, base| {
                        row.child(seed_button("base", t!("Base").into_owned(), base))
                    })
                    .when_some(proposal_code, |row, code| {
                        row.child(seed_button(
                            "agent",
                            t!("Agent").into_owned(),
                            code.to_string(),
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("⌘↩ Apply · ⎋ Cancel").into_owned()),
                    ),
            )
            .when_some(warning, |col, msg| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(msg.to_string()),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("conflict-edit-cancel")
                            .small()
                            .ghost()
                            .label(t!("Cancel").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.conflict_cancel_edit(window, cx)
                            })),
                    )
                    .child(
                        Button::new("conflict-edit-apply")
                            .small()
                            .primary()
                            .label(t!("Apply").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.conflict_apply_edit(window, cx)
                            })),
                    ),
            )
    }

    fn render_proposal_card(
        &self,
        path: &str,
        ix: usize,
        proposal: &ConflictProposal,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let choice_label = match proposal.choice {
            ProposalChoice::Current => t!("Keep Current"),
            ProposalChoice::Incoming => t!("Keep Incoming"),
            ProposalChoice::Both => t!("Keep Both"),
            ProposalChoice::Custom => t!("Custom Edit"),
            ProposalChoice::KeepFile => t!("Keep File"),
            ProposalChoice::DeleteFile => t!("Delete File"),
        }
        .into_owned();
        let p_path = path.to_string();
        let p_path_edit = p_path.clone();
        let p_code = proposal.code.clone();
        let p_id = proposal.id;
        let is_asking = self
            .conflicts
            .as_ref()
            .and_then(|m| m.interrogating.as_ref())
            .is_some_and(|i| i.target == PromptTarget::Proposal(p_id));
        let ask_box = is_asking.then(|| {
            let inter = self
                .conflicts
                .as_ref()
                .and_then(|m| m.interrogating.as_ref())
                .expect("checked");
            self.render_interrogate_box(&inter.input, cx)
        });
        v_flex()
            .p_3()
            .gap_2()
            .rounded(theme.radius_lg)
            .bg(theme.group_box)
            .border_1()
            .border_color(if is_asking { theme.info } else { theme.border })
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Icon::new(IconName::Bot).xsmall().text_color(theme.info))
                    .child(
                        div().text_xs().font_medium().child(
                            t!(
                                "%{by} suggests: %{choice}",
                                by = proposal.by,
                                choice = choice_label
                            )
                            .into_owned(),
                        ),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new(SharedString::from(format!("apply-prop-{p_id}")))
                            .xsmall()
                            .primary()
                            .label(t!("Apply").into_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.conflict_apply_proposal(Some((p_path.clone(), ix)), window, cx)
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("edit-prop-{p_id}")))
                            .xsmall()
                            .outline()
                            .label(t!("Edit").into_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.conflict_start_edit(
                                    Some((p_path_edit.clone(), ix)),
                                    p_code.clone(),
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("ask-prop-{p_id}")))
                            .xsmall()
                            .when_else(is_asking, |b| b.outline(), |b| b.ghost())
                            .label(t!("Ask…").into_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.conflict_start_interrogate(p_id, window, cx)
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("dismiss-prop-{p_id}")))
                            .xsmall()
                            .ghost()
                            .label(t!("Dismiss").into_owned())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.conflict_dismiss_proposal(p_id, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(proposal.rationale.clone()),
            )
            .when_some(proposal.code.clone(), |col, code| {
                col.child(
                    div()
                        .p_2()
                        .rounded(theme.radius)
                        .bg(theme.background)
                        .border_1()
                        .border_color(shell::hairline(theme))
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .child(code),
                )
            })
            .children(ask_box)
    }

    /// Renders a banner above the File-mode `Diff` when a special conflict is selected or all
    /// conflicts are ready to apply.
    pub(crate) fn render_conflict_banner(&self, cx: &Context<Self>) -> Option<Div> {
        let mode = self.conflicts.as_ref()?;
        let theme = cx.theme();
        let diff = self.state.read(cx);
        let busy = mode.running.is_some();
        let has_more_commits = mode
            .state
            .commits
            .iter()
            .any(|c| c.status == CommitStatus::Pending);

        if mode.can_apply_commit(diff) {
            return Some(
                h_flex()
                    .px_4()
                    .py_2p5()
                    .gap_3()
                    .items_center()
                    .bg(theme.group_box)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(Icon::new(IconName::Check).small().text_color(theme.success))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .child(t!("All conflicts in this commit are resolved.").into_owned()),
                    )
                    .child(
                        Button::new("banner-continue")
                            .small()
                            .primary()
                            .disabled(busy)
                            .label(continue_label(&mode.state.operation, has_more_commits))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.conflict_continue(window, cx)
                            })),
                    ),
            );
        }

        let path = mode
            .selected_file
            .as_deref()
            .or_else(|| mode.state.files.first().map(|f| f.path.as_str()))?;
        let file = mode.state.file(path)?;
        let file_path = file.path.clone();

        match &file.kind {
            UnmergedKind::Content => None,
            UnmergedKind::ModifyDelete { kept } => {
                let message = match kept {
                    ConflictSide::Current => t!(
                        "%{path} was modified in %{cur} and deleted in %{inc}.",
                        path = file.path,
                        cur = mode.state.sides.current_title,
                        inc = mode.state.sides.incoming_title
                    ),
                    ConflictSide::Incoming => t!(
                        "%{path} was deleted in %{cur} and modified in %{inc}.",
                        path = file.path,
                        cur = mode.state.sides.current_title,
                        inc = mode.state.sides.incoming_title
                    ),
                }
                .into_owned();
                let keep_path = file_path.clone();
                let del_path = file_path;
                Some(
                    h_flex()
                        .px_4()
                        .py_2p5()
                        .gap_2()
                        .items_center()
                        .bg(theme.group_box)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .small()
                                .flex_none()
                                .text_color(theme.warning),
                        )
                        .child(div().flex_1().min_w_0().text_sm().child(message))
                        .child(
                            Button::new("special-keep")
                                .small()
                                .flex_none()
                                .outline()
                                .disabled(busy)
                                .label(t!("Keep File").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_choose_special(
                                        keep_path.clone(),
                                        Some(SpecialResolution::KeepFile),
                                        window,
                                        cx,
                                    )
                                })),
                        )
                        .child(
                            Button::new("special-delete")
                                .small()
                                .flex_none()
                                .outline()
                                .danger()
                                .disabled(busy)
                                .label(t!("Delete File").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_choose_special(
                                        del_path.clone(),
                                        Some(SpecialResolution::DeleteFile),
                                        window,
                                        cx,
                                    )
                                })),
                        ),
                )
            }
            UnmergedKind::BothDeleted => {
                let del_path = file_path;
                Some(
                    h_flex()
                        .px_4()
                        .py_2p5()
                        .gap_2()
                        .items_center()
                        .bg(theme.group_box)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div().flex_1().text_sm().child(
                                t!("%{path} was deleted on both sides.", path = file.path)
                                    .into_owned(),
                            ),
                        )
                        .child(
                            Button::new("special-delete-both")
                                .small()
                                .danger()
                                .disabled(busy)
                                .label(t!("Delete File").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_choose_special(
                                        del_path.clone(),
                                        Some(SpecialResolution::DeleteFile),
                                        window,
                                        cx,
                                    )
                                })),
                        ),
                )
            }
            UnmergedKind::Binary => {
                let ours_path = file_path.clone();
                let theirs_path = file_path;
                Some(
                    h_flex()
                        .px_4()
                        .py_2p5()
                        .gap_2()
                        .items_center()
                        .bg(theme.group_box)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div().flex_1().text_sm().child(
                                t!(
                                    "%{path} is a binary file and cannot be merged line by line.",
                                    path = file.path
                                )
                                .into_owned(),
                            ),
                        )
                        .child(
                            Button::new("special-ours")
                                .small()
                                .outline()
                                .disabled(busy)
                                .label(
                                    t!("Keep %{side}", side = mode.state.sides.current_title)
                                        .into_owned(),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_choose_special(
                                        ours_path.clone(),
                                        Some(SpecialResolution::KeepCurrent),
                                        window,
                                        cx,
                                    )
                                })),
                        )
                        .child(
                            Button::new("special-theirs")
                                .small()
                                .outline()
                                .disabled(busy)
                                .label(
                                    t!("Keep %{side}", side = mode.state.sides.incoming_title)
                                        .into_owned(),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_choose_special(
                                        theirs_path.clone(),
                                        Some(SpecialResolution::KeepIncoming),
                                        window,
                                        cx,
                                    )
                                })),
                        ),
                )
            }
            UnmergedKind::MalformedMarkers(why) => Some(
                h_flex()
                    .px_4()
                    .py_2p5()
                    .gap_2()
                    .items_center()
                    .bg(theme.group_box)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .small()
                            .text_color(theme.danger),
                    )
                    .child(
                        div().flex_1().text_sm().child(
                            t!(
                                "%{path} has malformed conflict markers (%{why}). Fix it in an external editor and return here.",
                                path = file.path,
                                why = why
                            )
                            .into_owned(),
                        ),
                    ),
            ),
        }
    }

    /// Renders optional inline body beneath a conflict hunk header in File mode: either the
    /// inline custom editor or an Agent resolution proposal card.
    pub(crate) fn conflict_hunk_body_renderer(
        &self,
        cx: &Context<Self>,
    ) -> impl Fn(&SharedString, usize, &mut Window, &mut App) -> Option<AnyElement> + 'static {
        let mode = self.conflicts.as_ref();
        let editing = mode.and_then(|m| {
            m.editing.as_ref().map(|e| {
                let hunk = m
                    .state
                    .file(&e.path)
                    .and_then(|f| f.hunks.get(e.hunk_ix))
                    .cloned();
                (
                    e.path.clone(),
                    e.hunk_ix,
                    e.input.clone(),
                    e.warning.clone(),
                    hunk,
                )
            })
        });
        let proposals: HashMap<(String, usize), ConflictProposal> = mode
            .map(|m| {
                let mut map = HashMap::new();
                for file in &m.state.files {
                    for hunk in &file.hunks {
                        if let Some(p) = m.proposal_for(&file.path, hunk.index) {
                            map.insert((file.path.clone(), hunk.index), p.clone());
                        }
                    }
                }
                map
            })
            .unwrap_or_default();
        let view = cx.entity().downgrade();

        move |path: &SharedString, ix: usize, _: &mut Window, cx: &mut App| {
            let theme = cx.theme();
            if let Some((ref edit_path, edit_ix, ref input, ref warning, ref hunk)) = editing
                && edit_path == path.as_str()
                && edit_ix == ix
            {
                let seed_button = |id: &'static str, label: String, kind: SeedKind| {
                    let input = input.clone();
                    let text = hunk
                        .as_ref()
                        .map(|h| seed_text(h, kind))
                        .unwrap_or_default();
                    shell::chip(false, cx)
                        .id(SharedString::from(format!(
                            "seed-file-{id}-{edit_path}-{edit_ix}"
                        )))
                        .child(label)
                        .on_click(move |_, window, cx| {
                            input.update(cx, |state, cx| {
                                state.set_value(text.clone(), window, cx);
                            });
                        })
                };
                let apply_view = view.clone();
                let cancel_view = view.clone();
                return Some(
                    v_flex()
                        .key_context("ConflictEditor")
                        .mx_3()
                        .my_2()
                        .p_3()
                        .gap_2()
                        .rounded(theme.radius_lg)
                        .bg(theme.group_box)
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(theme.muted_foreground)
                                        .child(t!("Start from:").into_owned()),
                                )
                                .child(seed_button(
                                    "cur",
                                    t!("Current").into_owned(),
                                    SeedKind::Current,
                                ))
                                .child(seed_button(
                                    "inc",
                                    t!("Incoming").into_owned(),
                                    SeedKind::Incoming,
                                ))
                                .child(seed_button("both", t!("Both").into_owned(), SeedKind::Both))
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(t!("⌘↩ Apply · ⎋ Cancel").into_owned()),
                                ),
                        )
                        .child(
                            div()
                                .font_family(theme.mono_font_family.clone())
                                .child(Textarea::new(input)),
                        )
                        .when_some(warning.clone(), |col, msg| {
                            col.child(div().text_xs().text_color(theme.danger).child(msg))
                        })
                        .child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("conflict-edit-cancel-file")
                                        .small()
                                        .ghost()
                                        .label(t!("Cancel").into_owned())
                                        .on_click(move |_, window, cx| {
                                            let _ = cancel_view.update(cx, |this, cx| {
                                                this.conflict_cancel_edit(window, cx)
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("conflict-edit-apply-file")
                                        .small()
                                        .primary()
                                        .label(t!("Apply").into_owned())
                                        .on_click(move |_, window, cx| {
                                            let _ = apply_view.update(cx, |this, cx| {
                                                this.conflict_apply_edit(window, cx)
                                            });
                                        }),
                                ),
                        )
                        .into_any_element(),
                );
            }

            if let Some(proposal) = proposals.get(&(path.to_string(), ix)) {
                let choice_label = match proposal.choice {
                    ProposalChoice::Current => t!("Accept Current"),
                    ProposalChoice::Incoming => t!("Accept Incoming"),
                    ProposalChoice::Both => t!("Accept Both"),
                    ProposalChoice::Custom => t!("Custom Edit"),
                    ProposalChoice::KeepFile => t!("Keep File"),
                    ProposalChoice::DeleteFile => t!("Delete File"),
                }
                .into_owned();
                let apply_view = view.clone();
                let edit_view = view.clone();
                let dismiss_view = view.clone();
                let p_path = path.to_string();
                let p_path_edit = p_path.clone();
                let p_code = proposal.code.clone();
                let p_id = proposal.id;
                return Some(
                    v_flex()
                        .mx_3()
                        .my_2()
                        .p_3()
                        .gap_2()
                        .rounded(theme.radius_lg)
                        .bg(theme.group_box)
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(Icon::new(IconName::Bot).xsmall().text_color(theme.info))
                                .child(
                                    div().text_xs().font_medium().child(
                                        t!(
                                            "%{by} suggests: %{choice}",
                                            by = proposal.by,
                                            choice = choice_label
                                        )
                                        .into_owned(),
                                    ),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "apply-prop-file-{p_id}"
                                    )))
                                    .xsmall()
                                    .primary()
                                    .label(t!("Apply").into_owned())
                                    .on_click(
                                        move |_, window, cx| {
                                            let _ = apply_view.update(cx, |this, cx| {
                                                this.conflict_apply_proposal(
                                                    Some((p_path.clone(), ix)),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        },
                                    ),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "edit-prop-file-{p_id}"
                                    )))
                                    .xsmall()
                                    .outline()
                                    .label(t!("Edit").into_owned())
                                    .on_click(
                                        move |_, window, cx| {
                                            let _ = edit_view.update(cx, |this, cx| {
                                                this.conflict_start_edit(
                                                    Some((p_path_edit.clone(), ix)),
                                                    p_code.clone(),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        },
                                    ),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "dismiss-prop-file-{p_id}"
                                    )))
                                    .xsmall()
                                    .ghost()
                                    .label(t!("Dismiss").into_owned())
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = dismiss_view.update(cx, |this, cx| {
                                                this.conflict_dismiss_proposal(p_id, cx)
                                            });
                                        },
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(proposal.rationale.clone()),
                        )
                        .when_some(proposal.code.clone(), |col, code| {
                            col.child(
                                div()
                                    .p_2()
                                    .rounded(theme.radius)
                                    .bg(theme.background)
                                    .border_1()
                                    .border_color(shell::hairline(theme))
                                    .font_family(theme.mono_font_family.clone())
                                    .text_xs()
                                    .child(code),
                            )
                        })
                        .into_any_element(),
                );
            }

            None
        }
    }
}

fn this_state_or_placeholder(state: &Entity<DiffState>) -> Entity<DiffState> {
    state.clone()
}

// ============================================================================
// Side-by-Side & Code Rendering Helpers
// ============================================================================

pub(crate) fn lines_or_empty(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.lines().collect()
    }
}

/// Unchanged lines the File view keeps in sight on each side of a change; the rest of a run folds away.
const MERGE_CONTEXT: usize = 3;
/// Lines a click on a fold opens, so a long file never draws thousands of rows at once.
pub(crate) const MERGE_UNFOLD_STEP: usize = 200;

/// One child of the File view's scroll, so stepping to a conflict can scroll to it by its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergeItem {
    /// Lines of a `Same` block, as offsets into it.
    Same {
        block: usize,
        lines: Range<usize>,
    },
    /// Lines of a `Same` block folded away, as offsets into it.
    Fold {
        block: usize,
        lines: Range<usize>,
    },
    Merged {
        block: usize,
    },
    Conflict {
        block: usize,
        hunk: usize,
    },
}

/// The File view's children for `layout`: each change and conflict whole, and the unchanged lines between
/// them folded down to a few on each side, less the lines `opened` says were shown from the top of that run.
pub(crate) fn merge_items(
    layout: &merge::Layout,
    opened: impl Fn(usize) -> usize,
) -> Vec<MergeItem> {
    let last = layout.blocks.len().saturating_sub(1);
    let mut items = Vec::new();
    for (ix, block) in layout.blocks.iter().enumerate() {
        match block {
            Block::Same { result, .. } => {
                let len = result.len();
                let tail = if ix == last { 0 } else { MERGE_CONTEXT };
                let head = if ix == 0 { 0 } else { MERGE_CONTEXT } + opened(ix);
                // Folding away a line or two would save nothing.
                if len <= head + tail + 2 {
                    items.push(MergeItem::Same {
                        block: ix,
                        lines: 0..len,
                    });
                    continue;
                }
                if head > 0 {
                    items.push(MergeItem::Same {
                        block: ix,
                        lines: 0..head,
                    });
                }
                items.push(MergeItem::Fold {
                    block: ix,
                    lines: head..len - tail,
                });
                if tail > 0 {
                    items.push(MergeItem::Same {
                        block: ix,
                        lines: len - tail..len,
                    });
                }
            }
            Block::Merged { .. } => items.push(MergeItem::Merged { block: ix }),
            Block::Conflict { hunk, .. } => items.push(MergeItem::Conflict {
                block: ix,
                hunk: *hunk,
            }),
        }
    }
    items
}

/// How many lines a conflict puts in the Result as it's resolved now; unresolved, the base it shows.
fn resolved_len(
    hunk: &ConflictHunk,
    resolution: Option<DiffConflictResolution>,
    custom: Option<&str>,
) -> usize {
    let count = |text: &str| text.lines().count();
    match resolution {
        Some(DiffConflictResolution::Current) => count(&hunk.current),
        Some(DiffConflictResolution::Incoming) => count(&hunk.incoming),
        Some(DiffConflictResolution::Both) => count(&hunk.current) + count(&hunk.incoming),
        Some(DiffConflictResolution::Custom) => custom.map_or(0, count),
        _ => hunk.base.as_deref().map_or(0, count),
    }
}

/// A line in one of the File view's panes: its number and text, cut short rather than wrapped, so the panes
/// stay lined up.
pub(crate) fn merge_line(number: usize, text: &str, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .px_2p5()
        .gap_2()
        .child(
            div()
                .w_8()
                .flex_none()
                .text_right()
                .text_color(theme.muted_foreground)
                .child(number.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(if text.is_empty() {
                    " ".to_string()
                } else {
                    text.to_string()
                }),
        )
}

/// The strip between two of the File view's panes, where a conflict's arrows are.
pub(crate) fn merge_gutter(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .flex_none()
        .w(rems(1.75))
        .items_center()
        .border_l_1()
        .border_r_1()
        .border_color(shell::hairline(theme))
}

/// Which side of a conflict a gutter arrow pushes into the Result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Current,
    Incoming,
}

/// What the Result becomes when `side` is pushed into it: that side alone, or after the other side
/// is already in, both, as JetBrains appends the second. `None` when that side is in it already.
fn pushed(
    resolution: Option<DiffConflictResolution>,
    side: Side,
) -> Option<DiffConflictResolution> {
    use DiffConflictResolution::{Both, Current, Incoming};
    match (side, resolution) {
        (_, Some(Both)) | (Side::Current, Some(Current)) | (Side::Incoming, Some(Incoming)) => None,
        (Side::Current, Some(Incoming)) | (Side::Incoming, Some(Current)) => Some(Both),
        (Side::Current, _) => Some(Current),
        (Side::Incoming, _) => Some(Incoming),
    }
}

/// The line number each of a conflict's three panes starts at.
struct PaneLines {
    current: usize,
    result: usize,
    incoming: usize,
}

/// One side of a conflict as its pane shows it.
pub(crate) struct SidePane<'a> {
    pub(crate) id: &'static str,
    pub(crate) title: &'a str,
    pub(crate) detail: Option<&'a str>,
    pub(crate) lines: &'a [&'a str],
    /// What the side is compared with: the base, or the other side when there's no base.
    pub(crate) from: &'a [&'a str],
    pub(crate) changes: &'a [conflicts::LineChange],
    pub(crate) start_line_no: usize,
    pub(crate) tint: Hsla,
    /// The side is in the Result.
    pub(crate) chosen: bool,
}

pub(crate) fn render_side_column(
    pane: SidePane<'_>,
    push: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let SidePane {
        id,
        title,
        detail,
        lines,
        from,
        changes,
        start_line_no,
        tint,
        chosen,
    } = pane;
    let header = h_flex()
        .h(rems(1.9))
        .px_3()
        .gap_2()
        .items_center()
        .bg(tint.opacity(if chosen { 0.22 } else { 0.12 }))
        .border_b_1()
        .border_color(shell::hairline(theme))
        .child(
            div()
                .flex_none()
                .text_xs()
                .font_medium()
                .text_color(theme.foreground)
                .child(title.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
                .children(detail.map(str::to_string)),
        )
        .when(chosen, |row| {
            row.child(
                Icon::new(IconName::Check)
                    .xsmall()
                    .text_color(theme.success),
            )
        })
        .children(push);

    let body = if lines.is_empty() {
        div()
            .px_3()
            .py_2()
            .text_xs()
            .italic()
            .text_color(theme.muted_foreground)
            .child(t!("(deleted / empty)").into_owned())
            .into_any_element()
    } else {
        v_flex()
            .w_full()
            .py_1()
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .children(lines.iter().enumerate().map(|(ix, line)| {
                let change = changes.get(ix).copied().unwrap_or(conflicts::LineChange {
                    changed: true,
                    was: None,
                });
                // A rewritten line highlights the words it changed; a line added where nothing was is
                // shaded whole, and one the side left alone isn't shaded at all.
                let content = match change.was.and_then(|was| from.get(was)) {
                    Some(old) if change.changed && !line.is_empty() => {
                        let (_, spans) = conflicts::inline_diff_spans(old, line);
                        let highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = spans
                            .into_iter()
                            .filter(|(_, changed)| *changed)
                            .map(|(range, _)| {
                                (
                                    range,
                                    HighlightStyle {
                                        background_color: Some(tint.opacity(0.30)),
                                        ..Default::default()
                                    },
                                )
                            })
                            .collect();
                        StyledText::new(line.to_string())
                            .with_highlights(highlights)
                            .into_any_element()
                    }
                    _ => div()
                        .child(if line.is_empty() {
                            " ".to_string()
                        } else {
                            (*line).to_string()
                        })
                        .into_any_element(),
                };
                h_flex()
                    .w_full()
                    .px_2p5()
                    .gap_2()
                    .items_start()
                    .when(change.changed, |row| row.bg(tint.opacity(0.10)))
                    .child(
                        div()
                            .w_8()
                            .flex_none()
                            .text_right()
                            .text_color(theme.muted_foreground)
                            .child(format!("{}", start_line_no + ix)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(if change.changed {
                                theme.foreground
                            } else {
                                theme.muted_foreground
                            })
                            .child(content),
                    )
            }))
            .into_any_element()
    };

    v_flex()
        .id(id)
        .w_full()
        .child(header)
        .child(body)
        .into_any_element()
}

fn render_context_lines(lines: &[&str], start_line: usize, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .w_full()
        .py_1()
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .children(lines.iter().enumerate().map(|(ix, raw)| {
            let line = raw.trim_end_matches(['\n', '\r']);
            h_flex()
                .w_full()
                .px_2p5()
                .gap_2()
                .child(
                    div()
                        .w_8()
                        .flex_none()
                        .text_right()
                        .text_color(theme.muted_foreground)
                        .child(format!("{}", start_line + ix)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(theme.muted_foreground)
                        .child(if line.is_empty() {
                            " ".to_string()
                        } else {
                            line.to_string()
                        }),
                )
        }))
}

fn render_plain_code_block(text: &str, cx: &App) -> Div {
    let theme = cx.theme();
    let lines: Vec<&str> = if text.is_empty() {
        vec!["(empty)"]
    } else {
        text.lines().collect()
    };
    v_flex()
        .w_full()
        .px_3()
        .py_1p5()
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .text_color(theme.foreground)
        .children(lines.into_iter().map(|line| {
            div().w_full().child(if line.is_empty() {
                " ".to_string()
            } else {
                line.to_string()
            })
        }))
}

fn render_patch_box(patch: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .w_full()
        .max_h(rems(18.0))
        .id("conflict-patch-preview")
        .overflow_y_scrollbar()
        .px_3()
        .py_2()
        .bg(theme.background)
        .border_t_1()
        .border_color(shell::hairline(theme))
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .children(patch.lines().take(200).map(|line| {
            let (color, bg) = if line.starts_with('+') && !line.starts_with("+++") {
                (theme.foreground, Some(theme.success.opacity(0.10)))
            } else if line.starts_with('-') && !line.starts_with("---") {
                (theme.foreground, Some(theme.danger.opacity(0.10)))
            } else if line.starts_with("@@") {
                (theme.info, None)
            } else {
                (theme.muted_foreground, None)
            };
            div()
                .w_full()
                .text_color(color)
                .when_some(bg, |d, b| d.bg(b))
                .child(if line.is_empty() {
                    " ".to_string()
                } else {
                    line.to_string()
                })
        }))
        .into_any_element()
}

fn render_merge_commits_box(
    current_label: &str,
    current_commits: &[CommitSummary],
    incoming_label: &str,
    incoming_commits: &[CommitSummary],
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let list_col = |heading: &str, commits: &[CommitSummary]| {
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(theme.muted_foreground)
                    .child(heading.to_string()),
            )
            .when_else(
                commits.is_empty(),
                |c| {
                    c.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("No commits touching this file.").into_owned()),
                    )
                },
                |c| {
                    c.children(commits.iter().map(|entry| {
                        h_flex()
                            .gap_1p5()
                            .text_xs()
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .child(entry.short_sha.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(entry.subject.clone()),
                            )
                    }))
                },
            )
    };
    h_flex()
        .w_full()
        .px_4()
        .py_2()
        .gap_4()
        .bg(theme.background)
        .border_t_1()
        .border_color(shell::hairline(theme))
        .child(list_col(current_label, current_commits))
        .child(list_col(incoming_label, incoming_commits))
}

fn format_bytes(size: Option<usize>) -> String {
    match size {
        None => "—".to_string(),
        Some(n) if n < 1024 => format!("{n} B"),
        Some(n) if n < 1024 * 1024 => format!("{:.1} KB", n as f64 / 1024.0),
        Some(n) => format!("{:.1} MB", n as f64 / (1024.0 * 1024.0)),
    }
}

// ============================================================================
// Pull Request Resolve Conflicts Setup & Push Dialogs
// ============================================================================

/// Opens the setup dialog to start resolving conflicts for `pull` in a local clone or managed
/// worktree. Remembers the last chosen Merge vs Rebase strategy in `state.toml`.
pub fn open_pr_resolve_dialog(
    pull: Pull,
    account: Option<redpen_core::Account>,
    clones: Vec<PathBuf>,
    default_clone_dest: Option<PathBuf>,
    window: &mut Window,
    cx: &mut App,
    on_ready: impl Fn(anyhow::Result<StartOutcome>, &mut Window, &mut App) + 'static,
) {
    let chosen_clone = Rc::new(Cell::new(0usize));
    let extra_clone: Rc<std::cell::RefCell<Option<PathBuf>>> =
        Rc::new(std::cell::RefCell::new(None));
    let clone_dest: Rc<std::cell::RefCell<Option<PathBuf>>> =
        Rc::new(std::cell::RefCell::new(default_clone_dest));
    let remembered_strategy =
        usize::from(crate::restore::conflict_strategy(cx).as_deref() == Some("rebase"));
    let chosen_strategy = Rc::new(Cell::new(remembered_strategy)); // 0 = Merge, 1 = Rebase
    let on_ready = Rc::new(on_ready);
    let started = Rc::new(Cell::new(false));
    let title = t!(
        "Resolve Conflicts in %{repo}#%{number}",
        repo = pull.repo,
        number = pull.number
    )
    .into_owned();
    let merge_option = t!(
        "Merge %{base} into %{branch}",
        base = pull.base,
        branch = pull.branch
    )
    .into_owned();
    let rebase_option = t!(
        "Rebase %{branch} onto %{base} — commit by commit (force-push with lease)",
        branch = pull.branch,
        base = pull.base
    )
    .into_owned();
    let repo_name = pull
        .repo
        .rsplit_once('/')
        .map_or(pull.repo.as_str(), |(_, name)| name)
        .to_string();

    let start = {
        let clones = clones.clone();
        let chosen_clone = chosen_clone.clone();
        let extra_clone = extra_clone.clone();
        let clone_dest = clone_dest.clone();
        let chosen_strategy = chosen_strategy.clone();
        let on_ready = on_ready.clone();
        let started = started.clone();
        let pull = pull.clone();
        let account = account.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| -> bool {
            if started.get() {
                return true;
            }
            let existing_clone = extra_clone
                .borrow()
                .clone()
                .or_else(|| clones.get(chosen_clone.get()).cloned());
            let dest_to_clone = if existing_clone.is_none() {
                clone_dest.borrow().clone()
            } else {
                None
            };
            if existing_clone.is_none() && dest_to_clone.is_none() {
                Toast::error(
                    t!(
                        "Choose a folder to clone %{repo} into, or pick an existing clone.",
                        repo = pull.repo
                    )
                    .into_owned(),
                )
                .show(window, cx);
                return false;
            }
            if existing_clone.is_none() && account.is_none() {
                Toast::error(
                    t!("The Account this pull request came from is gone, so it cannot be cloned.")
                        .into_owned(),
                )
                .show(window, cx);
                return false;
            }
            let Some(caches) = conflicts::resolve_folder() else {
                Toast::error(t!("Could not find Red Pen's cache folder.").into_owned())
                    .show(window, cx);
                return false;
            };
            started.set(true);
            let strategy = if chosen_strategy.get() == 1 {
                crate::restore::set_conflict_strategy("rebase", cx);
                ResolveStrategy::Rebase
            } else {
                crate::restore::set_conflict_strategy("merge", cx);
                ResolveStrategy::Merge
            };
            let repo = pull.repo.clone();
            let repo_for_record = repo.clone();
            let number = pull.number;
            let branch = pull.branch.clone();
            let base = pull.base.clone();
            let account = account.clone();
            let on_ready = on_ready.clone();
            let will_clone = existing_clone.is_none();
            if will_clone {
                Toast::new(t!("Cloning %{repo}…", repo = repo).into_owned())
                    .key("conflict-start")
                    .stays()
                    .show(window, cx);
            } else {
                Toast::new(t!("Preparing conflict worktree…").into_owned())
                    .key("conflict-start")
                    .show(window, cx);
            }
            let task = cx.background_spawn(async move {
                let remote = account
                    .as_ref()
                    .map(|acc| redpen_forges::remote(acc, &repo));
                let auth = remote.as_ref().and_then(|r| r.authorization.as_deref());
                let (clone_root, newly_cloned) = match (existing_clone, dest_to_clone) {
                    (Some(existing), _) => (existing, None),
                    (None, Some(dest)) => {
                        let remote = remote.as_ref().ok_or_else(|| {
                            anyhow::anyhow!("no account available to clone {repo}")
                        })?;
                        let cloned = conflicts::clone_repo(remote, &dest)?;
                        (cloned.clone(), Some(cloned))
                    }
                    (None, None) => unreachable!("checked above"),
                };
                let outcome = conflicts::start_pr_resolution(
                    &clone_root,
                    &caches,
                    &repo,
                    number,
                    &branch,
                    &base,
                    strategy,
                    auth,
                )
                .map_err(anyhow::Error::from)?;
                Ok::<_, anyhow::Error>((outcome, newly_cloned))
            });
            window
                .spawn(cx, async move |cx| {
                    let result = task.await;
                    let _ = cx.update(|window, cx| {
                        typecase::toast::dismiss("conflict-start", window, cx);
                        match result {
                            Ok((outcome, newly_cloned)) => {
                                if let Some(cloned) = newly_cloned {
                                    crate::clones::record(&repo_for_record, cloned, cx);
                                }
                                on_ready(Ok(outcome), window, cx);
                            }
                            Err(error) => on_ready(Err(error), window, cx),
                        }
                    });
                })
                .detach();
            true
        })
    };

    window.open_dialog(cx, move |dialog, window, cx| {
        let theme = cx.theme();
        let mut all_clones = clones.clone();
        if let Some(picked) = extra_clone.borrow().clone()
            && !all_clones.contains(&picked)
        {
            all_clones.insert(0, picked);
        }
        let clone_labels: Vec<String> = all_clones
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        let will_clone = clone_labels.is_empty();
        let chosen_clone_cb = chosen_clone.clone();
        let chosen_strategy_cb = chosen_strategy.clone();
        let extra_clone_btn = extra_clone.clone();
        let clone_dest_btn = clone_dest.clone();
        let repo_name_btn = repo_name.clone();
        let start_ok = start.clone();

        let clone_section = if will_clone {
            let dest_display = clone_dest
                .borrow()
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| t!("Choose a folder…").into_owned());
            v_flex()
                .gap_1p5()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(
                            t!(
                                "No local clone of %{repo} was found. Red Pen can clone it now:",
                                repo = pull.repo
                            )
                            .into_owned(),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(shell::code_chip(dest_display, cx)),
                        )
                        .child(
                            Button::new("change-clone-dest")
                                .small()
                                .outline()
                                .label(t!("Change Folder…").into_owned())
                                .on_click(move |_, window, cx| {
                                    let dest = clone_dest_btn.clone();
                                    let repo_name = repo_name_btn.clone();
                                    let picked = cx.prompt_for_paths(PathPromptOptions {
                                        files: false,
                                        directories: true,
                                        multiple: false,
                                        prompt: Some(t!("Clone Into").into_owned().into()),
                                    });
                                    window
                                        .spawn(cx, async move |cx| {
                                            if let Ok(Ok(Some(paths))) = picked.await
                                                && let Some(parent) = paths.into_iter().next()
                                            {
                                                *dest.borrow_mut() = Some(parent.join(&repo_name));
                                                let _ = cx.update(|_, cx| cx.refresh_windows());
                                            }
                                        })
                                        .detach();
                                }),
                        )
                        .child(
                            Button::new("choose-existing-clone")
                                .small()
                                .ghost()
                                .label(t!("Use Existing…").into_owned())
                                .on_click(move |_, window, cx| {
                                    let extra = extra_clone_btn.clone();
                                    let picked = cx.prompt_for_paths(PathPromptOptions {
                                        files: false,
                                        directories: true,
                                        multiple: false,
                                        prompt: Some(t!("Choose Clone").into_owned().into()),
                                    });
                                    window
                                        .spawn(cx, async move |cx| {
                                            if let Ok(Ok(Some(paths))) = picked.await
                                                && let Some(path) = paths.into_iter().next()
                                            {
                                                *extra.borrow_mut() = Some(path);
                                                let _ = cx.update(|_, cx| cx.refresh_windows());
                                            }
                                        })
                                        .detach();
                                }),
                        ),
                )
        } else {
            let idx = chosen_clone.get().min(clone_labels.len().saturating_sub(1));
            v_flex().child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div().flex_1().min_w_0().child(
                            Choice::new("pr-resolve-clone", clone_labels, Some(idx)).on_choose(
                                move |at, _, cx| {
                                    chosen_clone_cb.set(at);
                                    cx.refresh_windows();
                                },
                            ),
                        ),
                    )
                    .child(
                        Button::new("choose-other-clone")
                            .small()
                            .ghost()
                            .label(t!("Other…").into_owned())
                            .on_click(move |_, window, cx| {
                                let extra = extra_clone_btn.clone();
                                let picked = cx.prompt_for_paths(PathPromptOptions {
                                    files: false,
                                    directories: true,
                                    multiple: false,
                                    prompt: Some(t!("Choose Clone").into_owned().into()),
                                });
                                window
                                    .spawn(cx, async move |cx| {
                                        if let Ok(Ok(Some(paths))) = picked.await
                                            && let Some(path) = paths.into_iter().next()
                                        {
                                            *extra.borrow_mut() = Some(path);
                                            let _ = cx.update(|_, cx| cx.refresh_windows());
                                        }
                                    })
                                    .detach();
                            }),
                    ),
            )
        };

        let ok_label = if will_clone {
            t!("Clone and Resolve")
        } else {
            t!("Resolve Conflicts")
        }
        .into_owned();

        dialog
            .w(rems(38.).to_pixels(window.rem_size()))
            .title(title.clone())
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(theme.muted_foreground)
                                    .child(t!("Local clone").into_owned()),
                            )
                            .child(clone_section),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(theme.muted_foreground)
                                    .child(t!("Strategy").into_owned()),
                            )
                            .child(
                                Choice::new(
                                    "pr-resolve-strategy",
                                    [merge_option.clone(), rebase_option.clone()],
                                    Some(chosen_strategy.get()),
                                )
                                .on_choose(move |at, _, cx| {
                                    chosen_strategy_cb.set(at);
                                    cx.refresh_windows();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(
                                t!(
                                    "Red Pen uses a separate git worktree so your clone's current branch and uncommitted files stay untouched."
                                )
                                .into_owned(),
                            ),
                    ),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new()
                            .trigger(|button| button.label(t!("Cancel").into_owned())),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("start-resolve")
                                .primary()
                                .label(ok_label),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| start_ok(window, cx))
    });
}

#[cfg(test)]
mod tests {
    use super::{MergeItem, Side, merge_items, normalize_custom_resolution, pushed};
    use gpui_kit::component::diff::{DiffConflictResolution, DiffFile, DiffState};
    use gpui_kit::{AppContext as _, TestAppContext};
    use redpen_core::conflicts::parse_hunks;
    use redpen_core::merge;

    fn long_file() -> merge::Layout {
        let mut lines: Vec<String> = (0..40).map(|n| format!("line {n}")).collect();
        lines.insert(
            20,
            "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature".to_string(),
        );
        let working = lines.join("\n") + "\n";
        let hunks = parse_hunks(&working).expect("the markers parse");
        merge::layout(&working, &hunks, None, None)
    }

    #[test]
    fn the_file_view_folds_unchanged_lines_down_to_a_few_around_each_conflict() {
        let items = merge_items(&long_file(), |_| 0);
        assert_eq!(
            items,
            vec![
                MergeItem::Fold {
                    block: 0,
                    lines: 0..17
                },
                MergeItem::Same {
                    block: 0,
                    lines: 17..20
                },
                MergeItem::Conflict { block: 1, hunk: 0 },
                MergeItem::Same {
                    block: 2,
                    lines: 0..3
                },
                MergeItem::Fold {
                    block: 2,
                    lines: 3..20
                },
            ]
        );
    }

    #[test]
    fn opening_a_fold_shows_lines_from_its_top_and_all_of_them_once_few_are_left() {
        let items = merge_items(&long_file(), |block| if block == 0 { 10 } else { 0 });
        assert_eq!(
            items[..2],
            [
                MergeItem::Same {
                    block: 0,
                    lines: 0..10
                },
                MergeItem::Fold {
                    block: 0,
                    lines: 10..17
                },
            ]
        );
        let items = merge_items(&long_file(), |block| if block == 0 { 16 } else { 0 });
        assert_eq!(
            items[0],
            MergeItem::Same {
                block: 0,
                lines: 0..20
            }
        );
    }

    #[test]
    fn pushing_a_side_into_an_empty_result_takes_that_side() {
        assert_eq!(
            pushed(None, Side::Current),
            Some(DiffConflictResolution::Current)
        );
        assert_eq!(
            pushed(None, Side::Incoming),
            Some(DiffConflictResolution::Incoming)
        );
    }

    #[test]
    fn pushing_the_second_side_keeps_both_and_pushing_one_already_in_does_nothing() {
        use DiffConflictResolution::{Both, Current, Custom, Incoming};
        assert_eq!(pushed(Some(Incoming), Side::Current), Some(Both));
        assert_eq!(pushed(Some(Current), Side::Incoming), Some(Both));
        assert_eq!(pushed(Some(Current), Side::Current), None);
        assert_eq!(pushed(Some(Both), Side::Incoming), None);
        assert_eq!(pushed(Some(Custom), Side::Current), Some(Current));
    }

    #[test]
    fn custom_resolution_preserves_line_endings_and_trailing_newline() {
        assert_eq!(normalize_custom_resolution("a\nb", "x\ny\n"), "a\nb\n");
        assert_eq!(
            normalize_custom_resolution("a\nb", "x\r\ny\r\n"),
            "a\r\nb\r\n"
        );
        assert_eq!(normalize_custom_resolution("", "x\n"), "");
    }

    #[gpui_kit::test]
    fn diff_state_resolves_custom_conflicts_and_rebuilds_resolved_text(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let conflicted =
            "fn retry() -> u32 {\n<<<<<<< HEAD\n    3\n=======\n    5\n>>>>>>> feat\n}\n";
        let file = DiffFile::parse_conflicts("src/retry.rs", conflicted).unwrap();
        let state = cx.new(|cx| DiffState::new(vec![file], cx));

        state.update(cx, |diff, cx| {
            assert_eq!(diff.resolved_text("src/retry.rs"), None);
            diff.resolve_conflict_custom("src/retry.rs", 0, "    4\n", cx);
            assert_eq!(
                diff.conflict_resolution("src/retry.rs", 0),
                Some(DiffConflictResolution::Custom)
            );
            assert_eq!(
                diff.custom_resolution("src/retry.rs", 0)
                    .map(|s| s.as_str()),
                Some("    4\n")
            );
            assert_eq!(
                diff.resolved_text("src/retry.rs").as_deref(),
                Some("fn retry() -> u32 {\n    4\n}\n")
            );
            diff.resolve_conflict("src/retry.rs", 0, None, cx);
            assert_eq!(diff.resolved_text("src/retry.rs"), None);
            assert_eq!(diff.custom_resolution("src/retry.rs", 0), None);
        });
    }

    #[gpui_kit::test]
    fn resolve_dialog_offers_to_clone_when_no_local_clone_exists(cx: &mut TestAppContext) {
        use gpui_kit::base::Root;
        use gpui_kit::{Context, IntoElement, Render, Styled as _, Window, div, px, size};
        use std::path::PathBuf;

        struct Blank;
        impl Render for Blank {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full()
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::init(cx);
        });
        let (_, cx) = cx.add_window_view(|window, cx: &mut Context<Root>| {
            Root::new(cx.new(|_| Blank), window, cx)
        });
        cx.simulate_resize(size(px(900.), px(600.)));

        let pull = redpen_core::Pull {
            account: 1,
            viewer: "me".into(),
            repo: "phin-tech/redpen-conflict-test".into(),
            number: 1,
            title: "Test".into(),
            body: String::new(),
            branch: "feat/backoff".into(),
            base: "main".into(),
            url: "https://github.com/phin-tech/redpen-conflict-test/pull/1".into(),
            author: "me".into(),
            draft: false,
            opened: jiff::Timestamp::UNIX_EPOCH,
            activity: jiff::Timestamp::UNIX_EPOCH,
            head: "abc".into(),
            last_commit_at: None,
            last_reply: None,
            requested: vec![],
            reviews: vec![],
            checks: redpen_core::Checks::None,
            conflicts: true,
            followed: false,
            picked: false,
            labels: vec![],
            topics: vec![],
            comments: 0,
            bot: false,
            github_stack: None,
            merge: redpen_core::Merge::Dirty,
        };
        cx.update(|window, cx| {
            super::open_pr_resolve_dialog(
                pull,
                None,
                vec![],
                Some(PathBuf::from(
                    "/Users/me/src/github.com/phin-tech/redpen-conflict-test",
                )),
                window,
                cx,
                |_, _, _| {},
            );
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }
}
