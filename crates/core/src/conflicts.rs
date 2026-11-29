//! Resolving Git merge, rebase, cherry-pick and revert conflicts in a clone or managed worktree.
//!
//! Everything here runs the `git` program as the clone's owner would (matching ADR 0002), using
//! `GIT_OPTIONAL_LOCKS=0` for read-only probes so polling never collides with an agent or terminal
//! committing in the same clone.

use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use jiff::Timestamp;

use crate::copies::Remote;
use crate::diffs::fingerprint;
use crate::write_atomically;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// What kind of Git operation is paused on conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictOperation {
    Merge {
        /// Branch or commit being merged in, read from `MERGE_MSG` when available.
        incoming: Option<String>,
    },
    Rebase {
        /// Branch or commit being rebased onto, plus `(current, total)` commit step if known.
        onto: Option<String>,
        step: Option<(usize, usize)>,
    },
    CherryPick,
    Revert,
    /// Unmerged index entries without a `*_HEAD` file (such as `git stash pop` or `git apply -3`).
    Unmerged,
}

impl ConflictOperation {
    /// Short name for badges and headings.
    pub fn kind_name(&self) -> &'static str {
        match self {
            ConflictOperation::Merge { .. } => "Merge",
            ConflictOperation::Rebase { .. } => "Rebase",
            ConflictOperation::CherryPick => "Cherry-pick",
            ConflictOperation::Revert => "Revert",
            ConflictOperation::Unmerged => "Conflicts",
        }
    }

    /// Whether `continue_operation` can finish or advance this operation.
    pub fn can_continue(&self) -> bool {
        !matches!(self, ConflictOperation::Unmerged)
    }

    /// Whether `abort_operation` can cancel this operation.
    pub fn can_abort(&self) -> bool {
        !matches!(self, ConflictOperation::Unmerged)
    }

    /// Whether `skip_operation` can skip the paused commit (rebase, cherry-pick, or revert).
    pub fn can_skip(&self) -> bool {
        matches!(
            self,
            ConflictOperation::Rebase { .. }
                | ConflictOperation::CherryPick
                | ConflictOperation::Revert
        )
    }
}

/// Progress state of one commit in a multi-commit rebase, cherry-pick, or revert sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitStatus {
    Applied,
    Current,
    Pending,
}

/// One commit in an active multi-commit sequence (`done`, currently stopped, or `todo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitStep {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub status: CommitStatus,
    /// Todo verb such as `pick`, `reword`, `squash`, `fixup`, or `revert`.
    pub command: Option<String>,
}

/// Details of the commit currently paused on a conflict (rebase, cherry-pick, or revert).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppedCommit {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub body: String,
    pub author: String,
    pub message: String,
}

/// Clear, human-readable labels for Current (`ours`) vs Incoming (`theirs`), accounting for Git's
/// inverted sides during a rebase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideLabels {
    pub current_title: String,
    pub current_detail: Option<String>,
    pub incoming_title: String,
    pub incoming_detail: Option<String>,
}

/// Compact commit summary shown for merge-side commit provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSummary {
    pub short_sha: String,
    pub subject: String,
}

/// Preview metadata for special (non-marker) conflicts like Modify/Delete and Binary files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpecialPreview {
    pub current_bytes: Option<usize>,
    pub incoming_bytes: Option<usize>,
    pub base_bytes: Option<usize>,
    pub kept_text: Option<String>,
    pub kept_diff: Option<String>,
}

/// Which side of a modify/delete conflict kept the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSide {
    Current,
    Incoming,
}

/// How an unmerged path conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnmergedKind {
    /// Both sides modified or added text; conflict markers are in the working file.
    Content,
    /// Modified on one side and deleted on the other (`UD` or `DU`); no conflict markers.
    ModifyDelete { kept: ConflictSide },
    /// Deleted on both sides (`DD`).
    BothDeleted,
    /// Non-UTF-8 or binary file; resolved by choosing `--ours` or `--theirs`.
    Binary,
    /// UTF-8 file whose conflict markers could not be parsed cleanly.
    MalformedMarkers(String),
}

/// One conflict hunk parsed from a working file (`<<<<<<<` ... `>>>>>>>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictHunk {
    /// Zero-based index within the file, matching `DiffFile::conflicts()`.
    pub index: usize,
    /// One-based line number of the `<<<<<<<` opening marker.
    pub start_line: usize,
    /// One-based exclusive end line (the line after `>>>>>>>`).
    pub end_line: usize,
    pub current_label: String,
    pub base_label: Option<String>,
    pub incoming_label: String,
    pub current: String,
    pub base: Option<String>,
    pub incoming: String,
    /// Stable FNV-1a fingerprint of the raw conflict region, so Agent proposals match the exact hunk.
    pub fingerprint: String,
}

/// One unmerged file in the working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictedFile {
    pub path: String,
    pub kind: UnmergedKind,
    /// Working-tree text for UTF-8 text files (`Content` or `MalformedMarkers`).
    pub text: Option<String>,
    /// FNV-1a fingerprint of the file's bytes on disk (empty if deleted), to detect external edits.
    pub fingerprint: String,
    pub hunks: Vec<ConflictHunk>,
}

/// Snapshot of an in-progress conflict state in a clone or worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictState {
    pub root: PathBuf,
    pub branch: String,
    pub operation: ConflictOperation,
    pub files: Vec<ConflictedFile>,
    /// Commit sequence for multi-commit operations (rebase, multi-commit cherry-pick/revert).
    pub commits: Vec<CommitStep>,
    /// Details of the commit currently paused on a conflict, when applicable.
    pub stopped_commit: Option<StoppedCommit>,
    /// Pre-filled commit message for continuing this step (`rebase-merge/message`, `MERGE_MSG`, etc.).
    pub commit_message: Option<String>,
    /// Clear, side-aware labels for Current (`ours`) and Incoming (`theirs`).
    pub sides: SideLabels,
}

impl ConflictState {
    /// Total conflict hunks across all content-conflicted files, plus 1 for each special unmerged file.
    pub fn total_conflicts(&self) -> usize {
        self.files
            .iter()
            .map(|file| match file.kind {
                UnmergedKind::Content => file.hunks.len().max(1),
                UnmergedKind::ModifyDelete { .. }
                | UnmergedKind::BothDeleted
                | UnmergedKind::Binary
                | UnmergedKind::MalformedMarkers(_) => 1,
            })
            .sum()
    }

    pub fn file(&self, path: &str) -> Option<&ConflictedFile> {
        self.files.iter().find(|file| file.path == path)
    }
}

/// Resolution for non-marker conflicts (`ModifyDelete`, `BothDeleted`, `Binary`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialResolution {
    KeepFile,
    DeleteFile,
    KeepCurrent,
    KeepIncoming,
}

/// What happened after running `continue_operation` or `skip_operation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinueOutcome {
    /// The merge, rebase, cherry-pick or revert completed.
    Done,
    /// A multi-commit operation advanced to another commit that also has conflicts.
    NextStep(ConflictState),
    /// Continuing a rebase, cherry-pick, or revert resulted in an empty commit; the user can skip it.
    EmptyCommit(ConflictState),
}

/// How to bring a conflicting pull request up to date with its base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveStrategy {
    Merge,
    Rebase,
}

/// How an Agent proposes to resolve a conflict hunk or special file conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalChoice {
    Current,
    Incoming,
    Both,
    Custom,
    KeepFile,
    DeleteFile,
}

impl ProposalChoice {
    pub fn key(self) -> &'static str {
        match self {
            ProposalChoice::Current => "current",
            ProposalChoice::Incoming => "incoming",
            ProposalChoice::Both => "both",
            ProposalChoice::Custom => "custom",
            ProposalChoice::KeepFile => "keep_file",
            ProposalChoice::DeleteFile => "delete_file",
        }
    }

    pub fn from_key(key: &str) -> Option<ProposalChoice> {
        match key {
            "current" => Some(ProposalChoice::Current),
            "incoming" => Some(ProposalChoice::Incoming),
            "both" => Some(ProposalChoice::Both),
            "custom" => Some(ProposalChoice::Custom),
            "keep_file" => Some(ProposalChoice::KeepFile),
            "delete_file" => Some(ProposalChoice::DeleteFile),
            _ => None,
        }
    }
}

/// An Agent's proposed resolution for one conflict hunk, before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewProposal {
    pub path: String,
    pub hunk_index: usize,
    pub hunk_hash: String,
    pub choice: ProposalChoice,
    pub code: Option<String>,
    pub rationale: String,
    pub by: String,
}

/// An Agent's proposed resolution as stored in SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictProposal {
    pub id: i64,
    pub subject: String,
    pub path: String,
    pub hunk_index: usize,
    pub hunk_hash: String,
    pub choice: ProposalChoice,
    pub code: Option<String>,
    pub rationale: String,
    pub by: String,
    pub at: Timestamp,
    pub dismissed: bool,
}

/// One worktree listed by `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub detached: bool,
}

/// Active worktree backing a pull request conflict resolution session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrResolveSession {
    pub clone_root: PathBuf,
    pub worktree: PathBuf,
    /// True when Red Pen created this worktree and may remove it on cleanup.
    pub managed: bool,
    pub strategy: ResolveStrategy,
    pub branch: String,
    pub base: String,
}

