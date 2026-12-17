//! Live review bridge and Plan Review store, shared by the native app (`Core`) and the bundled `redpen` CLI / MCP
//! server. Kept as atomic JSON files under `<data>/live/` and `<data>/plans/` so it never conflicts with `data.sqlite`
//! migrations, survives app restarts, and works across processes.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::review::{NoteInk, ReviewVerdict};
use crate::{Core, FfiError};

/// How long a listener heartbeat stays valid without being refreshed.
pub const LISTENER_TTL_SECS: i64 = 10;

/// Current Unix epoch seconds.
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Stable short hex filename for any subject key (local branch key or plan id).
fn key_hash(key: &str) -> String {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Sanitize a plan id so it is always a safe single filename component.
pub fn clean_plan_id(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("plan-{}", now_secs())
    } else {
        trimmed
    }
}

/// Subject key for a plan's listener heartbeat, distinct from `local:` and pull keys.
pub fn plan_listener_key(plan_id: &str) -> String {
    format!("plan:{plan_id}")
}

// MARK: Live Listeners (`Agent listening` heartbeat)

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ListenerFile {
    subject: String,
    agent: String,
    pid: u32,
    started_at: i64,
    expires_at: i64,
}

/// An active agent waiting for feedback (`wait_for_round`, `wait_for_plan_review`, or `redpen poll`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LiveListener {
    pub subject: String,
    pub agent: String,
    pub pid: u32,
    pub started_at: i64,
}

fn listener_path(data_folder: &Path, subject: &str) -> PathBuf {
    data_folder
        .join("live")
        .join("listeners")
        .join(format!("{}.json", key_hash(subject)))
}

/// Records or refreshes an active listener heartbeat for `subject`.
pub fn touch_listener(
    data_folder: &Path,
    subject: &str,
    agent: &str,
    pid: u32,
    started_at: i64,
    ttl_secs: i64,
) {
    let path = listener_path(data_folder, subject);
    let record = ListenerFile {
        subject: subject.to_string(),
        agent: agent.to_string(),
        pid,
        started_at,
        expires_at: now_secs() + ttl_secs.max(2),
    };
    if let Ok(bytes) = serde_json::to_vec(&record) {
        let _ = redpen_core::write_atomically(&path, &bytes);
    }
}

/// Removes the listener heartbeat for `subject` if it belongs to `pid`.
pub fn clear_listener(data_folder: &Path, subject: &str, pid: u32) {
    let path = listener_path(data_folder, subject);
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    if let Ok(record) = serde_json::from_str::<ListenerFile>(&text)
        && record.pid == pid
    {
        let _ = fs::remove_file(&path);
    }
}

/// Returns the active listener on `subject`, if its heartbeat has not expired.
pub fn active_listener(data_folder: &Path, subject: &str) -> Option<LiveListener> {
    let path = listener_path(data_folder, subject);
    let text = fs::read_to_string(&path).ok()?;
    let record: ListenerFile = serde_json::from_str(&text).ok()?;
    if record.expires_at < now_secs() {
        return None;
    }
    Some(LiveListener {
        subject: record.subject,
        agent: record.agent,
        pid: record.pid,
        started_at: record.started_at,
    })
}

/// RAII guard that keeps a listener heartbeat alive and clears it when dropped.
pub struct ListenerGuard {
    data_folder: PathBuf,
    subject: String,
    agent: String,
    pid: u32,
    started_at: i64,
}

impl ListenerGuard {
    pub fn start(data_folder: &Path, subject: &str, agent: &str) -> Self {
        let pid = std::process::id();
        let started_at = now_secs();
        touch_listener(
            data_folder,
            subject,
            agent,
            pid,
            started_at,
            LISTENER_TTL_SECS,
        );
        Self {
            data_folder: data_folder.to_path_buf(),
            subject: subject.to_string(),
            agent: agent.to_string(),
            pid,
            started_at,
        }
    }

    pub fn refresh(&self) {
        touch_listener(
            &self.data_folder,
            &self.subject,
            &self.agent,
            self.pid,
            self.started_at,
            LISTENER_TTL_SECS,
        );
    }
}

impl Drop for ListenerGuard {
    fn drop(&mut self) {
        clear_listener(&self.data_folder, &self.subject, self.pid);
    }
}

// MARK: Plan Review

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Reviewing,
    Approved,
    NeedsChanges,
    Commented,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredInk {
    Wrong,
    Consider,
    Note,
    House,
}

