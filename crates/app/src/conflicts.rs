//! Resolve Conflicts mode inside [`crate::changes::ChangesView`]: handles local clones mid-merge,
//! mid-rebase, or mid-cherry-pick as well as conflicting pull requests opened in a managed git
//! worktree. Built on `gpui-component`'s `Diff` conflict APIs and Typecase's `shell`, `Toast`, and
//! `Choice` parts.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::diff::{DiffConflictResolution, DiffEvent, DiffFile, DiffState};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::Pull;
use redpen_core::conflicts::{
    self, ConflictHunk, ConflictOperation, ConflictProposal, ConflictSide, ConflictState,
    ConflictedFile, ContinueOutcome, PrResolveSession, ProposalChoice, ResolveStrategy,
    SpecialResolution, StartOutcome, UnmergedKind,
};
use rust_i18n::t;
use typecase::settings::Choice;
use typecase::{Toast, shell};

use crate::changes::ChangesView;

/// Slash command offered in the Agent panel's `/` menu for conflict resolution.
pub const SLASH: &[(&str, &str, &str)] = &[(
    "resolve-conflicts",
    "conflicts.ask-all",
    "Help Resolve the Conflicts",
)];

/// Active inline custom editor for one conflict hunk.
pub(crate) struct EditingConflict {
    pub path: String,
    pub hunk_ix: usize,
    pub input: Entity<TextareaState>,
    pub warning: Option<String>,
    _typed: Subscription,
}

/// Resolution status of one file in the conflicted file sidebar.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileStatus {
    Unresolved(usize),
    Ready,
    ModifyDelete,
    BothDeleted,
    Binary,
    Malformed,
}

/// State owned by [`ChangesView`] while Resolve Conflicts mode is active.
pub(crate) struct ConflictMode {
    pub state: ConflictState,
    pub session: Option<PrResolveSession>,
    /// Files with in-memory hunk resolutions in `DiffState` not yet written & staged.
    pub dirty_files: HashSet<String>,
    /// Files staged during this session so the sidebar keeps showing progress.
    pub staged_files: Vec<String>,
    /// Keyboard-focused hunk `(path, hunk_ix)`.
    pub focused_hunk: Option<(String, usize)>,
    /// Currently selected file path (used for special files without diff hunks).
    pub selected_file: Option<String>,
    /// Inline custom hunk editor, if open.
    pub editing: Option<EditingConflict>,
    /// Active Agent proposals for this subject, polled alongside notes.
    pub proposals: Vec<ConflictProposal>,
    /// Running background git write / continue / abort task.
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
        let focused_hunk = first_hunk(&state);
        let selected_file = state.files.first().map(|file| file.path.clone());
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
            dirty_files: HashSet::new(),
            staged_files: Vec::new(),
            focused_hunk,
            selected_file,
            editing: None,
            proposals: Vec::new(),
            running: None,
            _diff_events: diff_events,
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
        if same_files && next.operation == self.state.operation {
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
        self.staged_files
            .retain(|path| !next_paths.contains(path.as_str()));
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
        if let Some((path, ix)) = &self.focused_hunk
            && self
                .state
                .file(path)
                .is_none_or(|file| ix >= &file.hunks.len())
        {
            self.focused_hunk = first_hunk(&self.state);
        }
        if self.focused_hunk.is_none() {
            self.focused_hunk = first_hunk(&self.state);
        }
        if self
            .selected_file
            .as_deref()
            .is_none_or(|path| self.state.file(path).is_none())
        {
            self.selected_file = self.state.files.first().map(|f| f.path.clone());
        }
    }

    /// Counts `(resolved_hunks, total_hunks)` across all remaining conflicted files + staged files.
    pub fn progress(&self, diff: &DiffState) -> (usize, usize) {
        let mut resolved = self.staged_files.len();
        let mut total = self.staged_files.len();
        for file in &self.state.files {
            match file.kind {
                UnmergedKind::Content => {
                    let count = file.hunks.len();
                    total += count;
                    for hunk in &file.hunks {
                        if diff.conflict_resolution(&file.path, hunk.index).is_some() {
                            resolved += 1;
                        }
                    }
                }
                UnmergedKind::ModifyDelete { .. }
                | UnmergedKind::BothDeleted
                | UnmergedKind::Binary
                | UnmergedKind::MalformedMarkers(_) => {
                    total += 1;
                }
            }
        }
        (resolved, total)
    }