/// Result of initiating conflict resolution for a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    Conflicted {
        session: PrResolveSession,
        state: Box<ConflictState>,
    },
    Clean {
        session: PrResolveSession,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ConflictError {
    #[error("git couldn't be run: {0}")]
    NoGit(#[source] io::Error),
    #[error("couldn't read or write {}: {error}", path.display())]
    Disk {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("git {doing} failed: {said}")]
    Git { doing: String, said: String },
    #[error("there are still {0} unresolved files to stage before continuing")]
    StillUnmerged(usize),
    #[error("there is no merge, rebase, cherry-pick or revert in progress to {0}")]
    NoOperation(&'static str),
    #[error("the branch {branch} is already checked out in {} with uncommitted changes", path.display())]
    DirtyWorktree { branch: String, path: PathBuf },
    #[error("{0} can't name a worktree folder in Red Pen's caches")]
    InvalidName(String),
}

/// Where Red Pen keeps managed conflict-resolution worktrees: `~/Library/Caches/tech.phin.redpen/resolve`.
pub fn resolve_folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Caches/tech.phin.redpen/resolve"))
}

/// Probes `path` for an active conflict operation or unmerged files. Returns `Ok(None)` when the
/// repository has neither unmerged paths nor an in-progress merge/rebase/cherry-pick/revert.
pub fn detect(path: &Path) -> Result<Option<ConflictState>, ConflictError> {
    let top = git_read(path, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(top.trim());
    let root = fs::canonicalize(&root).unwrap_or(root);

    let git_dir_raw = git_read(&root, &["rev-parse", "--git-dir"])?;
    let git_dir = {
        let p = PathBuf::from(git_dir_raw.trim());
        if p.is_absolute() { p } else { root.join(p) }
    };

    let operation = detect_operation(&root, &git_dir);
    let unmerged = read_unmerged(&root)?;

    let Some(operation) =
        operation.or_else(|| (!unmerged.is_empty()).then_some(ConflictOperation::Unmerged))
    else {
        return Ok(None);
    };

    let branch = match git_read(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        Ok(name) => name.trim().to_string(),
        Err(_) => {
            // During a rebase HEAD is detached; read the original branch name if available.
            read_trimmed(&git_dir.join("rebase-merge/head-name"))
                .or_else(|| read_trimmed(&git_dir.join("rebase-apply/head-name")))
                .map(|r| r.strip_prefix("refs/heads/").unwrap_or(&r).to_string())
                .unwrap_or_else(|| {
                    git_read(&root, &["rev-parse", "--short", "HEAD"])
                        .map(|s| s.trim().to_string())
                        .unwrap_or_else(|_| "HEAD".to_string())
                })
        }
    };

    let mut files = Vec::with_capacity(unmerged.len());
    for (xy, rel) in unmerged {
        let mut file = classify_file(&root, &xy, rel)?;
        if file.kind == UnmergedKind::Content && file.hunks.iter().any(|h| h.base.is_none()) {
            fill_missing_bases(&root, &file.path, &mut file.hunks);
        }
        files.push(file);
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));

    let (commits, stopped_commit, commit_message) =
        read_commit_context(&root, &git_dir, &operation);
    let sides = build_side_labels(&branch, &operation, stopped_commit.as_ref());

    Ok(Some(ConflictState {
        root,
        branch,
        operation,
        files,
        commits,
        stopped_commit,
        commit_message,
        sides,
    }))
}

fn detect_operation(root: &Path, git_dir: &Path) -> Option<ConflictOperation> {
    if git_dir.join("rebase-merge").is_dir() {
        let dir = git_dir.join("rebase-merge");
        let step = read_usize(&dir.join("msgnum")).zip(read_usize(&dir.join("end")));
        let onto = read_trimmed(&dir.join("onto")).map(|s| friendly_ref_name(root, &s));
        return Some(ConflictOperation::Rebase { onto, step });
    }
    if git_dir.join("rebase-apply").is_dir() {
        let dir = git_dir.join("rebase-apply");
        let step = read_usize(&dir.join("next")).zip(read_usize(&dir.join("last")));
        let onto = read_trimmed(&dir.join("onto")).map(|s| friendly_ref_name(root, &s));
        return Some(ConflictOperation::Rebase { onto, step });
    }
    if git_dir.join("MERGE_HEAD").is_file() {
        let incoming = parse_merge_msg_branch(&git_dir.join("MERGE_MSG"))
            .or_else(|| read_trimmed(&git_dir.join("MERGE_HEAD")).map(|s| short(&s).to_string()));
        return Some(ConflictOperation::Merge { incoming });
    }
    if git_dir.join("CHERRY_PICK_HEAD").is_file() {
        return Some(ConflictOperation::CherryPick);
    }
    if git_dir.join("REVERT_HEAD").is_file() {
        return Some(ConflictOperation::Revert);
    }
    None
}

/// Resolves a commit SHA to a friendly branch name when one points directly at it (preferring
/// local branches over remote-tracking branches), falling back to a 7-character short SHA.
fn friendly_ref_name(root: &Path, sha: &str) -> String {
    if let Ok(raw) = git_read(
        root,
        &[
            "for-each-ref",
            "--points-at",
            sha,
            "--format=%(refname:short)",
            "refs/heads",
            "refs/remotes",
        ],
    ) {
        let refs: Vec<&str> = raw
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.ends_with("/HEAD"))
            .collect();
        if let Some(local) = refs.iter().find(|r| !r.contains('/')) {
            return (*local).to_string();
        }
        if let Some(first) = refs.first() {
            return (*first).to_string();
        }
    }
    short(sha).to_string()
}

fn read_commit_context(
    root: &Path,
    git_dir: &Path,
    operation: &ConflictOperation,
) -> (Vec<CommitStep>, Option<StoppedCommit>, Option<String>) {
    match operation {
        ConflictOperation::Rebase { .. } => {
            let dir = if git_dir.join("rebase-merge").is_dir() {
                git_dir.join("rebase-merge")
            } else {
                git_dir.join("rebase-apply")
            };
            let stopped_sha = read_trimmed(&dir.join("stopped-sha"))
                .or_else(|| read_trimmed(&git_dir.join("REBASE_HEAD")))
                .or_else(|| read_trimmed(&dir.join("original-commit")));
            let stopped = stopped_sha
                .as_deref()
                .and_then(|sha| read_stopped_commit(root, sha));
            let message = read_raw_message(&dir.join("message"))
                .or_else(|| read_raw_message(&dir.join("msg")))
                .or_else(|| stopped.as_ref().map(|c| c.message.clone()));

            let mut commits = Vec::new();
            let done_lines = fs::read_to_string(dir.join("done")).unwrap_or_default();
            let todo_lines = fs::read_to_string(dir.join("git-rebase-todo")).unwrap_or_default();

            let mut done_steps = parse_todo_steps(&done_lines, CommitStatus::Applied);
            let mut marked_current = false;
            if let Some(ref target) = stopped_sha {
                for step in done_steps.iter_mut().rev() {
                    if shas_match(&step.sha, target) {
                        step.status = CommitStatus::Current;
                        marked_current = true;
                        break;
                    }
                }
            }
            commits.extend(done_steps);
            if !marked_current && let Some(ref cur) = stopped {
                commits.push(CommitStep {
                    sha: cur.sha.clone(),
                    short_sha: cur.short_sha.clone(),
                    subject: cur.subject.clone(),
                    status: CommitStatus::Current,
                    command: Some("pick".to_string()),
                });
            }
            commits.extend(parse_todo_steps(&todo_lines, CommitStatus::Pending));
            (commits, stopped, message)
        }
        ConflictOperation::CherryPick => {
            let stopped = read_trimmed(&git_dir.join("CHERRY_PICK_HEAD"))
                .and_then(|sha| read_stopped_commit(root, &sha));
            let message = read_raw_message(&git_dir.join("MERGE_MSG"))
                .or_else(|| stopped.as_ref().map(|c| c.message.clone()));
            let commits = read_sequencer_steps(git_dir, stopped.as_ref(), "pick");
            (commits, stopped, message)
        }
        ConflictOperation::Revert => {
            let stopped = read_trimmed(&git_dir.join("REVERT_HEAD"))
                .and_then(|sha| read_stopped_commit(root, &sha));
            let message = read_raw_message(&git_dir.join("MERGE_MSG"))
                .or_else(|| stopped.as_ref().map(|c| c.message.clone()));
            let commits = read_sequencer_steps(git_dir, stopped.as_ref(), "revert");
            (commits, stopped, message)
        }
        ConflictOperation::Merge { .. } => {
            let message = read_raw_message(&git_dir.join("MERGE_MSG"));
            (Vec::new(), None, message)
        }
        ConflictOperation::Unmerged => (Vec::new(), None, None),
    }
}

fn read_sequencer_steps(
    git_dir: &Path,
    stopped: Option<&StoppedCommit>,
    verb: &str,
) -> Vec<CommitStep> {
    let todo_path = git_dir.join("sequencer/todo");
    let Ok(todo_text) = fs::read_to_string(&todo_path) else {
        return Vec::new();
    };
    let mut commits = Vec::new();
    let parsed = parse_todo_steps(&todo_text, CommitStatus::Pending);
    if let Some(cur) = stopped {
        let has_cur = parsed.iter().any(|step| shas_match(&step.sha, &cur.sha));
        if !has_cur {
            commits.push(CommitStep {
                sha: cur.sha.clone(),
                short_sha: cur.short_sha.clone(),
                subject: cur.subject.clone(),
                status: CommitStatus::Current,
                command: Some(verb.to_string()),
            });
        }
    }
    for mut step in parsed {
        if let Some(cur) = stopped
            && shas_match(&step.sha, &cur.sha)
        {
            step.status = CommitStatus::Current;
        }
        commits.push(step);
    }
    if commits.len() <= 1 {
        return Vec::new();
    }
    commits
}

fn parse_todo_steps(text: &str, status: CommitStatus) -> Vec<CommitStep> {
    let mut steps = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(3, char::is_whitespace);
        let Some(cmd) = parts.next() else { continue };
        let normalized = match cmd {
            "pick" | "p" => "pick",
            "reword" | "r" => "reword",
            "edit" | "e" => "edit",
            "squash" | "s" => "squash",
            "fixup" | "f" => "fixup",
            "revert" => "revert",
            _ => continue,
        };
        let rest = parts.next().unwrap_or("").trim();
        // `fixup -C <sha>` / `fixup -c <sha>` carry a flag before the SHA.
        let (sha, subject) = if rest.starts_with('-') {
            let tail = parts.next().unwrap_or("").trim();
            let mut tail_parts = tail.splitn(2, char::is_whitespace);
            let sha = tail_parts.next().unwrap_or("").trim();
            let subj = tail_parts.next().unwrap_or("").trim();
            (sha, subj)
        } else {
            let subj = parts.next().unwrap_or("").trim();
            (rest, subj)
        };
        if sha.len() < 4 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let subject = subject
            .strip_prefix("# ")
            .unwrap_or(subject)
            .trim()
            .to_string();
        steps.push(CommitStep {
            sha: sha.to_string(),
            short_sha: short(sha).to_string(),
            subject,
            status,
            command: Some(normalized.to_string()),
        });
    }
    steps
}

fn shas_match(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a.starts_with(b) || b.starts_with(a))
}

fn read_stopped_commit(root: &Path, sha: &str) -> Option<StoppedCommit> {
    let out = git_read(
        root,
        &["show", "-s", "--format=%H%x1f%h%x1f%an%x1f%s%x1f%b", sha],
    )
    .ok()?;
    let mut parts = out.splitn(5, '\x1f');
    let full = parts.next()?.trim().to_string();
    let short_sha = parts.next()?.trim().to_string();
    let author = parts.next()?.trim().to_string();
    let subject = parts.next()?.trim().to_string();
    let body = parts.next().unwrap_or("").trim().to_string();
    let message = if body.is_empty() {
        format!("{subject}\n")
    } else {
        format!("{subject}\n\n{body}\n")
    };
    Some(StoppedCommit {
        sha: full,
        short_sha,
        subject,
        body,
        author,
        message,
    })
}