impl From<NoteInk> for StoredInk {
    fn from(ink: NoteInk) -> Self {
        match ink {
            NoteInk::Wrong => Self::Wrong,
            NoteInk::Consider => Self::Consider,
            NoteInk::Note => Self::Note,
            NoteInk::House => Self::House,
        }
    }
}

impl From<StoredInk> for NoteInk {
    fn from(ink: StoredInk) -> Self {
        match ink {
            StoredInk::Wrong => Self::Wrong,
            StoredInk::Consider => Self::Consider,
            StoredInk::Note => Self::Note,
            StoredInk::House => Self::House,
        }
    }
}

impl StoredInk {
    fn key(self) -> &'static str {
        match self {
            Self::Wrong => "wrong",
            Self::Consider => "consider",
            Self::Note => "note",
            Self::House => "house",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredVerdict {
    Approve,
    RequestChanges,
    Comment,
}

impl From<ReviewVerdict> for StoredVerdict {
    fn from(v: ReviewVerdict) -> Self {
        match v {
            ReviewVerdict::Approve => Self::Approve,
            ReviewVerdict::RequestChanges => Self::RequestChanges,
            ReviewVerdict::Comment => Self::Comment,
        }
    }
}

impl From<StoredVerdict> for ReviewVerdict {
    fn from(v: StoredVerdict) -> Self {
        match v {
            StoredVerdict::Approve => Self::Approve,
            StoredVerdict::RequestChanges => Self::RequestChanges,
            StoredVerdict::Comment => Self::Comment,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredPlanNote {
    id: i64,
    #[serde(default)]
    quote: Option<String>,
    #[serde(default)]
    line: Option<u32>,
    ink: StoredInk,
    body: String,
    by: String,
    at: i64,
    #[serde(default)]
    reply_to: Option<i64>,
    #[serde(default)]
    resolved: bool,
    #[serde(default)]
    sent: bool,
    #[serde(default)]
    options: Vec<String>,
    #[serde(default)]
    multi_select: bool,
    #[serde(default)]
    selected_options: Vec<String>,
    /// Optional replacement text for `quote` (`Some("")` means delete the quoted text).
    #[serde(default)]
    suggestion: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPlanRound {
    pub id: i64,
    verdict: StoredVerdict,
    pub summary: String,
    pub text: String,
    pub at: i64,
    #[serde(default)]
    pub taken: Option<i64>,
}

impl StoredPlanRound {
    pub fn verdict(&self) -> ReviewVerdict {
        self.verdict.into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredPlan {
    id: String,
    title: String,
    #[serde(default)]
    file_path: Option<String>,
    #[serde(default)]
    folder: Option<String>,
    markdown: String,
    revision: u32,
    status: PlanStatus,
    created_at: i64,
    updated_at: i64,
    #[serde(default)]
    next_note_id: i64,
    #[serde(default)]
    next_round_id: i64,
    #[serde(default)]
    notes: Vec<StoredPlanNote>,
    #[serde(default)]
    rounds: Vec<StoredPlanRound>,
}

/// Summary row for a plan in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlanSummary {
    pub id: String,
    pub title: String,
    pub file_path: Option<String>,
    pub folder: Option<String>,
    pub revision: u32,
    pub status: PlanStatus,
    pub open_notes: u32,
    pub listening: bool,
    pub updated_at: i64,
}

/// One note or agent question on a plan.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlanNote {
    pub id: i64,
    pub quote: Option<String>,
    pub line: Option<u32>,
    pub ink: NoteInk,
    pub body: String,
    pub by: String,
    pub at: i64,
    pub reply_to: Option<i64>,
    pub resolved: bool,
    pub sent: bool,
    pub options: Vec<String>,
    pub multi_select: bool,
    pub selected_options: Vec<String>,
    pub suggestion: Option<String>,
}

/// A full plan as shown in the Plan Review pane.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlanView {
    pub id: String,
    pub title: String,
    pub file_path: Option<String>,
    pub folder: Option<String>,
    pub markdown: String,
    pub revision: u32,
    pub status: PlanStatus,
    pub updated_at: i64,
    pub notes: Vec<PlanNote>,
    pub listening: Option<LiveListener>,
    pub pending_round: bool,
}

/// Preview of a plan review round before it is sent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlanRoundDraft {
    pub text: String,
    pub note_count: u32,
}

fn plans_dir(data_folder: &Path) -> PathBuf {
    data_folder.join("plans")
}

fn plan_path(data_folder: &Path, id: &str) -> PathBuf {
    plans_dir(data_folder).join(format!("{}.json", clean_plan_id(id)))
}

fn read_stored_plan(data_folder: &Path, id: &str) -> Option<StoredPlan> {
    let text = fs::read_to_string(plan_path(data_folder, id)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_stored_plan(data_folder: &Path, plan: &StoredPlan) -> Result<(), FfiError> {
    let bytes = serde_json::to_vec_pretty(plan)
        .map_err(|e| FfiError::Other(format!("plan couldn't be encoded: {e}")))?;
    redpen_core::write_atomically(&plan_path(data_folder, &plan.id), &bytes)
        .map_err(|e| FfiError::Other(format!("plan couldn't be saved: {e}")))
}

fn to_plan_view(data_folder: &Path, plan: StoredPlan) -> PlanView {
    let listening = active_listener(data_folder, &plan_listener_key(&plan.id));
    let pending_round = plan.rounds.iter().any(|r| r.taken.is_none());
    PlanView {
        id: plan.id,
        title: plan.title,
        file_path: plan.file_path,
        folder: plan.folder,
        markdown: plan.markdown,
        revision: plan.revision,
        status: plan.status,
        updated_at: plan.updated_at,
        notes: plan
            .notes
            .into_iter()
            .map(|n| PlanNote {
                id: n.id,
                quote: n.quote,
                line: n.line,
                ink: n.ink.into(),
                body: n.body,
                by: n.by,
                at: n.at,
                reply_to: n.reply_to,
                resolved: n.resolved,
                sent: n.sent,
                options: n.options,
                multi_select: n.multi_select,
                selected_options: n.selected_options,
                suggestion: n.suggestion,
            })
            .collect(),
        listening,
        pending_round,
    }
}

/// Lists all plans, newest first.
pub fn list_plans(data_folder: &Path) -> Vec<PlanSummary> {
    let Ok(entries) = fs::read_dir(plans_dir(data_folder)) else {
        return vec![];
    };
    let mut out = vec![];
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(plan) = serde_json::from_str::<StoredPlan>(&text) else {
            continue;
        };
        let open_notes = plan
            .notes
            .iter()
            .filter(|n| n.reply_to.is_none() && !n.resolved)
            .count() as u32;
        let listening = active_listener(data_folder, &plan_listener_key(&plan.id)).is_some();
        out.push(PlanSummary {
            id: plan.id,
            title: plan.title,
            file_path: plan.file_path,
            folder: plan.folder,
            revision: plan.revision,
            status: plan.status,
            open_notes,
            listening,
            updated_at: plan.updated_at,
        });
    }
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
    out
}

/// Fast stamp that changes whenever any plan file or listener heartbeat changes.
pub fn plans_stamp(data_folder: &Path) -> i64 {
    let mut hasher = DefaultHasher::new();
    for dir in [
        plans_dir(data_folder),
        data_folder.join("live").join("listeners"),
    ] {
        if let Ok(entries) = fs::read_dir(dir) {
            let mut items: Vec<(String, u64, u128)> = entries
                .flatten()
                .filter_map(|e| {
                    let meta = e.metadata().ok()?;
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_nanos());
                    Some((
                        e.file_name().to_string_lossy().into_owned(),
                        meta.len(),
                        mtime,
                    ))
                })
                .collect();
            items.sort();
            items.hash(&mut hasher);
        }
    }
    // Include active listener count so an expired heartbeat flips the stamp even before its file is removed.
    let active_count = fs::read_dir(data_folder.join("live").join("listeners"))
        .ok()
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| fs::read_to_string(e.path()).ok())
                .filter_map(|t| serde_json::from_str::<ListenerFile>(&t).ok())
                .filter(|r| r.expires_at >= now_secs())
                .count()
        })
        .unwrap_or(0);
    active_count.hash(&mut hasher);
    hasher.finish() as i64
}

/// Creates a new plan or updates an existing one (bumping its revision and setting status back to Reviewing).
pub fn upsert_plan(
    data_folder: &Path,
    id: Option<&str>,
    title: &str,
    markdown: &str,
    file_path: Option<&str>,
    folder: Option<&str>,
) -> Result<PlanView, FfiError> {
    let now = now_secs();
    let title = title.trim();
    let title = if title.is_empty() {
        file_path
            .and_then(|p| Path::new(p).file_name().and_then(|n| n.to_str()))
            .unwrap_or("Untitled Plan")
    } else {
        title
    };
    let resolved_id = match id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(given) => clean_plan_id(given),
        None => {
            // Reuse an existing plan backed by the same file path if one exists.
            if let Some(fp) = file_path {
                list_plans(data_folder)
                    .into_iter()
                    .find(|p| p.file_path.as_deref() == Some(fp))
                    .map(|p| p.id)
                    .unwrap_or_else(|| clean_plan_id(&format!("{title}-{now}")))
            } else {
                clean_plan_id(&format!("{title}-{now}"))
            }
        }
    };
    let mut plan = match read_stored_plan(data_folder, &resolved_id) {
        Some(mut existing) => {
            existing.title = title.to_string();
            existing.markdown = markdown.to_string();
            if let Some(fp) = file_path {
                existing.file_path = Some(fp.to_string());
            }
            if let Some(f) = folder {
                existing.folder = Some(f.to_string());
            }
            existing.revision += 1;
            existing.status = PlanStatus::Reviewing;
            existing.updated_at = now;
            existing
        }
        None => StoredPlan {
            id: resolved_id,
            title: title.to_string(),
            file_path: file_path.map(str::to_string),
            folder: folder.map(str::to_string),
            markdown: markdown.to_string(),
            revision: 1,
            status: PlanStatus::Reviewing,
            created_at: now,
            updated_at: now,
            next_note_id: 1,
            next_round_id: 1,
            notes: vec![],
            rounds: vec![],
        },
    };
    if plan.next_note_id == 0 {
        plan.next_note_id = 1;
    }
    if plan.next_round_id == 0 {
        plan.next_round_id = 1;
    }
    write_stored_plan(data_folder, &plan)?;
    Ok(to_plan_view(data_folder, plan))
}