    /// Status of one file in the sidebar.
    pub fn file_status(&self, file: &ConflictedFile, diff: &DiffState) -> FileStatus {
        match file.kind {
            UnmergedKind::Content => {
                let unresolved = file
                    .hunks
                    .iter()
                    .filter(|hunk| diff.conflict_resolution(&file.path, hunk.index).is_none())
                    .count();
                if unresolved == 0 {
                    FileStatus::Ready
                } else {
                    FileStatus::Unresolved(unresolved)
                }
            }
            UnmergedKind::ModifyDelete { .. } => FileStatus::ModifyDelete,
            UnmergedKind::BothDeleted => FileStatus::BothDeleted,
            UnmergedKind::Binary => FileStatus::Binary,
            UnmergedKind::MalformedMarkers(_) => FileStatus::Malformed,
        }
    }

    /// All `(path, hunk_ix)` pairs in source order.
    pub fn all_hunks(&self) -> Vec<(String, usize)> {
        self.state
            .files
            .iter()
            .filter(|file| file.kind == UnmergedKind::Content)
            .flat_map(|file| {
                file.hunks
                    .iter()
                    .map(|hunk| (file.path.clone(), hunk.index))
            })
            .collect()
    }

    /// Matching active Agent proposal for `(path, hunk_ix)`, verified against the hunk's fingerprint.
    pub fn proposal_for(&self, path: &str, hunk_ix: usize) -> Option<&ConflictProposal> {
        let hunk = self.state.file(path)?.hunks.get(hunk_ix)?;
        self.proposals
            .iter()
            .find(|p| !p.dismissed && p.path == path && p.hunk_hash == hunk.fingerprint)
    }

    /// The path of the file the current primary Save & Stage button acts on, if it is ready.
    pub fn stageable_file(&self, diff: &DiffState) -> Option<String> {
        let candidate = self
            .focused_hunk
            .as_ref()
            .map(|(path, _)| path.as_str())
            .or(self.selected_file.as_deref())
            .or_else(|| self.state.files.first().map(|f| f.path.as_str()));
        if let Some(path) = candidate
            && let Some(file) = self.state.file(path)
            && self.file_status(file, diff) == FileStatus::Ready
        {
            return Some(path.to_string());
        }
        self.state
            .files
            .iter()
            .find(|file| self.file_status(file, diff) == FileStatus::Ready)
            .map(|file| file.path.clone())
    }

    /// Whether every conflicted file has been staged and the Git operation can be continued.
    pub fn ready_to_continue(&self) -> bool {
        self.state.files.is_empty() && self.state.operation.can_continue()
    }
}