fn read_raw_message(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    // Strip Git's `#` comment lines from default MERGE_MSG / rebase message files.
    let cleaned: Vec<&str> = raw
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect();
    let joined = cleaned.join("\n").trim().to_string();
    (!joined.is_empty()).then_some(joined)
}

fn build_side_labels(
    branch: &str,
    operation: &ConflictOperation,
    stopped: Option<&StoppedCommit>,
) -> SideLabels {
    match operation {
        ConflictOperation::Merge { incoming } => SideLabels {
            current_title: branch.to_string(),
            current_detail: Some("HEAD".to_string()),
            incoming_title: incoming.clone().unwrap_or_else(|| "Incoming".to_string()),
            incoming_detail: Some("MERGE_HEAD".to_string()),
        },
        ConflictOperation::Rebase { onto, .. } => {
            let onto_name = onto.as_deref().unwrap_or("target");
            let (inc_title, inc_detail) = match stopped {
                Some(commit) => (
                    format!("Commit {}", commit.short_sha),
                    (!commit.subject.is_empty()).then(|| commit.subject.clone()),
                ),
                None => (branch.to_string(), Some("Replayed commit".to_string())),
            };
            SideLabels {
                current_title: format!("Onto {onto_name}"),
                current_detail: Some("Rebased so far".to_string()),
                incoming_title: inc_title,
                incoming_detail: inc_detail,
            }
        }
        ConflictOperation::CherryPick => {
            let (inc_title, inc_detail) = match stopped {
                Some(commit) => (
                    format!("Picked {}", commit.short_sha),
                    (!commit.subject.is_empty()).then(|| commit.subject.clone()),
                ),
                None => ("Cherry-picked commit".to_string(), None),
            };
            SideLabels {
                current_title: branch.to_string(),
                current_detail: Some("HEAD".to_string()),
                incoming_title: inc_title,
                incoming_detail: inc_detail,
            }
        }
        ConflictOperation::Revert => {
            let (inc_title, inc_detail) = match stopped {
                Some(commit) => (
                    format!("Reverting {}", commit.short_sha),
                    (!commit.subject.is_empty()).then(|| commit.subject.clone()),
                ),
                None => ("Reverted commit".to_string(), None),
            };
            SideLabels {
                current_title: branch.to_string(),
                current_detail: Some("HEAD".to_string()),
                incoming_title: inc_title,
                incoming_detail: inc_detail,
            }
        }
        ConflictOperation::Unmerged => SideLabels {
            current_title: branch.to_string(),
            current_detail: Some("Current".to_string()),
            incoming_title: "Incoming".to_string(),
            incoming_detail: None,
        },
    }
}

/// Reconstructs diff3 `base` sections from Git's index stages (`:1:`, `:2:`, `:3:`) for conflicts
/// started outside Red Pen without `merge.conflictStyle=diff3`/`zdiff3`. Never touches the worktree.
fn fill_missing_bases(root: &Path, path: &str, hunks: &mut [ConflictHunk]) {
    let Some(base_bytes) = git_show_stage(root, 1, path) else {
        return;
    };
    let Some(ours_bytes) = git_show_stage(root, 2, path) else {
        return;
    };
    let Some(theirs_bytes) = git_show_stage(root, 3, path) else {
        return;
    };
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("redpen-diff3-{pid}-{seq}"));
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let ours_p = dir.join("ours");
    let base_p = dir.join("base");
    let theirs_p = dir.join("theirs");
    let ok = fs::write(&ours_p, &ours_bytes).is_ok()
        && fs::write(&base_p, &base_bytes).is_ok()
        && fs::write(&theirs_p, &theirs_bytes).is_ok();
    if ok
        && let Ok(output) = Command::new("git")
            .args(["merge-file", "--diff3", "-p"])
            .arg(&ours_p)
            .arg(&base_p)
            .arg(&theirs_p)
            .output()
    {
        let merged = String::from_utf8_lossy(&output.stdout);
        if let Ok(diff3_hunks) = parse_hunks(&merged) {
            let same_count = diff3_hunks.len() == hunks.len();
            for (ix, hunk) in hunks.iter_mut().enumerate() {
                if hunk.base.is_some() {
                    continue;
                }
                let matched = diff3_hunks
                    .iter()
                    .find(|d| d.current == hunk.current && d.incoming == hunk.incoming)
                    .or_else(|| same_count.then(|| diff3_hunks.get(ix)).flatten());
                if let Some(d) = matched
                    && let Some(ref b) = d.base
                {
                    hunk.base = Some(b.clone());
                    hunk.base_label = Some("base".to_string());
                }
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

fn git_show_stage(root: &Path, stage: u8, path: &str) -> Option<Vec<u8>> {
    let spec = format!(":{stage}:{path}");
    let output = run_git(root, &["show", &spec], true, false).ok()?;
    output.status.success().then_some(output.stdout)
}

/// The whole of a conflicted file as each side has it: the index's stages 2 (Current) and 3 (Incoming), for
/// laying it out whole (`crate::merge`). A side that isn't there, or isn't text, is `None`.
pub fn side_texts(root: &Path, path: &str) -> (Option<String>, Option<String>) {
    let text =
        |stage| git_show_stage(root, stage, path).and_then(|bytes| String::from_utf8(bytes).ok());
    (text(2), text(3))
}

/// Returns the original patch (`git show --stat --patch`) of a commit, used to show commit intent
/// during rebase, cherry-pick, or revert conflict resolution.
pub fn original_commit_patch(root: &Path, sha: &str) -> Result<String, ConflictError> {
    git_read(root, &["show", "--no-color", "--stat", "--patch", sha])
}

/// Returns `(current_commits, incoming_commits)` that modified `path` since the merge base during
/// an active merge conflict.
pub fn merge_file_commits(root: &Path, path: &str) -> (Vec<CommitSummary>, Vec<CommitSummary>) {
    let Ok(base) = git_read(root, &["merge-base", "HEAD", "MERGE_HEAD"]) else {
        return (Vec::new(), Vec::new());
    };
    let base = base.trim();
    if base.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let current = log_summaries(root, &format!("{base}..HEAD"), path);
    let incoming = log_summaries(root, &format!("{base}..MERGE_HEAD"), path);
    (current, incoming)
}

fn log_summaries(root: &Path, range: &str, path: &str) -> Vec<CommitSummary> {
    let Ok(raw) = git_read(
        root,
        &[
            "log",
            "--no-merges",
            "--format=%h%x09%s",
            "-n",
            "8",
            range,
            "--",
            path,
        ],
    ) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|line| {
            let (sha, subject) = line.split_once('\t')?;
            Some(CommitSummary {
                short_sha: sha.trim().to_string(),
                subject: subject.trim().to_string(),
            })
        })
        .collect()
}

/// Reads preview metadata for a special (non-marker) conflict: byte sizes for each Git stage,
/// plus the kept file's text and diff against the common base for `ModifyDelete` conflicts.
pub fn special_preview(root: &Path, file: &ConflictedFile) -> SpecialPreview {
    let base_bytes = git_show_stage(root, 1, &file.path);
    let current_bytes = git_show_stage(root, 2, &file.path);
    let incoming_bytes = git_show_stage(root, 3, &file.path);
    let mut preview = SpecialPreview {
        base_bytes: base_bytes.as_ref().map(Vec::len),
        current_bytes: current_bytes.as_ref().map(Vec::len),
        incoming_bytes: incoming_bytes.as_ref().map(Vec::len),
        kept_text: None,
        kept_diff: None,
    };
    if let UnmergedKind::ModifyDelete { kept } = file.kind {
        let kept_raw = match kept {
            ConflictSide::Current => current_bytes.as_deref(),
            ConflictSide::Incoming => incoming_bytes.as_deref(),
        };
        if let Some(bytes) = kept_raw
            && !bytes.contains(&0)
            && let Ok(text) = std::str::from_utf8(bytes)
        {
            let clipped: String = text.lines().take(120).collect::<Vec<_>>().join("\n");
            preview.kept_text = Some(clipped);
            if let Some(base_raw) = base_bytes.as_deref()
                && !base_raw.contains(&0)
                && let Ok(base_text) = std::str::from_utf8(base_raw)
                && let Some(diff) = diff_two_strings(&file.path, base_text, text)
            {
                preview.kept_diff = Some(diff);
            }
        }
    }
    preview
}

/// Generates a unified diff preview of the commit's buffered resolutions against `HEAD` without
/// mutating the working tree.
pub fn preview_commit_diff(
    root: &Path,
    text_files: &[(String, String)],
    special_files: &[(String, SpecialResolution)],
) -> String {
    let mut out = String::new();
    for (path, resolved) in text_files {
        let head_text = git_read(root, &["show", &format!("HEAD:{path}")]).unwrap_or_default();
        if let Some(diff) = diff_two_strings(path, &head_text, resolved) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&diff);
        }
    }
    for (path, res) in special_files {
        if !out.is_empty() {
            out.push('\n');
        }
        let summary = match res {
            SpecialResolution::KeepFile => format!("--- {path}\n+++ {path} (kept)\n"),
            SpecialResolution::DeleteFile => format!("--- {path}\n+++ /dev/null (deleted)\n"),
            SpecialResolution::KeepCurrent => format!("--- {path}\n+++ {path} (kept current)\n"),
            SpecialResolution::KeepIncoming => {
                format!("--- {path}\n+++ {path} (kept incoming)\n")
            }
        };
        out.push_str(&summary);
    }
    out
}

fn diff_two_strings(path: &str, old: &str, new: &str) -> Option<String> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("redpen-diff-{pid}-{seq}"));
    fs::create_dir_all(&dir).ok()?;
    let old_p = dir.join("old");
    let new_p = dir.join("new");
    let _ = fs::write(&old_p, old);
    let _ = fs::write(&new_p, new);
    let output = Command::new("git")
        .args(["diff", "--no-index", "--no-color", "--unified=3"])
        .arg(&old_p)
        .arg(&new_p)
        .output()
        .ok();
    let _ = fs::remove_dir_all(&dir);
    let output = output?;
    let raw = String::from_utf8_lossy(&output.stdout);
    if raw.trim().is_empty() {
        return None;
    }
    // Replace temp paths in the unified header with the real repository path.
    let mut cleaned = String::new();
    for line in raw.lines() {
        if line.starts_with("diff --git ") {
            cleaned.push_str(&format!("diff --git a/{path} b/{path}\n"));
        } else if line.starts_with("--- ") {
            cleaned.push_str(&format!("--- a/{path}\n"));
        } else if line.starts_with("+++ ") {
            cleaned.push_str(&format!("+++ b/{path}\n"));
        } else {
            cleaned.push_str(line);
            cleaned.push('\n');
        }
    }
    Some(cleaned)
}