/// Loads one plan by id.
pub fn load_plan(data_folder: &Path, id: &str) -> Option<PlanView> {
    read_stored_plan(data_folder, id).map(|p| to_plan_view(data_folder, p))
}

/// Deletes a plan file.
pub fn delete_plan(data_folder: &Path, id: &str) -> Result<(), FfiError> {
    let path = plan_path(data_folder, id);
    if path.exists() {
        fs::remove_file(&path)
            .map_err(|e| FfiError::Other(format!("plan couldn't be removed: {e}")))?;
    }
    Ok(())
}

/// Adds a note, reply, suggestion, or agent multiple-choice question to a plan.
#[allow(clippy::too_many_arguments)]
pub fn add_plan_note(
    data_folder: &Path,
    plan_id: &str,
    quote: Option<String>,
    line: Option<u32>,
    ink: NoteInk,
    body: String,
    by: String,
    reply_to: Option<i64>,
    options: Vec<String>,
    multi_select: bool,
    suggestion: Option<String>,
) -> Result<i64, FfiError> {
    let body = body.trim().to_string();
    if body.is_empty() && suggestion.is_none() {
        return Err(FfiError::Other(
            "A note needs words or a suggested change.".into(),
        ));
    }
    let mut plan = read_stored_plan(data_folder, plan_id)
        .ok_or_else(|| FfiError::Other(format!("There's no plan called {plan_id}.")))?;
    if let Some(parent) = reply_to
        && !plan.notes.iter().any(|n| n.id == parent)
    {
        return Err(FfiError::Other(format!(
            "There's no note #{parent} on this plan."
        )));
    }
    let id = plan.next_note_id.max(1);
    plan.next_note_id = id + 1;
    plan.updated_at = now_secs();
    plan.notes.push(StoredPlanNote {
        id,
        quote: quote.filter(|q| !q.trim().is_empty()),
        line,
        ink: ink.into(),
        body,
        by: if by.trim().is_empty() {
            "you".into()
        } else {
            by
        },
        at: now_secs(),
        reply_to,
        resolved: false,
        sent: false,
        options,
        multi_select,
        selected_options: vec![],
        suggestion,
    });
    write_stored_plan(data_folder, &plan)?;
    Ok(id)
}

