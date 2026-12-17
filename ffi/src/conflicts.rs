//! Resolving a merge, rebase, cherry-pick or revert stopped on conflicts in the clone Local Changes are read from:
//! what's in conflict, the agent's proposals for each conflict, and writing what was chosen. The git is
//! `redpen_core::conflicts`'s; what's chosen for each conflict is kept by the app until it's written, and is matched to
//! its conflict by the conflict's fingerprint, so a choice can't land on a conflict that's changed since.
//!
//! Proposals are written by an agent with Red Pen's `propose_resolution` tool (`redpen propose-resolution <folder> …`)
//! under the same key as here, so the app shows them on their conflicts.

use std::collections::HashMap;
use std::path::Path;

use redpen_core::conflicts::{
    self, ConflictHunk, ConflictOperation, ConflictProposal, ConflictState, ContinueOutcome,
    ProposalChoice, SpecialResolution, UnmergedKind,
};
use redpen_core::local::{self, Checkout};

use crate::{Core, FfiError};

/// What's stopped on conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ConflictKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    /// Files left unmerged with nothing in progress, as `git stash pop` leaves them.
    Unmerged,
}

/// How a file conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ConflictFileKind {
    /// Changed on both sides: conflicts in the file, each chosen in turn.
    Content,
    /// Changed on one side, deleted on the other: kept or deleted as a whole.
    ModifyDelete,
    BothDeleted,
    /// Not text: one side or the other, as a whole.
    Binary,
    /// Conflict markers that couldn't be read, to be mended by hand.
    Malformed,
}

/// One conflict in a file: the lines on each side, and what they were before, when git kept that.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConflictHunkView {
    pub index: u32,
    /// The lines of the file the conflict's markers are on, from the first to the line after the last.
    pub start_line: u32,
    pub end_line: u32,
    pub current: String,
    pub base: Option<String>,
    pub incoming: String,
    pub fingerprint: String,
}

/// A file in conflict.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConflictFileView {
    pub path: String,
    pub kind: ConflictFileKind,
    /// For a file changed on one side and deleted on the other, whether the current side kept it.
    pub kept_by_current: Option<bool>,
    /// What's wrong with malformed markers.
    pub problem: Option<String>,
    /// The file as it is on disk, so writing a choice can tell whether it's been changed since.
    pub fingerprint: String,
    pub hunks: Vec<ConflictHunkView>,
}

/// What an agent proposes for a conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ProposalPick {
    Current,
    Incoming,
    Both,
    Custom,
    KeepFile,
    DeleteFile,
}

/// An agent's proposal for one conflict, or for a whole file (`hunk` none).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConflictProposalView {
    pub id: i64,
    pub path: String,
    /// The conflict's fingerprint, for a conflict in a file.
    pub hunk: Option<String>,
    pub pick: ProposalPick,
    pub code: Option<String>,
    pub rationale: String,
    pub by: String,
}

/// A clone stopped on conflicts, as the view shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConflictsView {
    /// What notes and proposals are kept under, as the agent's tools work it out.
    pub key: String,
    pub root: String,
    pub branch: String,
    pub kind: ConflictKind,
    /// `Rebase · 1 of 2`, say.
    pub heading: String,
    pub can_continue: bool,
    pub can_skip: bool,
    pub can_abort: bool,
    /// What continuing does: Finish Merge, Apply and Continue…
    pub continue_title: String,
    pub current_title: String,
    pub current_detail: Option<String>,
    pub incoming_title: String,
    pub incoming_detail: Option<String>,
    /// The commit being applied, `abc1234 Its subject`, in a rebase, cherry-pick or revert.
    pub stopped: Option<String>,
    pub message: Option<String>,
    pub files: Vec<ConflictFileView>,
    /// The agent's proposals that are on a conflict still there.
    pub proposals: Vec<ConflictProposalView>,
    /// A message asking an agent to propose resolutions for all of them.
    pub prompt: String,
}