/// Byte ranges of a line partitioned into unchanged (`false`) and changed (`true`) segments.
pub type DiffSpans = Vec<(Range<usize>, bool)>;

/// Computes intra-line token diff spans between `a` and `b`, returning `(a_spans, b_spans)` where
/// each `(byte_range, changed)` entry partitions the string in order.
pub fn inline_diff_spans(a: &str, b: &str) -> (DiffSpans, DiffSpans) {
    let a_tokens = split_tokens(a);
    let b_tokens = split_tokens(b);
    let n = a_tokens.len();
    let m = b_tokens.len();
    // Guard against quadratic blowup on very long minified lines.
    if n == 0 || m == 0 || n * m > 40_000 {
        let a_out = if a.is_empty() {
            Vec::new()
        } else {
            vec![(0..a.len(), a != b)]
        };
        let b_out = if b.is_empty() {
            Vec::new()
        } else {
            vec![(0..b.len(), a != b)]
        };
        return (a_out, b_out);
    }

    let mut dp = vec![0u32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let idx = i * (m + 1) + j;
            if a[a_tokens[i].clone()] == b[b_tokens[j].clone()] {
                dp[idx] = dp[(i + 1) * (m + 1) + (j + 1)] + 1;
            } else {
                dp[idx] = dp[(i + 1) * (m + 1) + j].max(dp[i * (m + 1) + (j + 1)]);
            }
        }
    }

    let mut a_changed = vec![true; n];
    let mut b_changed = vec![true; m];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[a_tokens[i].clone()] == b[b_tokens[j].clone()] {
            a_changed[i] = false;
            b_changed[j] = false;
            i += 1;
            j += 1;
        } else if dp[(i + 1) * (m + 1) + j] >= dp[i * (m + 1) + (j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }

    (
        merge_token_spans(&a_tokens, &a_changed),
        merge_token_spans(&b_tokens, &b_changed),
    )
}

/// How one line of a conflict's side stands against what it's compared with: the common ancestor,
/// or the other side when the conflict has no base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineChange {
    /// The side added or rewrote this line.
    pub changed: bool,
    /// The zero-based line it is, or replaced, in what it's compared with; `None` for a line added
    /// where nothing was.
    pub was: Option<usize>,
}

/// Compares `side` with `from` line by line, saying for each line of `side` whether it changed and
/// which line of `from` it stands for, so a merge view can shade only what a side did and highlight
/// the words it changed within a rewritten line.
pub fn changed_lines(from: &str, side: &str) -> Vec<LineChange> {
    let a: Vec<&str> = from.lines().collect();
    let b: Vec<&str> = side.lines().collect();
    let (n, m) = (a.len(), b.len());
    // Conflict hunks are small; a huge one is shown as wholly changed rather than diffed slowly.
    if n == 0 || n * m > 250_000 {
        return vec![
            LineChange {
                changed: true,
                was: None,
            };
            m
        ];
    }
    let mut dp = vec![0u32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * (m + 1) + j] = if a[i] == b[j] {
                dp[(i + 1) * (m + 1) + j + 1] + 1
            } else {
                dp[(i + 1) * (m + 1) + j].max(dp[i * (m + 1) + j + 1])
            };
        }
    }
    let mut out = Vec::with_capacity(m);
    let (mut i, mut j) = (0, 0);
    // Lines of `from` dropped since the last match, and the lines of `side` added in their place.
    let mut dropped = i..i;
    let mut added = j..j;
    loop {
        if j < m && i < n && a[i] == b[j] {
            out.extend(pair_rewrites(&a, &b, dropped, added));
            out.push(LineChange {
                changed: false,
                was: Some(i),
            });
            i += 1;
            j += 1;
            dropped = i..i;
            added = j..j;
        } else if j < m && (i >= n || dp[(i + 1) * (m + 1) + j] < dp[i * (m + 1) + j + 1]) {
            j += 1;
            added.end = j;
        } else if i < n {
            i += 1;
            dropped.end = i;
        } else {
            out.extend(pair_rewrites(&a, &b, dropped, added));
            return out;
        }
    }
}

/// How many dropped lines past the last paired one an added line is compared with.
const LOOK_AHEAD: usize = 4;

/// Says which dropped line each added line rewrote: the next one, in order, that's at least half the same, so
/// a changed line is compared word by word with the line it came from and a line that's new is shaded whole.
fn pair_rewrites(
    from: &[&str],
    side: &[&str],
    dropped: Range<usize>,
    added: Range<usize>,
) -> Vec<LineChange> {
    let mut next = dropped.start;
    added
        .map(|j| {
            // Looking a few lines ahead is enough to step over a line or two deleted between rewrites,
            // and keeps a huge rewritten hunk from comparing every line with every other.
            let ahead = dropped.end.min(next + LOOK_AHEAD);
            let was = (next..ahead).find(|&i| similarity(from[i], side[j]) >= 0.5);
            if let Some(i) = was {
                next = i + 1;
            }
            LineChange { changed: true, was }
        })
        .collect()
}

/// How much of two lines is the same, from 0 to 1, by the bytes their word diff leaves unchanged; leading
/// indentation doesn't count, so two lines aren't alike only for being indented alike.
fn similarity(a: &str, b: &str) -> f32 {
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let (sa, sb) = inline_diff_spans(a, b);
    let same = |spans: &DiffSpans| -> usize {
        spans
            .iter()
            .filter(|(_, changed)| !changed)
            .map(|(r, _)| r.len())
            .sum()
    };
    (same(&sa) + same(&sb)) as f32 / (a.len() + b.len()) as f32
}

fn split_tokens(s: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start: Option<(usize, u8)> = None;
    let kind_of = |c: char| -> u8 {
        if c.is_alphanumeric() || c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    for (idx, c) in s.char_indices() {
        let k = kind_of(c);
        match start {
            Some((_, prev_k)) if prev_k == k && k != 2 => {}
            Some((st, _)) => {
                out.push(st..idx);
                start = Some((idx, k));
            }
            None => start = Some((idx, k)),
        }
    }
    if let Some((st, _)) = start {
        out.push(st..s.len());
    }
    out
}

fn merge_token_spans(tokens: &[Range<usize>], changed: &[bool]) -> Vec<(Range<usize>, bool)> {
    let mut merged: Vec<(Range<usize>, bool)> = Vec::new();
    for (range, &is_changed) in tokens.iter().zip(changed.iter()) {
        if let Some((last_range, last_changed)) = merged.last_mut()
            && *last_changed == is_changed
            && last_range.end == range.start
        {
            last_range.end = range.end;
        } else {
            merged.push((range.clone(), is_changed));
        }
    }
    merged
}

fn parse_merge_msg_branch(path: &Path) -> Option<String> {
    let first = fs::read_to_string(path)
        .ok()?
        .lines()
        .next()?
        .trim()
        .to_string();
    for prefix in [
        "Merge branch '",
        "Merge remote-tracking branch '",
        "Merge tag '",
    ] {
        if let Some(rest) = first.strip_prefix(prefix)
            && let Some((name, _)) = rest.split_once('\'')
        {
            return Some(name.to_string());
        }
    }
    None
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_usize(path: &Path) -> Option<usize> {
    read_trimmed(path)?.parse().ok()
}

fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

/// Unmerged paths from `git status --porcelain=v2 -z`: `(xy, path)`.
fn read_unmerged(root: &Path) -> Result<Vec<(String, String)>, ConflictError> {
    let raw = git_read(root, &["status", "--porcelain=v2", "-z"])?;
    let mut out = Vec::new();
    let mut parts = raw.split('\0');
    while let Some(entry) = parts.next() {
        if entry.is_empty() {
            continue;
        }
        // Rename/copy entries consume an extra NUL-terminated original path.
        if entry.starts_with("2 ") {
            let _ = parts.next();
            continue;
        }
        if let Some(rest) = entry.strip_prefix("u ") {
            // Format: `u <xy> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>`
            let mut fields = rest.splitn(10, ' ');
            let Some(xy) = fields.next() else {
                continue;
            };
            let Some(path) = fields.nth(8) else {
                continue;
            };
            out.push((xy.to_string(), path.to_string()));
        }
    }
    Ok(out)
}

fn classify_file(root: &Path, xy: &str, path: String) -> Result<ConflictedFile, ConflictError> {
    if xy == "DD" {
        return Ok(ConflictedFile {
            path,
            kind: UnmergedKind::BothDeleted,
            text: None,
            fingerprint: String::new(),
            hunks: vec![],
        });
    }
    if xy == "UD" {
        return Ok(ConflictedFile {
            path,
            kind: UnmergedKind::ModifyDelete {
                kept: ConflictSide::Current,
            },
            text: None,
            fingerprint: String::new(),
            hunks: vec![],
        });
    }
    if xy == "DU" {
        return Ok(ConflictedFile {
            path,
            kind: UnmergedKind::ModifyDelete {
                kept: ConflictSide::Incoming,
            },
            text: None,
            fingerprint: String::new(),
            hunks: vec![],
        });
    }

    let full = root.join(&path);
    let bytes = match fs::read(&full) {
        Ok(bytes) => bytes,
        Err(error) => {
            return Err(ConflictError::Disk { path: full, error });
        }
    };
    let file_hash = fingerprint(&String::from_utf8_lossy(&bytes));
    if bytes.contains(&0) {
        return Ok(ConflictedFile {
            path,
            kind: UnmergedKind::Binary,
            text: None,
            fingerprint: file_hash,
            hunks: vec![],
        });
    }
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(ConflictedFile {
            path,
            kind: UnmergedKind::Binary,
            text: None,
            fingerprint: file_hash,
            hunks: vec![],
        });
    };

    match parse_hunks(&text) {
        Ok(hunks) => Ok(ConflictedFile {
            path,
            kind: UnmergedKind::Content,
            text: Some(text),
            fingerprint: file_hash,
            hunks,
        }),
        Err(why) => Ok(ConflictedFile {
            path,
            kind: UnmergedKind::MalformedMarkers(why),
            text: Some(text),
            fingerprint: file_hash,
            hunks: vec![],
        }),
    }
}

/// Parses Git conflict markers (`<<<<<<<`, optional `|||||||` diff3 base, `=======`, `>>>>>>>`)
/// using the same rules as `gpui-component`'s `DiffFile::parse_conflicts`.
pub fn parse_hunks(text: &str) -> Result<Vec<ConflictHunk>, String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Part {
        Current,
        Base,
        Incoming,
    }
    struct Open {
        part: Part,
        start_line: usize,
        current_label: String,
        base_label: Option<String>,
        current: String,
        base: Option<String>,
        incoming: String,
        raw: String,
    }

    let mut hunks = Vec::new();
    let mut open: Option<Open> = None;

    for (ix, line) in text.split_inclusive('\n').enumerate() {
        let line_no = ix + 1;
        let content = line.trim_end_matches(['\n', '\r']);
        let marker = |prefix: &str| {
            content
                .strip_prefix(prefix)
                .filter(|rest| rest.is_empty() || rest.starts_with(' '))
                .map(|rest| rest.trim().to_string())
        };
        let (opening, base, separator, closing) = (
            marker("<<<<<<<"),
            marker("|||||||"),
            marker("======="),
            marker(">>>>>>>"),
        );

        match open.as_mut() {
            None => {
                if let Some(label) = opening {
                    open = Some(Open {
                        part: Part::Current,
                        start_line: line_no,
                        current_label: label,
                        base_label: None,
                        current: String::new(),
                        base: None,
                        incoming: String::new(),
                        raw: line.to_string(),
                    });
                    continue;
                }
                if base.is_some() || closing.is_some() {
                    return Err(format!(
                        "line {line_no}: conflict marker outside a conflict"
                    ));
                }
            }
            Some(cur) => {
                if opening.is_some() {
                    return Err(format!("line {line_no}: nested conflict marker"));
                }
                cur.raw.push_str(line);
                match (cur.part, base, separator, closing) {
                    (Part::Current, Some(label), _, _) => {
                        cur.base_label = Some(label);
                        cur.base = Some(String::new());
                        cur.part = Part::Base;
                    }
                    (Part::Current | Part::Base, _, Some(_), _) => {
                        cur.part = Part::Incoming;
                    }
                    (Part::Incoming, _, _, Some(label)) => {
                        let finished = open.take().expect("open conflict");
                        let index = hunks.len();
                        hunks.push(ConflictHunk {
                            index,
                            start_line: finished.start_line,
                            end_line: line_no + 1,
                            current_label: finished.current_label,
                            base_label: finished.base_label,
                            incoming_label: label,
                            current: finished.current,
                            base: finished.base,
                            incoming: finished.incoming,
                            fingerprint: fingerprint(&finished.raw),
                        });
                    }
                    (Part::Current, _, _, _) => cur.current.push_str(line),
                    (Part::Base, _, _, _) => {
                        if let Some(b) = &mut cur.base {
                            b.push_str(line);
                        }
                    }
                    (Part::Incoming, _, _, _) => cur.incoming.push_str(line),
                }
            }
        }
    }

    if let Some(cur) = open {
        return Err(format!("line {}: unterminated conflict", cur.start_line));
    }
    Ok(hunks)
}