/// Records the user's selected multiple-choice answers on an agent's plan question.
pub fn answer_plan_options(
    data_folder: &Path,
    plan_id: &str,
    note_id: i64,
    selected_options: Vec<String>,
) -> Result<(), FfiError> {
    let mut plan = read_stored_plan(data_folder, plan_id)
        .ok_or_else(|| FfiError::Other(format!("There's no plan called {plan_id}.")))?;
    let note = plan
        .notes
        .iter_mut()
        .find(|n| n.id == note_id)
        .ok_or_else(|| FfiError::Other(format!("There's no note #{note_id}.")))?;
    note.selected_options = selected_options;
    note.sent = false;
    plan.updated_at = now_secs();
    write_stored_plan(data_folder, &plan)
}

/// Marks a plan note resolved or open again.
pub fn resolve_plan_note(
    data_folder: &Path,
    plan_id: &str,
    note_id: i64,
    resolved: bool,
) -> Result<(), FfiError> {
    let mut plan = read_stored_plan(data_folder, plan_id)
        .ok_or_else(|| FfiError::Other(format!("There's no plan called {plan_id}.")))?;
    let note = plan
        .notes
        .iter_mut()
        .find(|n| n.id == note_id)
        .ok_or_else(|| FfiError::Other(format!("There's no note #{note_id}.")))?;
    note.resolved = resolved;
    plan.updated_at = now_secs();
    write_stored_plan(data_folder, &plan)
}