/// What's chosen for a conflict in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HunkPick {
    Current,
    Incoming,
    /// The current side's lines, then the incoming's.
    Both,
    /// Lines of your own, or the agent's.
    Custom,
}

/// A choice for the conflict with `fingerprint`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HunkChoice {
    pub fingerprint: String,
    pub pick: HunkPick,
    /// The lines, for `Custom`.
    pub text: Option<String>,
}

/// What's chosen for a whole file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FilePick {
    KeepFile,
    DeleteFile,
    KeepCurrent,
    KeepIncoming,
}

/// What's chosen in one file, to be written: a choice for each of its conflicts, or one for the whole file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileResolution {
    pub path: String,
    /// The file's fingerprint when its conflicts were shown.
    pub fingerprint: String,
    pub hunks: Vec<HunkChoice>,
    pub whole: Option<FilePick>,
}

/// Where continuing left the clone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ConflictsStep {
    /// Finished: the merge, rebase, cherry-pick or revert is done.
    Done,
    /// On to the next commit, which conflicts too.
    Next,
    /// The commit came out empty, and can be skipped.
    Empty,
}

impl From<ProposalChoice> for ProposalPick {
    fn from(choice: ProposalChoice) -> Self {
        match choice {
            ProposalChoice::Current => Self::Current,
            ProposalChoice::Incoming => Self::Incoming,
            ProposalChoice::Both => Self::Both,
            ProposalChoice::Custom => Self::Custom,
            ProposalChoice::KeepFile => Self::KeepFile,
            ProposalChoice::DeleteFile => Self::DeleteFile,
        }
    }
}

impl From<FilePick> for SpecialResolution {
    fn from(pick: FilePick) -> Self {
        match pick {
            FilePick::KeepFile => Self::KeepFile,
            FilePick::DeleteFile => Self::DeleteFile,
            FilePick::KeepCurrent => Self::KeepCurrent,
            FilePick::KeepIncoming => Self::KeepIncoming,
        }
    }
}

fn failed(error: impl std::fmt::Display) -> FfiError {
    FfiError::Other(error.to_string())
}

/// The conflicts in the clone `folder` is in, if it's stopped on any.
fn detect(folder: &str) -> Result<Option<ConflictState>, FfiError> {
    conflicts::detect(Path::new(folder)).map_err(failed)
}

fn stopped(folder: &str) -> Result<ConflictState, FfiError> {
    detect(folder)?
        .ok_or_else(|| FfiError::Other("There are no conflicts in that clone now.".into()))
}

/// The key proposals on `state` are kept under: as Red Pen's `conflicts` and `propose_resolution` tools work it out,
/// so the app finds what the agent proposed.
fn key(state: &ConflictState) -> String {
    Checkout::open(&state.root)
        .map(|checkout| checkout.key())
        .unwrap_or_else(|_| local::key(&state.root, &state.branch))
}

fn kind(operation: &ConflictOperation) -> ConflictKind {
    match operation {
        ConflictOperation::Merge { .. } => ConflictKind::Merge,
        ConflictOperation::Rebase { .. } => ConflictKind::Rebase,
        ConflictOperation::CherryPick => ConflictKind::CherryPick,
        ConflictOperation::Revert => ConflictKind::Revert,
        ConflictOperation::Unmerged => ConflictKind::Unmerged,
    }
}

/// The heading, as the GPUI app's badge says it.
fn heading(operation: &ConflictOperation) -> String {
    match operation {
        ConflictOperation::Rebase {
            step: Some((at, of)),
            ..
        } => format!("Rebase · {at} of {of}"),
        other => other.kind_name().to_string(),
    }
}

/// What Continue does, as the GPUI app names it.
fn continue_title(state: &ConflictState) -> String {
    let more = state
        .commits
        .iter()
        .any(|commit| commit.status == conflicts::CommitStatus::Pending);
    match &state.operation {
        ConflictOperation::Merge { .. } => "Finish the Merge".into(),
        ConflictOperation::Rebase { .. }
        | ConflictOperation::CherryPick
        | ConflictOperation::Revert
            if more =>
        {
            "Apply and Continue".into()
        }
        ConflictOperation::Rebase { .. } => "Apply and Finish the Rebase".into(),
        ConflictOperation::CherryPick => "Finish the Cherry-pick".into(),
        ConflictOperation::Revert => "Finish the Revert".into(),
        ConflictOperation::Unmerged => "Stage the Files".into(),
    }
}