/// Whether `text` still contains opening or closing Git conflict markers at the start of any line.
pub fn has_conflict_markers(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim_end_matches('\r');
        ["<<<<<<<", ">>>>>>>"].iter().any(|prefix| {
            trimmed
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        })
    })
}

/// Context lines before and after `[start_line, end_line)` (1-based) for presenting a hunk to an Agent.
pub fn context_around(
    text: &str,
    start_line: usize,
    end_line: usize,
    radius: usize,
) -> (String, String) {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let before_end = start_line.saturating_sub(1).min(lines.len());
    let before_start = before_end.saturating_sub(radius);
    let after_start = end_line.saturating_sub(1).min(lines.len());
    let after_end = (after_start + radius).min(lines.len());
    (
        lines[before_start..before_end].concat(),
        lines[after_start..after_end].concat(),
    )
}

/// Writes `resolved_text` atomically to `root/path` (preserving existing file permissions) and stages it with `git add`.
pub fn write_and_stage(root: &Path, path: &str, resolved_text: &str) -> Result<(), ConflictError> {
    let full = root.join(path);
    let perms = fs::metadata(&full).ok().map(|meta| meta.permissions());
    write_atomically(&full, resolved_text.as_bytes()).map_err(|error| ConflictError::Disk {
        path: full.clone(),
        error,
    })?;
    if let Some(perms) = perms {
        let _ = fs::set_permissions(&full, perms);
    }
    git_write(root, &["add", "--", path])?;
    Ok(())
}

/// Resolves a `ModifyDelete`, `BothDeleted`, or `Binary` unmerged path and stages the result.
pub fn resolve_special(
    root: &Path,
    path: &str,
    resolution: SpecialResolution,
) -> Result<(), ConflictError> {
    match resolution {
        SpecialResolution::KeepFile => {
            git_write(root, &["add", "--", path])?;
        }
        SpecialResolution::DeleteFile => {
            git_write(root, &["rm", "-f", "--", path])?;
        }
        SpecialResolution::KeepCurrent => {
            git_write(root, &["checkout", "--ours", "--", path])?;
            git_write(root, &["add", "--", path])?;
        }
        SpecialResolution::KeepIncoming => {
            git_write(root, &["checkout", "--theirs", "--", path])?;
            git_write(root, &["add", "--", path])?;
        }
    }
    Ok(())
}

/// How many unmerged entries remain in the index.
pub fn unmerged_count(root: &Path) -> Result<usize, ConflictError> {
    Ok(read_unmerged(root)?.len())
}

/// Continues an in-progress merge, rebase, cherry-pick, or revert once all files are staged.
pub fn continue_operation(
    root: &Path,
    operation: &ConflictOperation,
) -> Result<ContinueOutcome, ConflictError> {
    continue_operation_with_message(root, operation, None)
}

/// Continues an in-progress merge, rebase, cherry-pick, or revert, optionally replacing the commit
/// message with `message`. Detects when a rebase/cherry-pick/revert commit becomes empty after
/// resolution and returns `ContinueOutcome::EmptyCommit` so the caller can offer Skip Commit.
pub fn continue_operation_with_message(
    root: &Path,
    operation: &ConflictOperation,
    message: Option<&str>,
) -> Result<ContinueOutcome, ConflictError> {
    if !operation.can_continue() {
        return Err(ConflictError::NoOperation("continue"));
    }
    let remaining = unmerged_count(root)?;
    if remaining > 0 {
        return Err(ConflictError::StillUnmerged(remaining));
    }
    let args: &[&str] = match operation {
        ConflictOperation::Merge { .. } => &["merge", "--continue"],
        ConflictOperation::Rebase { .. } => &["rebase", "--continue"],
        ConflictOperation::CherryPick => &["cherry-pick", "--continue"],
        ConflictOperation::Revert => &["revert", "--continue"],
        ConflictOperation::Unmerged => unreachable!("checked above"),
    };
    let output = run_git_with_message(root, args, message)?;
    if output.status.success() {
        return Ok(ContinueOutcome::Done);
    }
    if let Ok(Some(next)) = detect(root) {
        if !next.files.is_empty() {
            return Ok(ContinueOutcome::NextStep(next));
        }
        if operation.can_skip() && is_empty_commit_output(&output) {
            return Ok(ContinueOutcome::EmptyCommit(next));
        }
    }
    Err(failed(args.first().copied().unwrap_or("git"), &output))
}

/// Skips the current commit during a rebase, cherry-pick, or revert (for example when its changes
/// are already present on the base branch).
pub fn skip_operation(
    root: &Path,
    operation: &ConflictOperation,
) -> Result<ContinueOutcome, ConflictError> {
    if !operation.can_skip() {
        return Err(ConflictError::NoOperation("skip"));
    }
    let args: &[&str] = match operation {
        ConflictOperation::Rebase { .. } => &["rebase", "--skip"],
        ConflictOperation::CherryPick => &["cherry-pick", "--skip"],
        ConflictOperation::Revert => &["revert", "--skip"],
        ConflictOperation::Merge { .. } | ConflictOperation::Unmerged => {
            unreachable!("checked above")
        }
    };
    let output = run_git(root, args, false, true)?;
    if output.status.success() {
        return Ok(ContinueOutcome::Done);
    }
    if let Ok(Some(next)) = detect(root) {
        if !next.files.is_empty() {
            return Ok(ContinueOutcome::NextStep(next));
        }
        if is_empty_commit_output(&output) {
            return Ok(ContinueOutcome::EmptyCommit(next));
        }
    }
    Err(failed(args.first().copied().unwrap_or("git"), &output))
}

/// Writes and stages all buffered text resolutions and special-file resolutions for the current commit.
pub fn stage_all(
    root: &Path,
    text_files: &[(String, String)],
    special_files: &[(String, SpecialResolution)],
) -> Result<(), ConflictError> {
    for (path, resolved) in text_files {
        if has_conflict_markers(resolved) {
            return Err(ConflictError::Git {
                doing: "stage".to_string(),
                said: format!("conflict markers remain in {path}"),
            });
        }
    }
    for (path, resolved) in text_files {
        write_and_stage(root, path, resolved)?;
    }
    for (path, resolution) in special_files {
        resolve_special(root, path, *resolution)?;
    }
    Ok(())
}

/// Atomically writes and stages all buffered resolutions for the current commit, then continues the
/// Git operation (optionally using `message` as the commit message).
pub fn stage_and_continue(
    root: &Path,
    operation: &ConflictOperation,
    text_files: &[(String, String)],
    special_files: &[(String, SpecialResolution)],
    message: Option<&str>,
) -> Result<ContinueOutcome, ConflictError> {
    stage_all(root, text_files, special_files)?;
    continue_operation_with_message(root, operation, message)
}

fn is_empty_commit_output(output: &Output) -> bool {
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();
    let combined = format!("{stderr}\n{stdout}");
    combined.contains("previous cherry-pick is now empty")
        || combined.contains("no changes - did you forget to use 'git add'")
        || combined.contains("nothing to commit")
        || combined.contains("git rebase --skip")
}

fn run_git_with_message(
    root: &Path,
    args: &[&str],
    message: Option<&str>,
) -> Result<Output, ConflictError> {
    let Some(msg) = message.map(str::trim).filter(|m| !m.is_empty()) else {
        return run_git(root, args, false, true);
    };
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let msg_path = std::env::temp_dir().join(format!("redpen-commit-msg-{pid}-{seq}.txt"));
    let mut with_nl = msg.to_string();
    with_nl.push('\n');
    fs::write(&msg_path, with_nl).map_err(|error| ConflictError::Disk {
        path: msg_path.clone(),
        error,
    })?;
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("REDPEN_COMMIT_MSG", &msg_path)
        .env("GIT_EDITOR", "sh -c 'cp \"$REDPEN_COMMIT_MSG\" \"$1\"' _");
    let output = cmd.output().map_err(ConflictError::NoGit);
    let _ = fs::remove_file(&msg_path);
    output
}