fn first_hunk(state: &ConflictState) -> Option<(String, usize)> {
    state
        .files
        .iter()
        .find(|file| file.kind == UnmergedKind::Content && !file.hunks.is_empty())
        .map(|file| (file.path.clone(), 0))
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
            // Special conflicts (Modify/Delete, BothDeleted, Binary) are handled via the dedicated
            // action bar above the diff, so we don't clutter the diff with empty "No changes" rows.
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

/// Text to seed the inline custom editor from one side (or both) of `hunk`.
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

/// Human-readable operation description for the conflict header badge & sentence.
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

pub(crate) fn continue_label(op: &ConflictOperation) -> String {
    match op {
        ConflictOperation::Merge { .. } => t!("Continue Merge").into_owned(),
        ConflictOperation::Rebase { .. } => t!("Continue Rebase").into_owned(),
        ConflictOperation::CherryPick => t!("Continue Cherry-pick").into_owned(),
        ConflictOperation::Revert => t!("Continue Revert").into_owned(),
        ConflictOperation::Unmerged => t!("Continue").into_owned(),
    }
}

pub(crate) fn abort_label(op: &ConflictOperation) -> String {
    match op {
        ConflictOperation::Merge { .. } => t!("Abort Merge…").into_owned(),
        ConflictOperation::Rebase { .. } => t!("Abort Rebase…").into_owned(),
        ConflictOperation::CherryPick => t!("Abort Cherry-pick…").into_owned(),
        ConflictOperation::Revert => t!("Abort Revert…").into_owned(),
        ConflictOperation::Unmerged => t!("Abort…").into_owned(),
    }
}

/// Prompt sent to the Agent panel when asking about a single conflict hunk.
pub(crate) fn ask_hunk_message(
    target: &str,
    worktree: &Path,
    file: &ConflictedFile,
    hunk: &ConflictHunk,
) -> String {
    format!(
        "Help me resolve conflict hunk #{} in `{}` (lines {}-{}) for `{}` (worktree `{}`).\n\n\
         Current ({}):\n```\n{}\n```\n\n\
         Incoming ({}):\n```\n{}\n```\n\n\
         Inspect the surrounding code and callers first, explain what each side is doing, and call \
         `propose_resolution` with your recommended resolution if it is clear—or explain the tradeoff here \
         if it requires a judgment call.",
        hunk.index,
        file.path,
        hunk.start_line,
        hunk.end_line.saturating_sub(1),
        target,
        worktree.display(),
        hunk.current_label,
        hunk.current.trim_end_matches('\n'),
        hunk.incoming_label,
        hunk.incoming.trim_end_matches('\n'),
    )
}

/// Prompt sent to the Agent panel when asking about all unresolved conflicts in the session.
pub(crate) fn ask_all_message(target: &str, state: &ConflictState) -> String {
    let files: Vec<&str> = state.files.iter().map(|f| f.path.as_str()).collect();
    format!(
        "Help me resolve the remaining {} conflicts in `{}` (worktree `{}`): {}.\n\n\
         Call the `conflicts` tool to read each hunk with its context, inspect relevant callers and tests, \
         and call `propose_resolution` for each hunk whose resolution is clear. Summarize what you proposed \
         and highlight any hunks that need my decision.",
        state.operation.kind_name().to_lowercase(),
        target,
        state.root.display(),
        files.join(", "),
    )
}

// ============================================================================
// ChangesView integration methods
// ============================================================================

impl ChangesView {
    /// Whether an inline custom conflict editor is currently open.
    pub fn is_editing_conflict(&self) -> bool {
        self.conflicts
            .as_ref()
            .is_some_and(|mode| mode.editing.is_some())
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
        let mut mode = ConflictMode::new(state, session, &self.state, cx);
        mode.proposals = self
            .queue
            .read(cx)
            .conflict_proposals(&self.conflict_subject_key(), cx);
        self.conflicts = Some(mode);
        self.showing_conflicts_ready(cx);
        cx.notify();
    }

    /// Topic string matching the Agent panel's conversation name (`owner/repo#number` or local name).
    pub(crate) fn conflict_topic(&self) -> String {
        self.name().to_string()
    }

    /// Database subject key for conflict proposals (matches `redpen_mcp::conflict_target`).
    pub(crate) fn conflict_subject_key(&self) -> String {
        self.subject_key()
    }

    /// Called when `DiffState` emits `DiffEvent::ConflictResolved`.
    pub(crate) fn on_conflict_resolved(&mut self, path: String, ix: usize, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        mode.focused_hunk = Some((path.clone(), ix));
        mode.selected_file = Some(path.clone());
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

    /// Moves focus to the next (`forward == true`) or previous conflict hunk and scrolls it into view.
    pub fn conflict_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(mode) = &mut self.conflicts else {
            return;
        };
        let all = mode.all_hunks();
        if all.is_empty() {
            return;
        }
        let next = match &mode.focused_hunk {
            Some(current) => match all.iter().position(|h| h == current) {
                Some(pos) if forward => (pos + 1) % all.len(),
                Some(pos) => (pos + all.len() - 1) % all.len(),
                None => 0,
            },
            None => 0,
        };
        let (path, ix) = all[next].clone();
        mode.focused_hunk = Some((path.clone(), ix));
        mode.selected_file = Some(path.clone());
        self.state
            .update(cx, |diff, cx| diff.scroll_to_conflict(&path, ix, cx));
        cx.notify();
    }

    /// Applies `resolution` (or clears it with `None`) to the keyboard-focused conflict hunk.
    pub fn conflict_choose(
        &mut self,
        resolution: Option<DiffConflictResolution>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, ix)) = self
            .conflicts
            .as_ref()
            .and_then(|mode| mode.focused_hunk.clone())
        else {
            return;
        };
        let previous = self.state.read(cx).conflict_resolution(&path, ix);
        let previous_custom = self.state.read(cx).custom_resolution(&path, ix).cloned();
        self.state.update(cx, |diff, cx| {
            diff.resolve_conflict(&path, ix, resolution, cx);
        });
        self.on_conflict_resolved(path.clone(), ix, cx);
        if let Some(res) = resolution {
            let label = match res {
                DiffConflictResolution::Current => t!("Accepted current change"),
                DiffConflictResolution::Incoming => t!("Accepted incoming change"),
                DiffConflictResolution::Both => t!("Accepted both changes"),
                DiffConflictResolution::Custom => t!("Applied edited resolution"),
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
                    });
                })
                .show(window, cx);
        }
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
                Some(DiffConflictResolution::Both) | None => {
                    format!("{}{}", hunk.current, hunk.incoming)
                }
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
        self.state
            .update(cx, |diff, cx| diff.scroll_to_conflict(&path, ix, cx));
        cx.notify();
    }

    /// Applies the inline custom editor's text to its conflict hunk.
    pub fn conflict_apply_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let sample = self
            .conflicts
            .as_ref()
            .and_then(|m| m.state.file(&path))
            .and_then(|f| f.text.as_deref())
            .unwrap_or("");
        let normalized = normalize_custom_resolution(&raw, sample);
        self.state.update(cx, |diff, cx| {
            diff.resolve_conflict_custom(&path, ix, normalized, cx);
        });
        if let Some(mode) = &mut self.conflicts {
            mode.editing = None;
        }
        self.on_conflict_resolved(path, ix, cx);
        self.state.focus_handle(cx).focus(window, cx);
        Toast::new(t!("Applied edited resolution").into_owned())
            .key("conflict-hunk")
            .show(window, cx);
    }

    /// Cancels the inline custom conflict editor without changing the hunk.
    pub fn conflict_cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mode) = &mut self.conflicts {
            mode.editing = None;
        }
        self.state.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Applies the active Agent proposal on `(path, ix)` (or the focused hunk when `None`).
    pub fn conflict_apply_proposal(
        &mut self,
        target: Option<(String, usize)>,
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
        }
        self.queue
            .read(cx)
            .dismiss_conflict_proposal(proposal.id, cx);
        if let Some(mode) = &mut self.conflicts {
            mode.proposals.retain(|p| p.id != proposal.id);
        }
        self.on_conflict_resolved(path, ix, cx);
        Toast::new(t!("Applied %{by}'s resolution", by = proposal.by).into_owned())
            .key("conflict-hunk")
            .show(window, cx);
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
        Some(ask_hunk_message(&subject, &mode.state.root, file, hunk))
    }

    /// Builds a message for the Agent panel about all remaining unresolved conflicts.
    pub fn conflict_ask_all_prompt(&self) -> Option<String> {
        let mode = self.conflicts.as_ref()?;
        let subject = self.conflict_agent_target();
        Some(ask_all_message(&subject, &mode.state))
    }

    /// Target string the Agent passes to `conflicts` / `propose_resolution` (`owner/repo#12` or folder path).
    fn conflict_agent_target(&self) -> String {
        if let Some(pull) = self.of_pull() {
            format!("{}#{}", pull.repo, pull.number)
        } else if let Some(mode) = &self.conflicts {
            mode.state.root.to_string_lossy().into_owned()
        } else {
            self.name().to_string()
        }
    }

    /// Writes and stages the resolved text of `path` (or the current stageable file when `None`).
    pub fn conflict_stage_file(
        &mut self,
        path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((root, path, resolved)) = self.conflicts.as_ref().and_then(|mode| {
            if mode.running.is_some() {
                return None;
            }
            let diff = self.state.read(cx);
            let path = path.or_else(|| mode.stageable_file(diff))?;
            let text = diff.resolved_text(&path)?;
            Some((mode.state.root.clone(), path, text))
        }) else {
            Toast::error(
                t!("Resolve every conflict in the file before saving and staging.").into_owned(),
            )
            .key("conflict-stage")
            .show(window, cx);
            return;
        };
        if conflicts::has_conflict_markers(&resolved) {
            Toast::error(t!("Conflict markers remain in %{path}.", path = path).into_owned())
                .key("conflict-stage")
                .show(window, cx);
            return;
        }
        let staging_path = path.clone();
        let root_bg = root.clone();
        let task = cx.background_spawn(async move {
            conflicts::write_and_stage(&root_bg, &staging_path, &resolved)?;
            conflicts::detect(&root_bg)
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
                            mode.dirty_files.remove(&path);
                            if !mode.staged_files.contains(&path) {
                                mode.staged_files.push(path.clone());
                            }
                            mode.refresh_from(next, &this.state, cx);
                        }
                        Toast::new(t!("Staged %{path}", path = path).into_owned())
                            .key("conflict-stage")
                            .show(window, cx);
                    }
                    Ok(None) => {
                        this.finish_conflict_mode(window, cx);
                    }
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

    /// Resolves a `ModifyDelete`, `BothDeleted`, or `Binary` conflicted file.
    pub fn conflict_resolve_special(
        &mut self,
        path: String,
        resolution: SpecialResolution,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self
            .conflicts
            .as_ref()
            .filter(|m| m.running.is_none())
            .map(|m| m.state.root.clone())
        else {
            return;
        };
        let path_bg = path.clone();
        let root_bg = root.clone();
        let task = cx.background_spawn(async move {
            conflicts::resolve_special(&root_bg, &path_bg, resolution)?;
            conflicts::detect(&root_bg)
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
                            if !mode.staged_files.contains(&path) {
                                mode.staged_files.push(path.clone());
                            }
                            mode.refresh_from(next, &this.state, cx);
                        }
                        Toast::new(t!("Resolved %{path}", path = path).into_owned())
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

    /// Runs `git merge/rebase/cherry-pick/revert --continue` once all files are staged.
    pub fn conflict_continue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, op, ready)) = self.conflicts.as_ref().map(|mode| {
            (
                mode.state.root.clone(),
                mode.state.operation.clone(),
                mode.ready_to_continue(),
            )
        }) else {
            return;
        };
        if !ready {
            Toast::error(
                t!("Save and stage every conflicted file before continuing.").into_owned(),
            )
            .key("conflict-continue")
            .show(window, cx);
            return;
        }
        let op_bg = op.clone();
        let task = cx.background_spawn(async move { conflicts::continue_operation(&root, &op_bg) });
        let run = cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(mode) = &mut this.conflicts {
                    mode.running = None;
                }
                match result {
                    Ok(ContinueOutcome::Done) => {
                        this.finish_conflict_mode(window, cx);
                    }
                    Ok(ContinueOutcome::NextStep(next)) => {
                        let count = next.files.len();
                        let notice = match next.operation {
                            ConflictOperation::Rebase {
                                step: Some((cur, total)),
                                ..
                            } => {
                                if count == 1 {
                                    t!(
                                        "Moved to commit %{cur} of %{total} — 1 file needs resolution",
                                        cur = cur,
                                        total = total
                                    )
                                } else {
                                    t!(
                                        "Moved to commit %{cur} of %{total} — %{count} files need resolution",
                                        cur = cur,
                                        total = total,
                                        count = count
                                    )
                                }
                            }
                            .into_owned(),
                            _ => {
                                if count == 1 {
                                    t!("Next step has 1 file to resolve")
                                } else {
                                    t!("Next step has %{count} files to resolve", count = count)
                                }
                            }
                            .into_owned(),
                        };
                        if let Some(mode) = &mut this.conflicts {
                            mode.staged_files.clear();
                            mode.dirty_files.clear();
                            mode.editing = None;
                            mode.refresh_from(next, &this.state, cx);
                        }
                        Toast::new(notice)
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
            });
        });
        if let Some(mode) = &mut self.conflicts {
            mode.running = Some(run);
        }
        cx.notify();
    }

    /// Prompts to abort the active merge/rebase/cherry-pick/revert and rolls back on confirmation.
    pub fn conflict_abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, branch, op, session)) = self.conflicts.as_ref().and_then(|mode| {
            if !mode.state.operation.can_abort() || mode.running.is_some() {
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
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(&detail),
            &[action_button.as_str(), &*t!("Cancel")],
            cx,
        );
        let run = cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                let _ = this.update(cx, |this, _| {
                    if let Some(mode) = &mut this.conflicts {
                        mode.running = None;
                    }
                });
                return;
            }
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

    /// Cleans up Resolve Conflicts mode once git finishes, offering Push when resolving a PR.
    fn finish_conflict_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mode) = self.conflicts.take() else {
            return;
        };
        let topic = self.conflict_topic();
        crate::copies::set_conflict_folder(topic, None, cx);
        self.queue
            .read(cx)
            .clear_conflict_proposals(&self.conflict_subject_key(), cx);
        let op_name = mode.state.operation.kind_name();
        if let Some(session) = mode.session {
            let pull = self.of_pull().cloned();
            let queue = self.queue.clone();
            let branch = session.branch.clone();
            Toast::new(t!("%{op} finished", op = op_name).into_owned())
                .key("conflict-done")
                .stays()
                .action(
                    t!("Push %{branch}…", branch = branch).into_owned(),
                    move |window, cx| {
                        confirm_push_dialog(
                            session.clone(),
                            pull.clone(),
                            queue.clone(),
                            window,
                            cx,
                        );
                    },
                )
                .show(window, cx);
        } else {
            Toast::new(t!("%{op} finished", op = op_name).into_owned())
                .key("conflict-done")
                .show(window, cx);
            self.reread(cx);
        }
        cx.notify();
    }

    /// Renders the Resolve Conflicts mode header bar.
    pub(crate) fn render_conflict_heading(
        &self,
        agent_button: impl IntoElement,
        close_button: Option<impl IntoElement>,
        cx: &Context<Self>,
    ) -> Div {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        let diff = self.state.read(cx);
        let (resolved, total) = mode.progress(diff);
        let stageable = mode.stageable_file(diff);
        let ready_continue = mode.ready_to_continue();
        let busy = mode.running.is_some();

        let incoming_chip = match &mode.state.operation {
            ConflictOperation::Merge {
                incoming: Some(name),
            } => Some(name.clone()),
            ConflictOperation::Rebase {
                onto: Some(name), ..
            } => Some(name.clone()),
            _ => None,
        };

        let primary_cta = if ready_continue {
            Button::new("conflict-continue")
                .small()
                .primary()
                .disabled(busy)
                .label(continue_label(&mode.state.operation))
                .on_click(cx.listener(|this, _, window, cx| this.conflict_continue(window, cx)))
        } else {
            let stage_target = stageable.clone();
            Button::new("conflict-stage")
                .small()
                .primary()
                .disabled(busy || stageable.is_none())
                .label(t!("Save and Stage File").into_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.conflict_stage_file(stage_target.clone(), window, cx)
                }))
        };

        let progress_line = if total == 0 {
            t!("All conflicts staged. Ready to continue.").into_owned()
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

        v_flex()
            .px_4()
            .py_2p5()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        shell::badge(Tag::warning())
                            .child(Icon::new(IconName::GitMerge).xsmall())
                            .child(operation_badge(&mode.state.operation)),
                    )
                    .child(shell::code_chip(mode.state.branch.clone(), cx))
                    .when_some(incoming_chip, |row, incoming| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child("←"),
                        )
                        .child(shell::code_chip(incoming, cx))
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("conflict-prev")
                            .small()
                            .ghost()
                            .icon(IconName::ChevronUp)
                            .tooltip(t!("Previous Conflict ([)").into_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.conflict_step(false, cx))),
                    )
                    .child(
                        Button::new("conflict-next")
                            .small()
                            .ghost()
                            .icon(IconName::ChevronDown)
                            .tooltip(t!("Next Conflict (])").into_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.conflict_step(true, cx))),
                    )
                    .child(
                        Button::new("conflict-ask-all")
                            .small()
                            .outline()
                            .label(t!("Ask Agent").into_owned())
                            .tooltip(t!("Ask Agent about All Conflicts (⇧A)").into_owned())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(
                                    Box::new(crate::shortcuts::RunAction {
                                        name: "conflicts.ask-all",
                                    }),
                                    cx,
                                );
                            }),
                    )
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
                    .child(t!("1 current · 2 incoming · 3 both · e edit · ⌘S stage").into_owned()),
            )
    }

    /// Renders the recessed sidebar listing conflicted files and staged progress.
    pub(crate) fn render_conflict_files(&self, cx: &Context<Self>) -> AnyElement {
        let mode = self.conflicts.as_ref().expect("in conflict mode");
        let theme = cx.theme();
        let diff = self.state.read(cx);
        let selected = mode.selected_file.as_deref();
        let (resolved, total) = mode.progress(diff);

        let rows: Vec<AnyElement> = mode
            .state
            .files
            .iter()
            .map(|file| {
                let status = mode.file_status(file, diff);
                let is_selected = selected == Some(file.path.as_str());
                let path = file.path.clone();
                let short_name = file
                    .path
                    .rsplit_once('/')
                    .map_or(file.path.as_str(), |(_, name)| name)
                    .to_string();
                let folder_hint = file.path.rsplit_once('/').map(|(dir, _)| dir.to_string());
                let indicator = match status {
                    FileStatus::Unresolved(n) => shell::count(n, cx)
                        .text_color(theme.warning)
                        .into_any_element(),
                    FileStatus::Ready => div()
                        .flex_none()
                        .text_xs()
                        .font_medium()
                        .text_color(theme.success)
                        .child(t!("Ready").into_owned())
                        .into_any_element(),
                    FileStatus::ModifyDelete => div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(t!("Mod/Del").into_owned())
                        .into_any_element(),
                    FileStatus::BothDeleted => div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(t!("Deleted").into_owned())
                        .into_any_element(),
                    FileStatus::Binary => div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t!("Binary").into_owned())
                        .into_any_element(),
                    FileStatus::Malformed => Icon::new(IconName::TriangleAlert)
                        .xsmall()
                        .text_color(theme.danger)
                        .into_any_element(),
                };
                h_flex()
                    .id(SharedString::from(format!("conflict-file-{path}")))
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .items_center()
                    .cursor_pointer()
                    .when(is_selected, |row| row.bg(theme.list_active))
                    .hover(|row| row.bg(theme.list_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_conflict_file(path.clone(), cx);
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_sm().child(short_name))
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
                    .child(indicator)
                    .into_any_element()
            })
            .chain(mode.staged_files.iter().map(|path| {
                let short_name = path
                    .rsplit_once('/')
                    .map_or(path.as_str(), |(_, name)| name)
                    .to_string();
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
                            .text_sm()
                            .child(short_name),
                    )
                    .child(
                        Icon::new(IconName::Check)
                            .xsmall()
                            .text_color(theme.success),
                    )
                    .into_any_element()
            }))
            .collect();

        shell::recessed(cx)
            .id("conflict-files")
            .h_full()
            .border_r_1()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .px_3()
                    .pt_2()
                    .pb_2()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground)
                            .child(if mode.state.files.len() == 1 {
                                t!("1 conflicted file").into_owned()
                            } else {
                                t!("%{count} conflicted files", count = mode.state.files.len())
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
            .children(rows)
            .into_any_element()
    }

    fn select_conflict_file(&mut self, path: String, cx: &mut Context<Self>) {
        let first = self
            .conflicts
            .as_ref()
            .and_then(|m| m.state.file(&path))
            .filter(|f| f.kind == UnmergedKind::Content && !f.hunks.is_empty())
            .map(|_| (path.clone(), 0));
        if let Some(mode) = &mut self.conflicts {
            mode.selected_file = Some(path.clone());
            if let Some(hunk) = &first {
                mode.focused_hunk = Some(hunk.clone());
            }
        }
        if let Some((path, ix)) = first {
            self.state
                .update(cx, |diff, cx| diff.scroll_to_conflict(&path, ix, cx));
        } else {
            self.state
                .update(cx, |diff, cx| diff.scroll_to_file(&path, cx));
        }
        cx.notify();
    }

    /// Renders a banner above the diff for any selected special-kind conflict (`ModifyDelete`,
    /// `BothDeleted`, `Binary`, or `MalformedMarkers`), or a Ready-to-Continue banner when all
    /// files have been staged.
    pub(crate) fn render_conflict_banner(&self, cx: &Context<Self>) -> Option<Div> {
        let mode = self.conflicts.as_ref()?;
        let theme = cx.theme();
        let busy = mode.running.is_some();

        if mode.state.files.is_empty() {
            return Some(
                h_flex()
                    .px_4()
                    .py_3()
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
                            .child(t!("Every conflicted file is saved and staged.").into_owned()),
                    )
                    .when(mode.state.operation.can_continue(), |row| {
                        row.child(
                            Button::new("banner-continue")
                                .small()
                                .primary()
                                .disabled(busy)
                                .label(continue_label(&mode.state.operation))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.conflict_continue(window, cx)
                                })),
                        )
                    }),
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
                        "%{path} was modified on this branch and deleted in the incoming changes.",
                        path = file.path
                    ),
                    ConflictSide::Incoming => t!(
                        "%{path} was deleted on this branch and modified in the incoming changes.",
                        path = file.path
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
                                .primary()
                                .disabled(busy)
                                .label(t!("Keep File").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_resolve_special(
                                        keep_path.clone(),
                                        SpecialResolution::KeepFile,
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
                                    this.conflict_resolve_special(
                                        del_path.clone(),
                                        SpecialResolution::DeleteFile,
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
                                t!(
                                    "%{path} was deleted on both sides.",
                                    path = file.path
                                )
                                .into_owned(),
                            ),
                        )
                        .child(
                            Button::new("special-delete-both")
                                .small()
                                .primary()
                                .disabled(busy)
                                .label(t!("Confirm Delete").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_resolve_special(
                                        del_path.clone(),
                                        SpecialResolution::DeleteFile,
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
                                .label(t!("Keep Current").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_resolve_special(
                                        ours_path.clone(),
                                        SpecialResolution::KeepCurrent,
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
                                .label(t!("Keep Incoming").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.conflict_resolve_special(
                                        theirs_path.clone(),
                                        SpecialResolution::KeepIncoming,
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

    /// Renders optional inline body beneath a conflict hunk header: either the inline custom
    /// editor or an Agent resolution proposal card.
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
                            "seed-{id}-{edit_path}-{edit_ix}"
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
                                    Button::new("conflict-edit-cancel")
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
                                    Button::new("conflict-edit-apply")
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
                                    Button::new(SharedString::from(format!("apply-prop-{p_id}")))
                                        .xsmall()
                                        .primary()
                                        .label(t!("Apply Resolution").into_owned())
                                        .on_click(move |_, window, cx| {
                                            let _ = apply_view.update(cx, |this, cx| {
                                                this.conflict_apply_proposal(
                                                    Some((p_path.clone(), ix)),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        }),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("edit-prop-{p_id}")))
                                        .xsmall()
                                        .outline()
                                        .label(t!("Edit").into_owned())
                                        .on_click(move |_, window, cx| {
                                            let _ = edit_view.update(cx, |this, cx| {
                                                this.conflict_start_edit(
                                                    Some((p_path_edit.clone(), ix)),
                                                    p_code.clone(),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        }),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("dismiss-prop-{p_id}")))
                                        .xsmall()
                                        .ghost()
                                        .label(t!("Dismiss").into_owned())
                                        .on_click(move |_, _, cx| {
                                            let _ = dismiss_view.update(cx, |this, cx| {
                                                this.conflict_dismiss_proposal(p_id, cx)
                                            });
                                        }),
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

// ============================================================================
// Pull Request Resolve Conflicts Setup & Push Dialogs
// ============================================================================

/// Opens the setup dialog to start resolving conflicts for `pull` in a local clone or managed
/// worktree. When no local clone is found, offers to clone `pull.repo` into `default_clone_dest`
/// (with options to change the destination folder or pick an existing clone) before resolving.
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
    let chosen_strategy = Rc::new(Cell::new(0usize)); // 0 = Merge, 1 = Rebase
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
        "Rebase %{branch} onto %{base} (force-push with lease)",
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
                ResolveStrategy::Rebase
            } else {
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

/// Asks for explicit confirmation before pushing a resolved PR branch to `origin`, then cleans up
/// any managed worktree and refreshes the PR.
pub fn confirm_push_dialog(
    session: PrResolveSession,
    pull: Option<Pull>,
    queue: Entity<crate::queue::Queue>,
    window: &mut Window,
    cx: &mut App,
) {
    let account = pull.as_ref().and_then(|p| {
        crate::database::accounts(cx)
            .into_iter()
            .find(|acc| acc.id == p.account)
    });
    let title = t!("Push “%{branch}” to origin?", branch = session.branch).into_owned();
    let detail = match session.strategy {
        ResolveStrategy::Merge => t!(
            "Pushes the merge commit resolving conflicts with %{base} to origin/%{branch}.",
            base = session.base,
            branch = session.branch
        ),
        ResolveStrategy::Rebase => t!(
            "Rebased onto %{base}. Pushes to origin/%{branch} using --force-with-lease.",
            base = session.base,
            branch = session.branch
        ),
    }
    .into_owned();
    let answer = window.prompt(
        PromptLevel::Warning,
        &title,
        Some(&detail),
        &[&*t!("Push Branch"), &*t!("Cancel")],
        cx,
    );
    window
        .spawn(cx, async move |cx| {
            if answer.await != Ok(0) {
                return;
            }
            let branch = session.branch.clone();
            let repo_for_auth = pull.as_ref().map(|p| p.repo.clone());
            let pushed = cx
                .background_executor()
                .spawn(async move {
                    let remote = account
                        .as_ref()
                        .zip(repo_for_auth.as_deref())
                        .map(|(acc, repo)| redpen_forges::remote(acc, repo));
                    let auth = remote.as_ref().and_then(|r| r.authorization.as_deref());
                    conflicts::push_resolved(&session, auth)?;
                    let _ = conflicts::cleanup_session(&session);
                    Ok::<_, conflicts::ConflictError>(())
                })
                .await;
            let _ = cx.update(|window, cx| match pushed {
                Ok(()) => {
                    Toast::new(t!("Pushed %{branch}", branch = branch).into_owned())
                        .key("conflict-push")
                        .show(window, cx);
                    if let Some(pull) = pull {
                        let refreshing = queue.update(cx, |queue, cx| queue.refresh_one(&pull, cx));
                        cx.spawn(async move |_| refreshing.await).detach();
                    }
                }
                Err(error) => {
                    Toast::error(format!("{error}"))
                        .key("conflict-push")
                        .show(window, cx);
                }
            });
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::normalize_custom_resolution;
    use gpui_kit::component::diff::{DiffConflictResolution, DiffFile, DiffState};
    use gpui_kit::{AppContext as _, TestAppContext};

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
            // Clearing custom resolution restores unresolved state.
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