/// Asks an agent to propose a resolution for each conflict, as the GPUI app's Ask the Agent about This Commit does,
/// naming the clone so its `conflicts` and `propose_resolution` tools find it.
fn prompt(state: &ConflictState) -> String {
    let files: Vec<&str> = state.files.iter().map(|file| file.path.as_str()).collect();
    let commit = state
        .stopped_commit
        .as_ref()
        .map(|commit| format!(" for commit {} (\"{}\")", commit.short_sha, commit.subject))
        .unwrap_or_default();
    format!(
        "Help me resolve the remaining {} conflicts{commit} in `{root}`: {}.\n\n\
         Call the `conflicts` tool (or run `redpen conflicts {root}`) to read the commit context and each conflict \
         with its Base/Current/Incoming sides, inspect relevant callers and tests, and call `propose_resolution` \
         (`redpen propose-resolution {root} <path> <hunk> <choice> …`) for each conflict whose resolution is clear. \
         Never change the files yourself. Summarize what you proposed and highlight any conflicts that need my \
         decision.",
        state.operation.kind_name().to_lowercase(),
        files.join(", "),
        root = state.root.display(),
    )
}

fn hunk_view(hunk: &ConflictHunk) -> ConflictHunkView {
    let line = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    ConflictHunkView {
        index: line(hunk.index),
        start_line: line(hunk.start_line),
        end_line: line(hunk.end_line),
        current: hunk.current.clone(),
        base: hunk.base.clone(),
        incoming: hunk.incoming.clone(),
        fingerprint: hunk.fingerprint.clone(),
    }
}

fn view(state: &ConflictState, proposals: Vec<ConflictProposal>) -> ConflictsView {
    let files: Vec<ConflictFileView> = state
        .files
        .iter()
        .map(|file| {
            let (kind, kept_by_current, problem) = match &file.kind {
                UnmergedKind::Content => (ConflictFileKind::Content, None, None),
                UnmergedKind::ModifyDelete { kept } => (
                    ConflictFileKind::ModifyDelete,
                    Some(*kept == conflicts::ConflictSide::Current),
                    None,
                ),
                UnmergedKind::BothDeleted => (ConflictFileKind::BothDeleted, None, None),
                UnmergedKind::Binary => (ConflictFileKind::Binary, None, None),
                UnmergedKind::MalformedMarkers(why) => {
                    (ConflictFileKind::Malformed, None, Some(why.clone()))
                }
            };
            ConflictFileView {
                path: file.path.clone(),
                kind,
                kept_by_current,
                problem,
                fingerprint: file.fingerprint.clone(),
                hunks: file.hunks.iter().map(hunk_view).collect(),
            }
        })
        .collect();
    // Only proposals on a conflict that's still there: one on a conflict since changed would apply to other lines.
    let proposals = proposals
        .into_iter()
        .filter_map(|proposal| {
            let file = files.iter().find(|file| file.path == proposal.path)?;
            let hunk = if proposal.hunk_hash == format!("special:{}", proposal.path) {
                (file.kind != ConflictFileKind::Content).then_some(None)?
            } else {
                file.hunks
                    .iter()
                    .any(|hunk| hunk.fingerprint == proposal.hunk_hash)
                    .then(|| Some(proposal.hunk_hash.clone()))?
            };
            Some(ConflictProposalView {
                id: proposal.id,
                path: proposal.path,
                hunk,
                pick: proposal.choice.into(),
                code: proposal.code,
                rationale: proposal.rationale,
                by: proposal.by,
            })
        })
        .collect();
    let stopped = state
        .stopped_commit
        .as_ref()
        .map(|commit| format!("{} {}", commit.short_sha, commit.subject));
    ConflictsView {
        key: key(state),
        root: state.root.display().to_string(),
        branch: state.branch.clone(),
        kind: kind(&state.operation),
        heading: heading(&state.operation),
        can_continue: state.operation.can_continue(),
        can_skip: state.operation.can_skip(),
        can_abort: state.operation.can_abort(),
        continue_title: continue_title(state),
        current_title: state.sides.current_title.clone(),
        current_detail: state.sides.current_detail.clone(),
        incoming_title: state.sides.incoming_title.clone(),
        incoming_detail: state.sides.incoming_detail.clone(),
        stopped,
        message: state.commit_message.clone(),
        files,
        proposals,
        prompt: prompt(state),
    }
}