/// Aborts an in-progress merge, rebase, cherry-pick, or revert.
pub fn abort_operation(root: &Path, operation: &ConflictOperation) -> Result<(), ConflictError> {
    if !operation.can_abort() {
        return Err(ConflictError::NoOperation("abort"));
    }
    let args: &[&str] = match operation {
        ConflictOperation::Merge { .. } => &["merge", "--abort"],
        ConflictOperation::Rebase { .. } => &["rebase", "--abort"],
        ConflictOperation::CherryPick => &["cherry-pick", "--abort"],
        ConflictOperation::Revert => &["revert", "--abort"],
        ConflictOperation::Unmerged => unreachable!("checked above"),
    };
    git_write(root, args)?;
    Ok(())
}

/// Lists all worktrees registered on `clone_root`.
pub fn worktrees(clone_root: &Path) -> Result<Vec<WorktreeInfo>, ConflictError> {
    let raw = git_read(clone_root, &["worktree", "list", "--porcelain"])?;
    let mut list = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut branch: Option<String> = None;
    let mut detached = false;
    let flush = |list: &mut Vec<WorktreeInfo>,
                 path: &mut Option<PathBuf>,
                 branch: &mut Option<String>,
                 detached: &mut bool| {
        if let Some(path) = path.take() {
            let path = fs::canonicalize(&path).unwrap_or(path);
            list.push(WorktreeInfo {
                path,
                branch: branch.take(),
                detached: *detached,
            });
            *detached = false;
        }
    };
    for line in raw.lines() {
        if line.is_empty() {
            flush(&mut list, &mut path, &mut branch, &mut detached);
        } else if let Some(rest) = line.strip_prefix("worktree ") {
            flush(&mut list, &mut path, &mut branch, &mut detached);
            path = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("branch ") {
            branch = Some(rest.strip_prefix("refs/heads/").unwrap_or(rest).to_string());
        } else if line == "detached" {
            detached = true;
        }
    }
    flush(&mut list, &mut path, &mut branch, &mut detached);
    Ok(list)
}

/// Whether `root` has no staged, unstaged, or untracked modifications.
pub fn is_clean(root: &Path) -> Result<bool, ConflictError> {
    let status = git_read(root, &["status", "--porcelain"])?;
    Ok(status.trim().is_empty())
}

/// Picks a sensible destination path for cloning `repo` (`owner/name`) from `host` into one of
/// the user's configured clone `folders`. Respects existing `<folder>/<host>/<owner>/<name>` and
/// `<folder>/<owner>/<name>` layouts when those subdirectories already exist.
pub fn suggested_clone_path(folders: &[PathBuf], host: &str, repo: &str) -> Option<PathBuf> {
    let (owner, name) = repo.split_once('/')?;
    let base = folders
        .iter()
        .find(|dir| dir.is_dir())
        .or_else(|| folders.first())?;
    if !host.is_empty() && base.join(host).is_dir() {
        return Some(base.join(host).join(owner).join(name));
    }
    if base.join(owner).is_dir() {
        return Some(base.join(owner).join(name));
    }
    Some(base.join(name))
}

/// Clones `remote` into `dest`, creating parent directories as needed. Any `Authorization` header
/// is passed transiently via `GIT_CONFIG_*` environment variables and never stored in `.git/config`.
pub fn clone_repo(remote: &Remote, dest: &Path) -> Result<PathBuf, ConflictError> {
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|error| ConflictError::Disk {
            path: parent.to_path_buf(),
            error,
        })?;
    }
    let mut cmd = Command::new("git");
    cmd.args(["clone", "--quiet", &remote.url])
        .arg(dest)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true");
    apply_http_auth(&mut cmd, remote.authorization.as_deref());
    let output = cmd.output().map_err(ConflictError::NoGit)?;
    if !output.status.success() {
        return Err(failed("clone", &output));
    }
    Ok(fs::canonicalize(dest).unwrap_or_else(|_| dest.to_path_buf()))
}

/// Starts conflict resolution for a pull request using a user clone (`clone_root`).
///
/// - If a worktree already has `branch` checked out and is mid-conflict, attaches to it directly.
/// - If a worktree has `branch` checked out cleanly, fetches and runs the merge/rebase there.
/// - If a worktree has `branch` checked out with uncommitted changes, fails with `DirtyWorktree` rather
///   than disturbing unsaved work.
/// - Otherwise creates a managed worktree under `caches/<owner>-<repo>-<number>` on `branch` and starts
///   the merge or rebase against `origin/<base>`.
#[expect(
    clippy::too_many_arguments,
    reason = "pull request resolution takes the clone, cache, repo/PR identity, branches, strategy and transient auth"
)]
pub fn start_pr_resolution(
    clone_root: &Path,
    caches: &Path,
    repo: &str,
    number: u64,
    branch: &str,
    base: &str,
    strategy: ResolveStrategy,
    authorization: Option<&str>,
) -> Result<StartOutcome, ConflictError> {
    let clone_root = fs::canonicalize(clone_root).unwrap_or_else(|_| clone_root.to_path_buf());
    let existing = worktrees(&clone_root)?;
    let http_auth = origin_is_http(&clone_root)
        .then_some(authorization)
        .flatten();

    if let Some(wt) = existing
        .iter()
        .find(|wt| wt.branch.as_deref() == Some(branch))
    {
        if let Some(state) = detect(&wt.path)? {
            return Ok(StartOutcome::Conflicted {
                session: PrResolveSession {
                    clone_root,
                    worktree: wt.path.clone(),
                    managed: false,
                    strategy,
                    branch: branch.to_string(),
                    base: base.to_string(),
                },
                state: Box::new(state),
            });
        }
        if !is_clean(&wt.path)? {
            return Err(ConflictError::DirtyWorktree {
                branch: branch.to_string(),
                path: wt.path.clone(),
            });
        }
        git_remote(&clone_root, &["fetch", "origin", base, branch], http_auth)?;
        let session = PrResolveSession {
            clone_root,
            worktree: wt.path.clone(),
            managed: false,
            strategy,
            branch: branch.to_string(),
            base: base.to_string(),
        };
        return run_strategy(session);
    }

    let safe_repo = safe_folder_name(repo)?;
    let worktree = caches.join(format!("{safe_repo}-{number}"));
    // Clean up any stale managed worktree at this path from an earlier interrupted attempt.
    if worktree.exists() {
        let _ = git_write(
            &clone_root,
            &["worktree", "remove", "--force", &worktree.to_string_lossy()],
        );
        let _ = fs::remove_dir_all(&worktree);
    }
    fs::create_dir_all(caches).map_err(|error| ConflictError::Disk {
        path: caches.to_path_buf(),
        error,
    })?;

    git_remote(&clone_root, &["fetch", "origin", base, branch], http_auth)?;
    let wt_str = worktree.to_string_lossy().into_owned();
    let remote_branch = format!("origin/{branch}");
    // Create or reset the local branch in the managed worktree to match origin/<branch>.
    git_write(
        &clone_root,
        &["worktree", "add", "-B", branch, &wt_str, &remote_branch],
    )?;

    let session = PrResolveSession {
        clone_root,
        worktree: fs::canonicalize(&worktree).unwrap_or(worktree),
        managed: true,
        strategy,
        branch: branch.to_string(),
        base: base.to_string(),
    };
    run_strategy(session)
}

fn run_strategy(session: PrResolveSession) -> Result<StartOutcome, ConflictError> {
    let target = format!("origin/{}", session.base);
    let args: [&str; 4] = match session.strategy {
        ResolveStrategy::Merge => ["-c", "merge.conflictStyle=zdiff3", "merge", &target],
        ResolveStrategy::Rebase => ["-c", "merge.conflictStyle=zdiff3", "rebase", &target],
    };
    let output = run_git(&session.worktree, &args, false, true)?;
    if output.status.success() {
        return Ok(StartOutcome::Clean { session });
    }
    if let Some(state) = detect(&session.worktree)? {
        return Ok(StartOutcome::Conflicted {
            session,
            state: Box::new(state),
        });
    }
    // If git failed without entering a conflict state, remove any managed worktree we just created.
    if session.managed {
        let _ = cleanup_session(&session);
    }
    Err(failed(args[2], &output))
}