/// Deletes a plan note and any replies under it.
pub fn delete_plan_note(data_folder: &Path, plan_id: &str, note_id: i64) -> Result<(), FfiError> {
    let mut plan = read_stored_plan(data_folder, plan_id)
        .ok_or_else(|| FfiError::Other(format!("There's no plan called {plan_id}.")))?;
    plan.notes
        .retain(|n| n.id != note_id && n.reply_to != Some(note_id));
    plan.updated_at = now_secs();
    write_stored_plan(data_folder, &plan)
}

/// Builds the formatted text of a Plan Review round and the note ids included in it.
fn format_plan_round(
    plan: &StoredPlan,
    summary: &str,
    verdict: ReviewVerdict,
) -> Result<(String, Vec<i64>), FfiError> {
    let mut included = vec![];
    for note in &plan.notes {
        if note.resolved || note.sent {
            continue;
        }
        // Include open user notes, replies from the user, or agent questions the user answered via options.
        let is_user = note.by == "you";
        let answered_options = !note.selected_options.is_empty();
        if is_user || answered_options {
            included.push(note.id);
        }
    }
    if summary.trim().is_empty() && included.is_empty() && verdict != ReviewVerdict::Approve {
        return Err(FfiError::Other(
            "Write a summary or add a note to the plan first.".into(),
        ));
    }
    let said = match verdict {
        ReviewVerdict::Approve => "approved",
        ReviewVerdict::RequestChanges => "needs changes",
        ReviewVerdict::Comment => "has comments",
    };
    let mut text = format!(
        "Plan review of \"{}\" (rev {}): {said}.\n",
        plan.title, plan.revision
    );
    if !summary.trim().is_empty() {
        text.push_str(&format!("\n{}\n", summary.trim()));
    }
    for id in &included {
        let Some(note) = plan.notes.iter().find(|n| n.id == *id) else {
            continue;
        };
        let place = match (note.line, &note.quote) {
            (Some(line), _) => format!("line {line}"),
            (None, Some(_)) => "section".to_string(),
            (None, None) => "general".to_string(),
        };
        if let Some(parent) = note.reply_to {
            text.push_str(&format!("\n#{} reply to #{parent}\n", note.id));
        } else {
            text.push_str(&format!("\n#{} {} · {place}\n", note.id, note.ink.key()));
        }
        if let Some(quote) = &note.quote {
            for qline in quote.lines().take(4) {
                text.push_str(&format!("> {qline}\n"));
            }
        }
        if !note.body.trim().is_empty() {
            text.push_str(&format!("{}\n", note.body.trim()));
        }
        if let Some(suggestion) = &note.suggestion {
            if suggestion.is_empty() {
                text.push_str("Delete the quoted text.\n");
            } else {
                text.push_str(&format!(
                    "Replace with:\n```\n{}\n```\n",
                    suggestion.trim_end()
                ));
            }
        }
        if !note.selected_options.is_empty() {
            text.push_str(&format!("Selected: {}\n", note.selected_options.join(", ")));
        }
    }
    Ok((text, included))
}

/// Preview of a plan review round before sending.
pub fn plan_round_draft(
    data_folder: &Path,
    plan_id: &str,
    summary: &str,
    verdict: ReviewVerdict,
) -> Result<PlanRoundDraft, FfiError> {
    let plan = read_stored_plan(data_folder, plan_id)
        .ok_or_else(|| FfiError::Other(format!("There's no plan called {plan_id}.")))?;
    let (text, ids) = format_plan_round(&plan, summary, verdict)?;
    Ok(PlanRoundDraft {
        text,
        note_count: ids.len() as u32,
    })
}