/// Keeps a custom resolution's lines ending as the file's do, and ending, so it can't run into the line after it.
fn custom_lines(text: &str, sample: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let eol = if sample.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines = text.replace("\r\n", "\n");
    if eol == "\r\n" {
        lines = lines.replace('\n', "\r\n");
    }
    if !lines.ends_with('\n') {
        lines.push_str(eol);
    }
    lines
}

/// `text` with each of `hunks` replaced by what `choices` say for it. Every conflict needs a choice.
fn resolve_text(
    path: &str,
    text: &str,
    hunks: &[ConflictHunk],
    choices: &[HunkChoice],
) -> Result<String, FfiError> {
    let chosen: HashMap<&str, &HunkChoice> = choices
        .iter()
        .map(|choice| (choice.fingerprint.as_str(), choice))
        .collect();
    let undecided = hunks
        .iter()
        .filter(|hunk| !chosen.contains_key(hunk.fingerprint.as_str()))
        .count();
    if undecided > 0 {
        return Err(FfiError::Other(format!(
            "{undecided} of the conflicts in {path} have nothing chosen yet."
        )));
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for hunk in hunks {
        let start = hunk.start_line.saturating_sub(1).min(lines.len());
        let end = hunk.end_line.saturating_sub(1).min(lines.len());
        out.extend(lines[at.min(start)..start].iter().copied());
        let choice = chosen[hunk.fingerprint.as_str()];
        match choice.pick {
            HunkPick::Current => out.push_str(&hunk.current),
            HunkPick::Incoming => out.push_str(&hunk.incoming),
            HunkPick::Both => {
                out.push_str(&hunk.current);
                out.push_str(&hunk.incoming);
            }
            HunkPick::Custom => {
                out.push_str(&custom_lines(choice.text.as_deref().unwrap_or(""), text));
            }
        }
        at = end;
    }
    out.extend(lines[at.min(lines.len())..].iter().copied());
    if conflicts::has_conflict_markers(&out) {
        return Err(FfiError::Other(format!(
            "{path} would still have conflict markers in it."
        )));
    }
    Ok(out)
}

/// The text files and whole-file choices `resolutions` make of `state`'s files, checked against the files as they are
/// on disk now.
type Staged = (Vec<(String, String)>, Vec<(String, SpecialResolution)>);

fn staged(state: &ConflictState, resolutions: &[FileResolution]) -> Result<Staged, FfiError> {
    let mut text_files = vec![];
    let mut whole_files = vec![];
    for resolution in resolutions {
        let file = state.file(&resolution.path).ok_or_else(|| {
            FfiError::Other(format!("{} isn't in conflict now.", resolution.path))
        })?;
        if file.fingerprint != resolution.fingerprint {
            return Err(FfiError::Other(format!(
                "{} has changed since its conflicts were read. Read them again.",
                file.path
            )));
        }
        if let Some(pick) = resolution.whole {
            whole_files.push((file.path.clone(), pick.into()));
            continue;
        }
        if file.kind != UnmergedKind::Content {
            return Err(FfiError::Other(format!(
                "{} is kept or deleted as a whole file.",
                file.path
            )));
        }
        let text = file.text.as_deref().unwrap_or("");
        text_files.push((
            file.path.clone(),
            resolve_text(&file.path, text, &file.hunks, &resolution.hunks)?,
        ));
    }
    Ok((text_files, whole_files))
}

#[uniffi::export]
impl Core {
    /// The conflicts the clone `folder` is in is stopped on, with the agent's proposals for them, or none if it isn't.
    pub fn conflicts(&self, folder: String) -> Result<Option<ConflictsView>, FfiError> {
        let Some(state) = detect(&folder)? else {
            return Ok(None);
        };
        let proposals = self.database().conflict_proposals(&key(&state))?;
        Ok(Some(view(&state, proposals)))
    }

    /// Writes each of `resolutions` and stages it, so its file is no longer in conflict. Nothing is written if any of
    /// them can't be: a conflict without a choice, a file changed since it was read, or markers left in.
    pub fn stage_conflicts(
        &self,
        folder: String,
        resolutions: Vec<FileResolution>,
    ) -> Result<(), FfiError> {
        let state = stopped(&folder)?;
        let (text_files, whole_files) = staged(&state, &resolutions)?;
        conflicts::stage_all(&state.root, &text_files, &whole_files).map_err(failed)
    }

    /// Writes and stages `resolutions`, then goes on with the merge, rebase, cherry-pick or revert, with `message` as
    /// the commit's if it's given. The agent's proposals for this step are done with once it's past.
    pub fn continue_conflicts(
        &self,
        folder: String,
        resolutions: Vec<FileResolution>,
        message: Option<String>,
    ) -> Result<ConflictsStep, FfiError> {
        let state = stopped(&folder)?;
        // Read before git moves HEAD, which mid-rebase is part of the key.
        let key = key(&state);
        let (text_files, whole_files) = staged(&state, &resolutions)?;
        let outcome = conflicts::stage_and_continue(
            &state.root,
            &state.operation,
            &text_files,
            &whole_files,
            message.as_deref(),
        )
        .map_err(failed)?;
        self.database().clear_conflict_proposals(&key)?;
        Ok(match outcome {
            ContinueOutcome::Done => ConflictsStep::Done,
            ContinueOutcome::NextStep(_) => ConflictsStep::Next,
            ContinueOutcome::EmptyCommit(_) => ConflictsStep::Empty,
        })
    }

    /// Skips the commit a rebase, cherry-pick or revert is stopped on.
    pub fn skip_conflict_commit(&self, folder: String) -> Result<ConflictsStep, FfiError> {
        let state = stopped(&folder)?;
        let key = key(&state);
        let outcome = conflicts::skip_operation(&state.root, &state.operation).map_err(failed)?;
        self.database().clear_conflict_proposals(&key)?;
        Ok(match outcome {
            ContinueOutcome::Done => ConflictsStep::Done,
            ContinueOutcome::NextStep(_) => ConflictsStep::Next,
            ContinueOutcome::EmptyCommit(_) => ConflictsStep::Empty,
        })
    }

    /// Gives up the merge, rebase, cherry-pick or revert, putting the clone back as it was before it.
    pub fn abort_conflicts(&self, folder: String) -> Result<(), FfiError> {
        let state = stopped(&folder)?;
        let key = key(&state);
        conflicts::abort_operation(&state.root, &state.operation).map_err(failed)?;
        Ok(self.database().clear_conflict_proposals(&key)?)
    }

    /// Puts away the agent's proposal `id`, so it no longer shows on its conflict.
    pub fn dismiss_conflict_proposal(&self, id: i64) -> Result<(), FfiError> {
        Ok(self.database().dismiss_conflict_proposal(id)?)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::hooks::scratch_core;

    fn git(folder: &Path, args: &[&str]) -> bool {
        std::process::Command::new("git")
            .args(args)
            .current_dir(folder)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("GIT_EDITOR", "true")
            .output()
            .unwrap()
            .status
            .success()
    }

    fn pool(four: &str, sixteen: &str) -> String {
        let mut text = format!("package pool\n\nfunc Run(size int) error {{\n\t{four}\n");
        for n in 5..16 {
            text.push_str(&format!("\t// line {n}\n"));
        }
        text.push_str(&format!("\t{sixteen}\n\treturn nil\n}}\n"));
        text
    }

    /// A clone with `lease` and `main` both changed since they parted, for a merge or a rebase to stop on.
    fn clone(core: &Core, name: &str) -> PathBuf {
        let folder = core.folder.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        assert!(git(&folder, &["init", "-q", "-b", "main"]));
        assert!(git(&folder, &["config", "commit.gpgsign", "false"]));
        std::fs::write(folder.join("pool.go"), pool("go work(size)", "wait()")).unwrap();
        std::fs::write(folder.join("notes.md"), "Kept here.\n").unwrap();
        assert!(git(&folder, &["add", "."]));
        assert!(git(&folder, &["commit", "-qm", "pool"]));
        assert!(git(&folder, &["checkout", "-qb", "lease"]));
        std::fs::write(
            folder.join("pool.go"),
            pool("go work(size, lease)", "wait()"),
        )
        .unwrap();
        std::fs::write(folder.join("notes.md"), "Kept here, with the lease.\n").unwrap();
        assert!(git(&folder, &["commit", "-qam", "lease"]));
        std::fs::write(
            folder.join("pool.go"),
            pool("go work(size, lease)", "wait(lease)"),
        )
        .unwrap();
        assert!(git(&folder, &["commit", "-qam", "wait"]));
        assert!(git(&folder, &["checkout", "-q", "main"]));
        std::fs::write(
            folder.join("pool.go"),
            pool("go work(size, ctx)", "wait(ctx)"),
        )
        .unwrap();
        assert!(git(&folder, &["rm", "-q", "notes.md"]));
        assert!(git(&folder, &["commit", "-qam", "ctx"]));
        assert!(git(&folder, &["checkout", "-q", "lease"]));
        folder
    }

    fn pick(hunk: &ConflictHunkView, pick: HunkPick, text: Option<&str>) -> HunkChoice {
        HunkChoice {
            fingerprint: hunk.fingerprint.clone(),
            pick,
            text: text.map(str::to_string),
        }
    }

    #[test]
    fn a_clone_with_nothing_stopped_has_no_conflicts() {
        let core = scratch_core("conflicts-none", "");
        let folder = clone(&core, "none");
        assert_eq!(core.conflicts(folder.display().to_string()).unwrap(), None);
    }

    #[test]
    fn a_merge_is_resolved_with_a_side_an_agents_proposal_and_a_whole_file_choice() {
        let core = scratch_core("conflicts-merge", "");
        let folder = clone(&core, "merge");
        assert!(!git(&folder, &["merge", "main", "-m", "Merge main"]));
        let name = folder.display().to_string();

        let shown = core
            .conflicts(name.clone())
            .unwrap()
            .expect("stopped on conflicts");
        assert_eq!(shown.kind, ConflictKind::Merge);
        assert_eq!(shown.heading, "Merge");
        assert_eq!(shown.continue_title, "Finish the Merge");
        let paths: Vec<_> = shown
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.kind))
            .collect();
        assert_eq!(
            paths,
            [
                ("notes.md", ConflictFileKind::ModifyDelete),
                ("pool.go", ConflictFileKind::Content)
            ]
        );
        assert_eq!(shown.files[0].kept_by_current, Some(true));
        let go = &shown.files[1];
        assert_eq!(go.hunks.len(), 2);
        assert_eq!(go.hunks[0].current, "\tgo work(size, lease)\n");
        assert_eq!(go.hunks[0].incoming, "\tgo work(size, ctx)\n");
        assert!(shown.prompt.contains(&shown.root), "{}", shown.prompt);

        // The agent proposes through Red Pen's own command, naming the clone, and the app finds it on its conflict.
        let said = redpen_mcp::command(
            &core.database(),
            &[
                "propose-resolution",
                &name,
                "pool.go",
                "1",
                "custom",
                "\twait(ctx, lease)",
                "Both are needed.",
            ]
            .map(str::to_string),
        )
        .unwrap();
        assert!(said.contains("Proposed `custom`"), "{said}");
        let shown = core.conflicts(name.clone()).unwrap().unwrap();
        assert_eq!(shown.proposals.len(), 1);
        let proposal = &shown.proposals[0];
        assert_eq!(
            proposal.hunk.as_deref(),
            Some(go.hunks[1].fingerprint.as_str())
        );
        assert_eq!(proposal.pick, ProposalPick::Custom);
        assert_eq!(proposal.rationale, "Both are needed.");

        let choices = vec![
            pick(&go.hunks[0], HunkPick::Both, None),
            pick(&go.hunks[1], HunkPick::Custom, proposal.code.as_deref()),
        ];
        let resolved = pool(
            "go work(size, lease)\n\tgo work(size, ctx)",
            "wait(ctx, lease)",
        );

        // Nothing's written while a conflict has no choice, or a file's changed since it was read.
        let early = core.continue_conflicts(
            name.clone(),
            vec![FileResolution {
                path: "pool.go".into(),
                fingerprint: go.fingerprint.clone(),
                hunks: choices[..1].to_vec(),
                whole: None,
            }],
            None,
        );
        assert!(matches!(early, Err(FfiError::Other(said)) if said.contains("nothing chosen")));
        let stale = core.stage_conflicts(
            name.clone(),
            vec![FileResolution {
                path: "pool.go".into(),
                fingerprint: "elsewhen".into(),
                hunks: choices.clone(),
                whole: None,
            }],
        );
        assert!(matches!(stale, Err(FfiError::Other(said)) if said.contains("changed since")));
        assert!(
            std::fs::read_to_string(folder.join("pool.go"))
                .unwrap()
                .contains("<<<<<<<")
        );

        // A file is written and staged on its own, and leaves the conflicts.
        core.stage_conflicts(
            name.clone(),
            vec![FileResolution {
                path: "pool.go".into(),
                fingerprint: go.fingerprint.clone(),
                hunks: choices,
                whole: None,
            }],
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("pool.go")).unwrap(),
            resolved
        );
        let left = core.conflicts(name.clone()).unwrap().unwrap();
        let paths: Vec<_> = left.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["notes.md"]);

        // A proposal put away no longer shows.
        redpen_mcp::command(
            &core.database(),
            &[
                "propose-resolution",
                &name,
                "notes.md",
                "0",
                "keep_file",
                "Keep the notes.",
            ]
            .map(str::to_string),
        )
        .unwrap();
        let proposals = core.conflicts(name.clone()).unwrap().unwrap().proposals;
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].hunk, None);
        assert_eq!(proposals[0].pick, ProposalPick::KeepFile);
        core.dismiss_conflict_proposal(proposals[0].id).unwrap();
        assert!(
            core.conflicts(name.clone())
                .unwrap()
                .unwrap()
                .proposals
                .is_empty()
        );

        let step = core
            .continue_conflicts(
                name.clone(),
                vec![FileResolution {
                    path: "notes.md".into(),
                    fingerprint: left.files[0].fingerprint.clone(),
                    hunks: vec![],
                    whole: Some(FilePick::DeleteFile),
                }],
                None,
            )
            .unwrap();
        assert_eq!(step, ConflictsStep::Done);
        assert_eq!(core.conflicts(name).unwrap(), None);
        assert_eq!(
            std::fs::read_to_string(folder.join("pool.go")).unwrap(),
            resolved
        );
        assert!(!folder.join("notes.md").exists());
        assert!(
            core.database()
                .conflict_proposals(&shown.key)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_rebase_goes_commit_by_commit_and_can_be_given_up() {
        let core = scratch_core("conflicts-rebase", "");
        let folder = clone(&core, "rebase");
        assert!(!git(&folder, &["rebase", "main"]));
        let name = folder.display().to_string();

        let shown = core
            .conflicts(name.clone())
            .unwrap()
            .expect("stopped on conflicts");
        assert_eq!(shown.kind, ConflictKind::Rebase);
        assert_eq!(shown.heading, "Rebase · 1 of 2");
        assert_eq!(shown.continue_title, "Apply and Continue");
        assert!(shown.can_skip);
        assert!(
            shown
                .stopped
                .as_deref()
                .is_some_and(|commit| commit.ends_with(" lease"))
        );
        // An agent asked mid-rebase finds the same key, though HEAD is detached.
        redpen_mcp::command(
            &core.database(),
            &[
                "propose-resolution",
                &name,
                "pool.go",
                "0",
                "incoming",
                "Keep the context.",
            ]
            .map(str::to_string),
        )
        .unwrap();
        let shown = core.conflicts(name.clone()).unwrap().unwrap();
        assert_eq!(shown.proposals.len(), 1);
        assert_eq!(shown.proposals[0].pick, ProposalPick::Incoming);

        let go = shown
            .files
            .iter()
            .find(|file| file.path == "pool.go")
            .unwrap();
        let notes = shown.files.iter().find(|file| file.path == "notes.md");
        let mut resolutions = vec![FileResolution {
            path: "pool.go".into(),
            fingerprint: go.fingerprint.clone(),
            hunks: go
                .hunks
                .iter()
                .map(|hunk| pick(hunk, HunkPick::Current, None))
                .collect(),
            whole: None,
        }];
        if let Some(notes) = notes {
            resolutions.push(FileResolution {
                path: notes.path.clone(),
                fingerprint: notes.fingerprint.clone(),
                hunks: vec![],
                whole: Some(FilePick::KeepFile),
            });
        }
        let step = core
            .continue_conflicts(name.clone(), resolutions, None)
            .unwrap();
        assert_eq!(step, ConflictsStep::Next);
        // The first commit's proposals went with it, under the key it had then.
        assert!(
            core.database()
                .conflict_proposals(&shown.key)
                .unwrap()
                .is_empty()
        );
        let next = core
            .conflicts(name.clone())
            .unwrap()
            .expect("the second commit conflicts");
        assert_eq!(next.heading, "Rebase · 2 of 2");
        assert!(next.proposals.is_empty());

        redpen_mcp::command(
            &core.database(),
            &[
                "propose-resolution",
                &name,
                "pool.go",
                "0",
                "current",
                "Keep the context.",
            ]
            .map(str::to_string),
        )
        .unwrap();
        assert_eq!(
            core.conflicts(name.clone())
                .unwrap()
                .unwrap()
                .proposals
                .len(),
            1
        );
        core.abort_conflicts(name.clone()).unwrap();
        assert_eq!(core.conflicts(name).unwrap(), None);
        assert!(git(&folder, &["diff", "--quiet", "HEAD"]));
        assert!(
            core.database()
                .conflict_proposals(&next.key)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_rebases_commit_can_be_skipped_on_to_the_next() {
        let core = scratch_core("conflicts-skip", "");
        let folder = clone(&core, "skip");
        assert!(!git(&folder, &["rebase", "main"]));
        let name = folder.display().to_string();
        let first = core.conflicts(name.clone()).unwrap().unwrap();
        assert_eq!(first.heading, "Rebase · 1 of 2");

        assert_eq!(
            core.skip_conflict_commit(name.clone()).unwrap(),
            ConflictsStep::Next
        );
        let next = core.conflicts(name.clone()).unwrap().unwrap();
        assert_eq!(next.heading, "Rebase · 2 of 2");
        assert_eq!(
            core.skip_conflict_commit(name.clone()).unwrap(),
            ConflictsStep::Done
        );
        assert_eq!(core.conflicts(name).unwrap(), None);
        // Both of lease's commits skipped, it's main as it was.
        assert!(git(&folder, &["diff", "--quiet", "main"]));
    }

    #[test]
    fn a_custom_resolution_keeps_the_files_line_endings_and_ends_its_last_line() {
        assert_eq!(custom_lines("a\nb", "x\r\ny\r\n"), "a\r\nb\r\n");
        assert_eq!(custom_lines("a", "x\n"), "a\n");
        assert_eq!(custom_lines("", "x\n"), "");
    }
}