/// Summarizes the commit(s) that `push_resolved` will push to `origin/<branch>`, for previewing
/// before the user confirms the push.
pub fn push_preview(session: &PrResolveSession) -> Option<String> {
    let range = format!("origin/{}..HEAD", session.branch);
    let log = git_read(
        &session.worktree,
        &["log", "--stat", "--no-color", "-n", "5", &range],
    )
    .ok()
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
    if log.is_some() {
        return log;
    }
    git_read(&session.worktree, &["show", "--stat", "--no-color", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Pushes the resolved branch in `session` back to `origin`. Uses `--force-with-lease` when rebased.
/// Passes `authorization` transiently when `origin` is HTTP(S), leaving SSH remotes on the user's SSH keys.
pub fn push_resolved(
    session: &PrResolveSession,
    authorization: Option<&str>,
) -> Result<(), ConflictError> {
    let refspec = format!("HEAD:refs/heads/{}", session.branch);
    let http_auth = origin_is_http(&session.worktree)
        .then_some(authorization)
        .flatten();
    match session.strategy {
        ResolveStrategy::Merge => {
            git_remote(&session.worktree, &["push", "origin", &refspec], http_auth)?
        }
        ResolveStrategy::Rebase => git_remote(
            &session.worktree,
            &["push", "--force-with-lease", "origin", &refspec],
            http_auth,
        )?,
    };
    Ok(())
}

/// Removes a managed worktree created by Red Pen. Leaves a user's own worktree untouched.
pub fn cleanup_session(session: &PrResolveSession) -> Result<(), ConflictError> {
    if !session.managed {
        return Ok(());
    }
    let wt_str = session.worktree.to_string_lossy().into_owned();
    let _ = git_write(
        &session.clone_root,
        &["worktree", "remove", "--force", &wt_str],
    );
    if session.worktree.exists() {
        let _ = fs::remove_dir_all(&session.worktree);
    }
    let _ = git_write(&session.clone_root, &["worktree", "prune"]);
    Ok(())
}

fn safe_folder_name(repo: &str) -> Result<String, ConflictError> {
    let clean: String = repo
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if clean.is_empty() || clean.starts_with('.') || clean.contains("..") {
        return Err(ConflictError::InvalidName(repo.to_string()));
    }
    Ok(clean)
}

fn git_read(root: &Path, args: &[&str]) -> Result<String, ConflictError> {
    let output = run_git(root, args, true, false)?;
    if !output.status.success() {
        return Err(failed(args.first().copied().unwrap_or("git"), &output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_write(root: &Path, args: &[&str]) -> Result<String, ConflictError> {
    let output = run_git(root, args, false, false)?;
    if !output.status.success() {
        return Err(failed(args.first().copied().unwrap_or("git"), &output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn origin_is_http(root: &Path) -> bool {
    git_read(root, &["remote", "get-url", "origin"]).is_ok_and(|url| {
        let url = url.trim();
        url.starts_with("https://") || url.starts_with("http://")
    })
}

fn apply_http_auth(cmd: &mut Command, authorization: Option<&str>) {
    if let Some(authorization) = authorization {
        cmd.env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env(
                "GIT_CONFIG_VALUE_0",
                format!("Authorization: {authorization}"),
            )
            .env("GIT_CONFIG_KEY_1", "credential.helper")
            .env("GIT_CONFIG_VALUE_1", "");
    }
}

fn git_remote(
    root: &Path,
    args: &[&str],
    authorization: Option<&str>,
) -> Result<String, ConflictError> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true");
    apply_http_auth(&mut cmd, authorization);
    let output = cmd.output().map_err(ConflictError::NoGit)?;
    if !output.status.success() {
        return Err(failed(args.first().copied().unwrap_or("git"), &output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_git(
    root: &Path,
    args: &[&str],
    readonly: bool,
    non_interactive_editor: bool,
) -> Result<Output, ConflictError> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    if readonly {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    }
    if non_interactive_editor {
        cmd.env("GIT_EDITOR", "true");
    }
    cmd.output().map_err(ConflictError::NoGit)
}

fn failed(doing: &str, output: &Output) -> ConflictError {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    ConflictError::Git {
        doing: doing.to_string(),
        said: if !stderr.is_empty() { stderr } else { stdout },
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::*;

    fn temp_repo(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("redpen-conflicts-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "--quiet", "--initial-branch=main"]);
        root
    }

    fn git(root: &Path, args: &[&str]) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_EDITOR", "true")
            .output()
            .unwrap()
            .status
            .success()
    }

    fn must_git(root: &Path, args: &[&str]) {
        assert!(git(root, args), "git {args:?} failed");
    }

    #[test]
    fn clean_repository_reports_no_conflicts() {
        let root = temp_repo("clean");
        fs::write(root.join("lib.rs"), "fn a() {}\n").unwrap();
        must_git(&root, &["add", "."]);
        must_git(&root, &["commit", "-qm", "init"]);
        assert_eq!(detect(&root).unwrap(), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_conflict_detects_hunks_writes_atomically_stages_and_continues() {
        let root = temp_repo("merge");
        fs::write(root.join("retry.rs"), "fn retry() -> u32 {\n    1\n}\n").unwrap();
        must_git(&root, &["add", "."]);
        must_git(&root, &["commit", "-qm", "start"]);

        must_git(&root, &["switch", "-qc", "feature"]);
        fs::write(root.join("retry.rs"), "fn retry() -> u32 {\n    5\n}\n").unwrap();
        must_git(&root, &["commit", "-qam", "feature retries"]);

        must_git(&root, &["switch", "-q", "main"]);
        fs::write(root.join("retry.rs"), "fn retry() -> u32 {\n    3\n}\n").unwrap();
        must_git(&root, &["commit", "-qam", "main retries"]);

        assert!(!git(&root, &["merge", "feature"]));

        let state = detect(&root).unwrap().expect("merge conflict");
        assert!(matches!(
            state.operation,
            ConflictOperation::Merge {
                incoming: Some(ref b)
            } if b == "feature"
        ));
        assert_eq!(state.branch, "main");
        assert_eq!(state.files.len(), 1);
        assert_eq!(state.files[0].path, "retry.rs");
        assert_eq!(state.files[0].kind, UnmergedKind::Content);
        assert_eq!(state.files[0].hunks.len(), 1);
        let hunk = &state.files[0].hunks[0];
        assert_eq!(hunk.current, "    3\n");
        assert_eq!(hunk.incoming, "    5\n");

        // Cannot continue while unmerged.
        assert!(matches!(
            continue_operation(&root, &state.operation),
            Err(ConflictError::StillUnmerged(1))
        ));

        let resolved = "fn retry() -> u32 {\n    4\n}\n";
        assert!(!has_conflict_markers(resolved));
        write_and_stage(&root, "retry.rs", resolved).unwrap();
        assert_eq!(unmerged_count(&root).unwrap(), 0);

        // Still detects the in-progress merge with 0 unmerged files so Continue stays available.
        let ready = detect(&root).unwrap().expect("ready to continue");
        assert!(ready.files.is_empty());

        assert_eq!(
            continue_operation(&root, &ready.operation).unwrap(),
            ContinueOutcome::Done
        );
        assert_eq!(detect(&root).unwrap(), None);
        assert_eq!(fs::read_to_string(root.join("retry.rs")).unwrap(), resolved);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn multi_commit_rebase_steps_through_each_conflict_and_can_abort() {
        let root = temp_repo("rebase");
        fs::write(root.join("a.txt"), "one\n").unwrap();
        fs::write(root.join("b.txt"), "one\n").unwrap();
        must_git(&root, &["add", "."]);
        must_git(&root, &["commit", "-qm", "base"]);

        must_git(&root, &["switch", "-qc", "work"]);
        fs::write(root.join("a.txt"), "work-a\n").unwrap();
        must_git(&root, &["commit", "-qam", "change a"]);
        fs::write(root.join("b.txt"), "work-b\n").unwrap();
        must_git(&root, &["commit", "-qam", "change b"]);

        must_git(&root, &["switch", "-q", "main"]);
        fs::write(root.join("a.txt"), "main-a\n").unwrap();
        fs::write(root.join("b.txt"), "main-b\n").unwrap();
        must_git(&root, &["commit", "-qam", "main changes"]);

        must_git(&root, &["switch", "-q", "work"]);
        assert!(!git(&root, &["rebase", "main"]));

        let first = detect(&root).unwrap().expect("first rebase conflict");
        assert!(matches!(
            first.operation,
            ConflictOperation::Rebase {
                step: Some((1, 2)),
                ..
            }
        ));
        assert_eq!(first.branch, "work");
        assert_eq!(first.files[0].path, "a.txt");

        write_and_stage(&root, "a.txt", "both-a\n").unwrap();
        let outcome = continue_operation(&root, &first.operation).unwrap();
        let ContinueOutcome::NextStep(second) = outcome else {
            panic!("expected second rebase step conflict, got {outcome:?}");
        };
        assert!(matches!(
            second.operation,
            ConflictOperation::Rebase {
                step: Some((2, 2)),
                ..
            }
        ));
        assert_eq!(second.files[0].path, "b.txt");

        // Abort rolls back cleanly.
        abort_operation(&root, &second.operation).unwrap();
        assert_eq!(detect(&root).unwrap(), None);
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "work-a\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn modify_delete_and_binary_conflicts_are_classified_and_resolved() {
        let root = temp_repo("special");
        fs::write(root.join("note.txt"), "v1\n").unwrap();
        fs::write(root.join("blob.bin"), [0u8, 1, 2, 3]).unwrap();
        must_git(&root, &["add", "."]);
        must_git(&root, &["commit", "-qm", "init"]);

        must_git(&root, &["switch", "-qc", "other"]);
        fs::remove_file(root.join("note.txt")).unwrap();
        fs::write(root.join("blob.bin"), [0u8, 9, 9, 9]).unwrap();
        must_git(&root, &["add", "-A"]);
        must_git(&root, &["commit", "-qm", "other"]);

        must_git(&root, &["switch", "-q", "main"]);
        fs::write(root.join("note.txt"), "v2\n").unwrap();
        fs::write(root.join("blob.bin"), [0u8, 4, 5, 6]).unwrap();
        must_git(&root, &["commit", "-qam", "main"]);

        assert!(!git(&root, &["merge", "other"]));

        let state = detect(&root).unwrap().expect("special conflicts");
        let bin = state.file("blob.bin").unwrap();
        assert_eq!(bin.kind, UnmergedKind::Binary);
        let note = state.file("note.txt").unwrap();
        assert_eq!(
            note.kind,
            UnmergedKind::ModifyDelete {
                kept: ConflictSide::Current
            }
        );

        resolve_special(&root, "blob.bin", SpecialResolution::KeepIncoming).unwrap();
        resolve_special(&root, "note.txt", SpecialResolution::DeleteFile).unwrap();
        assert_eq!(
            continue_operation(&root, &state.operation).unwrap(),
            ContinueOutcome::Done
        );
        assert!(!root.join("note.txt").exists());
        assert_eq!(fs::read(root.join("blob.bin")).unwrap(), [0u8, 9, 9, 9]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn diff3_hunks_and_marker_checks_parse_accurately() {
        let text = "header\n<<<<<<< HEAD\nours\n||||||| base\norig\n=======\ntheirs\n>>>>>>> feat\nfooter\n";
        assert!(has_conflict_markers(text));
        let hunks = parse_hunks(text).unwrap();
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].start_line, 2);
        assert_eq!(hunks[0].end_line, 9);
        assert_eq!(hunks[0].current, "ours\n");
        assert_eq!(hunks[0].base.as_deref(), Some("orig\n"));
        assert_eq!(hunks[0].base_label.as_deref(), Some("base"));
        assert_eq!(hunks[0].incoming, "theirs\n");
        let (before, after) = context_around(text, hunks[0].start_line, hunks[0].end_line, 2);
        assert_eq!(before, "header\n");
        assert_eq!(after, "footer\n");
        // Markdown underline outside conflict is fine.
        assert!(parse_hunks("Heading\n=======\nBody\n").unwrap().is_empty());
        assert!(!has_conflict_markers("Heading\n=======\nBody\n"));
    }

    #[test]
    fn pr_resolution_uses_a_managed_worktree_without_touching_main_clone() {
        let root = temp_repo("pr-remote");
        let bare = root.join("origin.git");
        let clone = root.join("clone");
        let caches = root.join("caches");
        must_git(
            &root,
            &["init", "--quiet", "--bare", bare.to_str().unwrap()],
        );
        must_git(
            &root,
            &[
                "clone",
                "--quiet",
                bare.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        must_git(&clone, &["switch", "-qc", "main"]);
        fs::write(clone.join("app.rs"), "fn v() -> u32 { 1 }\n").unwrap();
        must_git(&clone, &["add", "."]);
        must_git(&clone, &["commit", "-qm", "init"]);
        must_git(&clone, &["push", "-qu", "origin", "main"]);

        must_git(&clone, &["switch", "-qc", "pr-branch"]);
        fs::write(clone.join("app.rs"), "fn v() -> u32 { 2 }\n").unwrap();
        must_git(&clone, &["commit", "-qam", "pr"]);
        must_git(&clone, &["push", "-qu", "origin", "pr-branch"]);

        must_git(&clone, &["switch", "-q", "main"]);
        fs::write(clone.join("app.rs"), "fn v() -> u32 { 3 }\n").unwrap();
        must_git(&clone, &["commit", "-qam", "main"]);
        must_git(&clone, &["push", "-qu", "origin", "main"]);
        // Leave an uncommitted edit in the user's main clone to prove it stays untouched.
        fs::write(clone.join("scratch.txt"), "unsaved\n").unwrap();

        let outcome = start_pr_resolution(
            &clone,
            &caches,
            "acme/app",
            42,
            "pr-branch",
            "main",
            ResolveStrategy::Merge,
            None,
        )
        .unwrap();
        let StartOutcome::Conflicted { session, state } = outcome else {
            panic!("expected conflict");
        };
        assert!(session.managed);
        assert_eq!(state.files.len(), 1);
        assert_eq!(
            fs::read_to_string(clone.join("scratch.txt")).unwrap(),
            "unsaved\n"
        );

        write_and_stage(&session.worktree, "app.rs", "fn v() -> u32 { 23 }\n").unwrap();
        assert_eq!(
            continue_operation(&session.worktree, &state.operation).unwrap(),
            ContinueOutcome::Done
        );
        let preview = push_preview(&session).expect("push preview summarizes the merge commit");
        assert!(
            preview.contains("app.rs"),
            "preview lists resolved files: {preview}"
        );
        push_resolved(&session, None).unwrap();
        cleanup_session(&session).unwrap();
        assert!(!session.worktree.exists());
        assert_eq!(
            fs::read_to_string(clone.join("scratch.txt")).unwrap(),
            "unsaved\n"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn suggested_clone_path_follows_existing_host_or_owner_layout() {
        let root = std::env::temp_dir().join(format!("redpen-clone-path-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        assert_eq!(
            suggested_clone_path(std::slice::from_ref(&src), "github.com", "phin-tech/demo"),
            Some(src.join("demo"))
        );
        fs::create_dir_all(src.join("phin-tech")).unwrap();
        assert_eq!(
            suggested_clone_path(std::slice::from_ref(&src), "github.com", "phin-tech/demo"),
            Some(src.join("phin-tech/demo"))
        );
        fs::create_dir_all(src.join("github.com")).unwrap();
        assert_eq!(
            suggested_clone_path(std::slice::from_ref(&src), "github.com", "phin-tech/demo"),
            Some(src.join("github.com/phin-tech/demo"))
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn clone_repo_clones_cleanly_without_writing_auth_into_git_config() {
        let root = temp_repo("clone-helper");
        let origin = root.join("origin.git");
        let seed = root.join("seed");
        let dest = root.join("dest/demo");
        must_git(
            &root,
            &[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                origin.to_str().unwrap(),
            ],
        );
        must_git(
            &root,
            &[
                "clone",
                "--quiet",
                origin.to_str().unwrap(),
                seed.to_str().unwrap(),
            ],
        );
        must_git(&seed, &["switch", "-qc", "main"]);
        fs::write(seed.join("a.txt"), "hello\n").unwrap();
        must_git(&seed, &["add", "."]);
        must_git(&seed, &["commit", "-qm", "init"]);
        must_git(&seed, &["push", "-qu", "origin", "main"]);

        let cloned = clone_repo(
            &Remote {
                url: format!("file://{}", origin.display()),
                authorization: Some("Basic c2VjcmV0".into()),
            },
            &dest,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(cloned.join("a.txt")).unwrap(), "hello\n");
        let config = fs::read_to_string(cloned.join(".git/config")).unwrap();
        assert!(!config.contains("c2VjcmV0"), "{config}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn multi_commit_rebase_exposes_commit_queue_side_labels_and_original_patch() {
        let root = temp_repo("rebase-queue");
        fs::write(root.join("a.txt"), "one\n").unwrap();
        fs::write(root.join("b.txt"), "one\n").unwrap();
        must_git(&root, &["add", "."]);
        must_git(&root, &["commit", "-qm", "base"]);

        must_git(&root, &["switch", "-qc", "work"]);
        fs::write(root.join("a.txt"), "work-a\n").unwrap();
        must_git(&root, &["commit", "-qam", "change a"]);
        fs::write(root.join("b.txt"), "work-b\n").unwrap();
        must_git(&root, &["commit", "-qam", "change b"]);

        must_git(&root, &["switch", "-q", "main"]);
        fs::write(root.join("a.txt"), "main-a\n").unwrap();
        fs::write(root.join("b.txt"), "main-b\n").unwrap();
        must_git(&root, &["commit", "-qam", "main changes"]);

        must_git(&root, &["switch", "-q", "work"]);
        assert!(!git(&root, &["rebase", "main"]));

        let first = detect(&root).unwrap().expect("first rebase conflict");
        assert_eq!(first.commits.len(), 2, "{:?}", first.commits);
        assert_eq!(first.commits[0].status, CommitStatus::Current);
        assert_eq!(first.commits[0].subject, "change a");
        assert_eq!(first.commits[1].status, CommitStatus::Pending);
        assert_eq!(first.commits[1].subject, "change b");
        let stopped = first.stopped_commit.as_ref().expect("stopped commit");
        assert_eq!(stopped.subject, "change a");
        assert_eq!(first.sides.current_title, "Onto main");
        assert!(first.sides.incoming_title.starts_with("Commit "));
        assert_eq!(first.sides.incoming_detail.as_deref(), Some("change a"));
        // Even without diff3 config, base is reconstructed from stage :1:.
        assert_eq!(first.files[0].hunks[0].base.as_deref(), Some("one\n"));
        let patch = original_commit_patch(&root, &stopped.sha).unwrap();
        assert!(patch.contains("work-a"), "{patch}");

        // Stage and continue with an edited commit message; advances to commit 2.
        let outcome = stage_and_continue(
            &root,
            &first.operation,
            &[("a.txt".to_string(), "both-a\n".to_string())],
            &[],
            Some("reworded change a"),
        )
        .unwrap();
        let ContinueOutcome::NextStep(second) = outcome else {
            panic!("expected second step, got {outcome:?}");
        };
        assert_eq!(second.commits.len(), 2);
        assert_eq!(second.commits[0].status, CommitStatus::Applied);
        assert_eq!(second.commits[1].status, CommitStatus::Current);
        assert_eq!(second.commits[1].subject, "change b");
        let prev_msg = git_read(&root, &["log", "-1", "--format=%s"]).unwrap();
        assert_eq!(prev_msg.trim(), "reworded change a");

        // Resolving commit 2 identically to main produces an empty commit or finishes; skip handles empty cleanly.
        let outcome2 = stage_and_continue(
            &root,
            &second.operation,
            &[("b.txt".to_string(), "main-b\n".to_string())],
            &[],
            None,
        )
        .unwrap();
        match outcome2 {
            ContinueOutcome::Done => {}
            ContinueOutcome::EmptyCommit(empty_state) => {
                assert_eq!(
                    skip_operation(&root, &empty_state.operation).unwrap(),
                    ContinueOutcome::Done
                );
            }
            ContinueOutcome::NextStep(other) => panic!("unexpected next step: {other:?}"),
        }
        assert_eq!(detect(&root).unwrap(), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_conflict_reconstructs_base_and_lists_contributing_commits() {
        let root = temp_repo("merge-base-commits");
        fs::write(root.join("lib.rs"), "let n = 1;\n").unwrap();
        must_git(&root, &["add", "."]);
        must_git(&root, &["commit", "-qm", "init"]);

        must_git(&root, &["switch", "-qc", "feat"]);
        fs::write(root.join("lib.rs"), "let n = 2;\n").unwrap();
        must_git(&root, &["commit", "-qam", "feat bumps n"]);

        must_git(&root, &["switch", "-q", "main"]);
        fs::write(root.join("lib.rs"), "let n = 3;\n").unwrap();
        must_git(&root, &["commit", "-qam", "main bumps n"]);

        assert!(!git(&root, &["merge", "feat"]));
        let state = detect(&root).unwrap().expect("merge conflict");
        assert_eq!(
            state.files[0].hunks[0].base.as_deref(),
            Some("let n = 1;\n")
        );
        let (cur, inc) = merge_file_commits(&root, "lib.rs");
        assert_eq!(cur.len(), 1);
        assert_eq!(cur[0].subject, "main bumps n");
        assert_eq!(inc.len(), 1);
        assert_eq!(inc[0].subject, "feat bumps n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_diff_spans_highlight_only_changed_tokens() {
        let a = "let timeout = base * 2;";
        let b = "let timeout = base * 3 + jitter;";
        let (sa, sb) = inline_diff_spans(a, b);
        let a_changed: Vec<&str> = sa
            .iter()
            .filter(|(_, ch)| *ch)
            .map(|(r, _)| &a[r.clone()])
            .collect();
        let b_changed: Vec<&str> = sb
            .iter()
            .filter(|(_, ch)| *ch)
            .map(|(r, _)| &b[r.clone()])
            .collect();
        assert_eq!(a_changed, vec!["2"]);
        assert_eq!(b_changed, vec!["3 + jitter"]);
    }

    #[test]
    fn a_side_marks_only_the_lines_it_changed_from_the_base() {
        let base = "let size = 4;\nlet timeout = 5;\nfinish();\n";
        let side = "let size = 8;\nlet retries = 3;\nlet timeout = 5;\nfinish();\n";
        let changes = changed_lines(base, side);
        let changed: Vec<bool> = changes.iter().map(|line| line.changed).collect();
        assert_eq!(changed, vec![true, true, false, false]);
    }

    #[test]
    fn a_changed_line_is_paired_with_the_base_line_it_replaced() {
        let base = "let size = 4;\nlet timeout = 5;\n";
        let side = "let size = 8;\nlet retries = 3;\nlet timeout = 5;\n";
        let changes = changed_lines(base, side);
        assert_eq!(changes[0].was, Some(0), "the new size replaced the old one");
        assert_eq!(changes[1].was, None, "retries was added, replacing nothing");
        assert_eq!(
            changes[2].was,
            Some(1),
            "an unchanged line is its base line"
        );
    }

    #[test]
    fn a_new_line_among_rewritten_ones_is_not_paired_with_a_line_unlike_it() {
        let base = "let size = 4;\nlet timeout = Duration::from_secs(5);\n";
        let side = "let size = 8;\nlet retries = 3;\nlet timeout = Duration::from_secs(10);\n";
        let was: Vec<Option<usize>> = changed_lines(base, side)
            .iter()
            .map(|line| line.was)
            .collect();
        assert_eq!(was, vec![Some(0), None, Some(1)]);
    }

    #[test]
    fn every_line_is_changed_when_there_is_nothing_to_compare_against() {
        let changes = changed_lines("", "one\ntwo\n");
        assert!(
            changes
                .iter()
                .all(|line| line.changed && line.was.is_none())
        );
        assert!(changed_lines("one\n", "").is_empty());
    }
}