/// Sends a plan review round: stores it for `wait_for_plan_review` / `redpen plan --wait` and marks notes sent.
pub fn send_plan_round(
    data_folder: &Path,
    plan_id: &str,
    summary: &str,
    verdict: ReviewVerdict,
) -> Result<i64, FfiError> {
    let mut plan = read_stored_plan(data_folder, plan_id)
        .ok_or_else(|| FfiError::Other(format!("There's no plan called {plan_id}.")))?;
    let (text, ids) = format_plan_round(&plan, summary, verdict)?;
    let round_id = plan.next_round_id.max(1);
    plan.next_round_id = round_id + 1;
    let now = now_secs();
    plan.rounds.push(StoredPlanRound {
        id: round_id,
        verdict: verdict.into(),
        summary: summary.trim().to_string(),
        text,
        at: now,
        taken: None,
    });
    for note in &mut plan.notes {
        if ids.contains(&note.id) {
            note.sent = true;
        }
    }
    plan.status = match verdict {
        ReviewVerdict::Approve => PlanStatus::Approved,
        ReviewVerdict::RequestChanges => PlanStatus::NeedsChanges,
        ReviewVerdict::Comment => PlanStatus::Commented,
    };
    plan.updated_at = now;
    write_stored_plan(data_folder, &plan)?;
    Ok(round_id)
}

/// Consumes the oldest untaken round on `plan_id`, returning it once.
pub fn take_plan_round(
    data_folder: &Path,
    plan_id: &str,
) -> Result<Option<StoredPlanRound>, FfiError> {
    let mut plan = match read_stored_plan(data_folder, plan_id) {
        Some(p) => p,
        None => return Ok(None),
    };
    let Some(round) = plan.rounds.iter_mut().find(|r| r.taken.is_none()) else {
        return Ok(None);
    };
    round.taken = Some(now_secs());
    let out = round.clone();
    write_stored_plan(data_folder, &plan)?;
    Ok(Some(out))
}

/// Human-readable listing of notes on a plan, for MCP/CLI agents.
pub fn format_plan_notes(data_folder: &Path, plan_id: &str) -> Result<String, String> {
    let plan = read_stored_plan(data_folder, plan_id)
        .ok_or_else(|| format!("There's no plan called {plan_id}."))?;
    if plan.notes.is_empty() {
        return Ok(format!(
            "No notes on \"{}\" (rev {}) yet.",
            plan.title, plan.revision
        ));
    }
    let mut out = format!(
        "# {} (id: {}, rev {}, status: {:?})\n\n",
        plan.title, plan.id, plan.revision, plan.status
    );
    for note in plan.notes.iter().filter(|n| n.reply_to.is_none()) {
        let place = match note.line {
            Some(line) => format!("line {line}"),
            None => "general".into(),
        };
        let state = if note.resolved { " · resolved" } else { "" };
        out.push_str(&format!(
            "#{} {} · {place} · by {}{state}\n",
            note.id,
            note.ink.key(),
            note.by
        ));
        if let Some(quote) = &note.quote {
            for line in quote.lines().take(3) {
                out.push_str(&format!("  > {line}\n"));
            }
        }
        for line in note.body.lines() {
            out.push_str(&format!("  {line}\n"));
        }
        if let Some(suggestion) = &note.suggestion {
            if suggestion.is_empty() {
                out.push_str("  suggests deleting the quoted text\n");
            } else {
                out.push_str("  suggests replacing with:\n");
                for sline in suggestion.lines() {
                    out.push_str(&format!("  | {sline}\n"));
                }
            }
        }
        if !note.options.is_empty() {
            out.push_str(&format!("  options: {}\n", note.options.join(" | ")));
        }
        if !note.selected_options.is_empty() {
            out.push_str(&format!(
                "  selected: {}\n",
                note.selected_options.join(", ")
            ));
        }
        for reply in plan.notes.iter().filter(|r| r.reply_to == Some(note.id)) {
            out.push_str(&format!(
                "  ↳ #{} {}: {}\n",
                reply.id,
                reply.by,
                reply.body.replace('\n', " ")
            ));
        }
        out.push('\n');
    }
    Ok(out.trim_end().to_string())
}

// MARK: Core UniFFI exports

#[uniffi::export]
impl Core {
    /// Changes whenever a note, tour, tour thread, or conflict proposal changes in SQLite.
    pub fn notes_changed(&self) -> Result<i64, FfiError> {
        Ok(self.database().notes_changed()?)
    }

    /// Returns the active agent listener waiting on `subject` (a Local Changes key or `plan:<id>`), if any.
    pub fn live_listener(&self, subject: String) -> Option<LiveListener> {
        active_listener(&self.folder, &subject)
    }

