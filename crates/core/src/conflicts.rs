//! Resolving Git merge, rebase, cherry-pick and revert conflicts in a clone or managed worktree.
//!
//! Everything here runs the `git` program as the clone's owner would (matching ADR 0002), using
//! `GIT_OPTIONAL_LOCKS=0` for read-only probes so polling never collides with an agent or terminal
//! committing in the same clone.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use jiff::Timestamp;

use crate::copies::Remote;
use crate::diffs::fingerprint;
use crate::write_atomically;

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

/// What happened after running `continue_operation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinueOutcome {
    /// The merge, rebase, cherry-pick or revert completed.
    Done,
    /// A multi-commit operation advanced to another commit that also has conflicts.
    NextStep(ConflictState),
}

/// How to bring a conflicting pull request up to date with its base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveStrategy {
    Merge,
    Rebase,
}

/// How an Agent proposes to resolve a conflict hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalChoice {
    Current,
    Incoming,
    Both,
    Custom,
}

impl ProposalChoice {
    pub fn key(self) -> &'static str {
        match self {
            ProposalChoice::Current => "current",
            ProposalChoice::Incoming => "incoming",
            ProposalChoice::Both => "both",
            ProposalChoice::Custom => "custom",
        }
    }

    pub fn from_key(key: &str) -> Option<ProposalChoice> {
        match key {
            "current" => Some(ProposalChoice::Current),
            "incoming" => Some(ProposalChoice::Incoming),
            "both" => Some(ProposalChoice::Both),
            "custom" => Some(ProposalChoice::Custom),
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
        state: ConflictState,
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

    let operation = detect_operation(&git_dir);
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
        files.push(classify_file(&root, &xy, rel)?);
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));

    Ok(Some(ConflictState {
        root,
        branch,
        operation,
        files,
    }))
}

fn detect_operation(git_dir: &Path) -> Option<ConflictOperation> {
    if git_dir.join("rebase-merge").is_dir() {
        let dir = git_dir.join("rebase-merge");
        let step = read_usize(&dir.join("msgnum")).zip(read_usize(&dir.join("end")));
        let onto = read_trimmed(&dir.join("onto")).map(|s| short(&s).to_string());
        return Some(ConflictOperation::Rebase { onto, step });
    }
    if git_dir.join("rebase-apply").is_dir() {
        let dir = git_dir.join("rebase-apply");
        let step = read_usize(&dir.join("next")).zip(read_usize(&dir.join("last")));
        let onto = read_trimmed(&dir.join("onto")).map(|s| short(&s).to_string());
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
    let output = run_git(root, args, false, true)?;
    if output.status.success() {
        return Ok(ContinueOutcome::Done);
    }
    // A multi-commit rebase (or cherry-pick sequence) can immediately pause on the next commit's conflicts.
    if let Ok(Some(next)) = detect(root)
        && !next.files.is_empty()
    {
        return Ok(ContinueOutcome::NextStep(next));
    }
    Err(failed(args.first().copied().unwrap_or("git"), &output))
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
                state,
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
    let args: [&str; 2] = match session.strategy {
        ResolveStrategy::Merge => ["merge", &target],
        ResolveStrategy::Rebase => ["rebase", &target],
    };
    let output = run_git(&session.worktree, &args, false, true)?;
    if output.status.success() {
        return Ok(StartOutcome::Clean { session });
    }
    if let Some(state) = detect(&session.worktree)? {
        return Ok(StartOutcome::Conflicted { session, state });
    }
    // If git failed without entering a conflict state, remove any managed worktree we just created.
    if session.managed {
        let _ = cleanup_session(&session);
    }
    Err(failed(args[0], &output))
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
}