    /// Lists all plans in this data folder, newest first.
    pub fn list_plans(&self) -> Vec<PlanSummary> {
        list_plans(&self.folder)
    }

    /// Stamp that changes whenever any plan or listener heartbeat updates.
    pub fn plans_stamp(&self) -> i64 {
        plans_stamp(&self.folder)
    }

    /// Loads one plan by id.
    pub fn load_plan(&self, id: String) -> Option<PlanView> {
        load_plan(&self.folder, &id)
    }

    /// Opens a Markdown file from disk as a Plan Review session (reusing an existing plan for that path if present).
    pub fn open_plan_file(&self, path: String) -> Result<PlanView, FfiError> {
        let p = Path::new(&path);
        let markdown = fs::read_to_string(p)
            .map_err(|e| FfiError::Other(format!("couldn't read {}: {e}", p.display())))?;
        let title = markdown
            .lines()
            .find_map(|line| line.strip_prefix("# ").map(str::trim))
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Plan")
                    .to_string()
            });
        let folder = p.parent().map(|parent| parent.display().to_string());
        upsert_plan(
            &self.folder,
            None,
            &title,
            &markdown,
            Some(&path),
            folder.as_deref(),
        )
    }

    /// Creates or updates a plan directly (used by tests/drives and inline plans).
    pub fn save_plan(
        &self,
        id: Option<String>,
        title: String,
        markdown: String,
        file_path: Option<String>,
        folder: Option<String>,
    ) -> Result<PlanView, FfiError> {
        upsert_plan(
            &self.folder,
            id.as_deref(),
            &title,
            &markdown,
            file_path.as_deref(),
            folder.as_deref(),
        )
    }

    /// Reloads a file-backed plan from disk if it has a `file_path`.
    pub fn reload_plan_from_disk(&self, id: String) -> Result<PlanView, FfiError> {
        let existing = read_stored_plan(&self.folder, &id)
            .ok_or_else(|| FfiError::Other(format!("There's no plan called {id}.")))?;
        let Some(fp) = existing.file_path.clone() else {
            return Ok(to_plan_view(&self.folder, existing));
        };
        let markdown = fs::read_to_string(&fp)
            .map_err(|e| FfiError::Other(format!("couldn't read {fp}: {e}")))?;
        upsert_plan(
            &self.folder,
            Some(&existing.id),
            &existing.title,
            &markdown,
            Some(&fp),
            existing.folder.as_deref(),
        )
    }

    /// Removes a plan from the sidebar.
    pub fn delete_plan(&self, id: String) -> Result<(), FfiError> {
        delete_plan(&self.folder, &id)
    }

    /// Adds a user note, reply, or text replacement/deletion suggestion to a plan.
    #[allow(clippy::too_many_arguments)]
    pub fn add_plan_note(
        &self,
        plan_id: String,
        quote: Option<String>,
        line: Option<u32>,
        ink: NoteInk,
        body: String,
        reply_to: Option<i64>,
        suggestion: Option<String>,
    ) -> Result<i64, FfiError> {
        add_plan_note(
            &self.folder,
            &plan_id,
            quote,
            line,
            ink,
            body,
            "you".into(),
            reply_to,
            vec![],
            false,
            suggestion,
        )
    }

    /// Records selected options on an agent question in a plan.
    pub fn answer_plan_options(
        &self,
        plan_id: String,
        note_id: i64,
        selected_options: Vec<String>,
    ) -> Result<(), FfiError> {
        answer_plan_options(&self.folder, &plan_id, note_id, selected_options)
    }

    /// Resolves or reopens a note on a plan.
    pub fn resolve_plan_note(
        &self,
        plan_id: String,
        note_id: i64,
        resolved: bool,
    ) -> Result<(), FfiError> {
        resolve_plan_note(&self.folder, &plan_id, note_id, resolved)
    }

    /// Deletes a note (and its replies) on a plan.
    pub fn delete_plan_note(&self, plan_id: String, note_id: i64) -> Result<(), FfiError> {
        delete_plan_note(&self.folder, &plan_id, note_id)
    }

    /// Previews what a Plan Review round will send to the agent.
    pub fn plan_round_draft(
        &self,
        plan_id: String,
        summary: String,
        verdict: ReviewVerdict,
    ) -> Result<PlanRoundDraft, FfiError> {
        plan_round_draft(&self.folder, &plan_id, &summary, verdict)
    }

    /// Sends a Plan Review round to any listening agent.
    pub fn send_plan_round(
        &self,
        plan_id: String,
        summary: String,
        verdict: ReviewVerdict,
    ) -> Result<i64, FfiError> {
        send_plan_round(&self.folder, &plan_id, &summary, verdict)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::scratch_core;

    #[test]
    fn listener_guard_registers_active_listener_and_clears_on_drop() {
        let core = scratch_core("live-listener", "");
        let subject = "local:/tmp/repo#main";
        assert!(core.live_listener(subject.into()).is_none());
        {
            let guard = ListenerGuard::start(&core.folder, subject, "claude");
            let active = core.live_listener(subject.into()).expect("active");
            assert_eq!(active.agent, "claude");
            assert_eq!(active.subject, subject);
            guard.refresh();
        }
        assert!(core.live_listener(subject.into()).is_none());
    }

    #[test]
    fn plan_review_lifecycle_handles_notes_options_and_single_delivery_rounds() {
        let core = scratch_core("live-plans", "");
        let plan = core
            .save_plan(
                Some("auth-redesign".into()),
                "Auth Redesign".into(),
                "# Auth Redesign\n\nMove sessions to cookies.\n".into(),
                None,
                None,
            )
            .unwrap();
        assert_eq!(plan.id, "auth-redesign");
        assert_eq!(plan.revision, 1);
        assert_eq!(plan.status, PlanStatus::Reviewing);

        // Agent pins a multiple-choice question.
        let q = add_plan_note(
            &core.folder,
            &plan.id,
            Some("Move sessions to cookies.".into()),
            Some(3),
            NoteInk::Note,
            "Which cookie SameSite policy?".into(),
            "claude".into(),
            None,
            vec!["Lax".into(), "Strict".into()],
            false,
            None,
        )
        .unwrap();
        core.answer_plan_options(plan.id.clone(), q, vec!["Lax".into()])
            .unwrap();

        // User adds a Wrong note with a suggested replacement.
        let n = core
            .add_plan_note(
                plan.id.clone(),
                Some("Move sessions to cookies.".into()),
                Some(3),
                NoteInk::Wrong,
                "Set HttpOnly and Secure too.".into(),
                None,
                Some("Move sessions to Secure, HttpOnly cookies.".into()),
            )
            .unwrap();
        assert_eq!(n, 2);

        let draft = core
            .plan_round_draft(
                plan.id.clone(),
                "Looks close.".into(),
                ReviewVerdict::RequestChanges,
            )
            .unwrap();
        assert_eq!(draft.note_count, 2);
        assert!(draft.text.contains("Selected: Lax"));
        assert!(draft.text.contains("Set HttpOnly and Secure too."));

        let round_id = core
            .send_plan_round(
                plan.id.clone(),
                "Looks close.".into(),
                ReviewVerdict::RequestChanges,
            )
            .unwrap();
        assert_eq!(round_id, 1);

        let loaded = core.load_plan(plan.id.clone()).unwrap();
        assert_eq!(loaded.status, PlanStatus::NeedsChanges);
        assert!(loaded.pending_round);

        // Agent consumes the round once.
        let taken = take_plan_round(&core.folder, &plan.id).unwrap().unwrap();
        assert_eq!(taken.id, 1);
        assert_eq!(taken.verdict(), ReviewVerdict::RequestChanges);
        assert!(take_plan_round(&core.folder, &plan.id).unwrap().is_none());

        // Approving needs no words or notes.
        core.send_plan_round(plan.id.clone(), String::new(), ReviewVerdict::Approve)
            .unwrap();
        let approved = take_plan_round(&core.folder, &plan.id).unwrap().unwrap();
        assert_eq!(approved.verdict(), ReviewVerdict::Approve);
        assert_eq!(
            core.load_plan(plan.id).unwrap().status,
            PlanStatus::Approved
        );
    }

    #[test]
    fn opening_a_plan_file_reads_heading_and_reuses_plan_id() {
        let core = scratch_core("live-plan-file", "");
        let md_path = core.folder.join("PLAN.md");
        fs::write(&md_path, "# Migration Plan\n\nStep 1: migrate.\n").unwrap();
        let first = core.open_plan_file(md_path.display().to_string()).unwrap();
        assert_eq!(first.title, "Migration Plan");
        assert_eq!(first.revision, 1);

        fs::write(
            &md_path,
            "# Migration Plan\n\nStep 1: migrate.\nStep 2: verify.\n",
        )
        .unwrap();
        let second = core.reload_plan_from_disk(first.id.clone()).unwrap();
        assert_eq!(second.id, first.id);
        assert_eq!(second.revision, 2);
        assert!(second.markdown.contains("Step 2"));
    }
}
