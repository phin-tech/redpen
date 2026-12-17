//! What the SwiftUI app asks of Red Pen's core. It's the seam the app is built across, so it speaks in what a view
//! shows, flat records and a few calls, and the core's own types stay on this side of it.
//!
//! [`Core`] is the one object: it owns the database it was opened on, so a caller decides which copy is touched, and
//! each area's calls are an `impl Core` in a module of its own. Every call blocks, reading a database, running git or
//! asking a Forge; Swift makes them off the main thread.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use redpen_core::database::Database;

mod accounts;
mod actions;
mod agent;
mod agent_settings;
mod cli;
mod conflicts;
mod conversation;
mod diff;
mod examples;
mod following;
mod forge;
mod holds;
mod hooks;
mod hotkey;
mod house_files;
mod links;
mod lists;
pub mod live;
mod local;
mod logs;
mod marks;
mod note_style;
mod notes;
mod open_with;
pub mod pane;
mod picks;
mod prompts;
mod queue;
mod review;
mod rounds;
mod settings;
mod specialists;
mod stacks;
mod threads;
mod tour;
mod tour_thread;
mod triggers;
mod validate;
mod whole;

pub use accounts::{AccountRow, ForgeKind};
pub use actions::{ForgeAction, MergeWay};
pub use agent::{AgentEvent, AgentLine, AgentListener, AgentSession};
pub use agent_settings::{
    AgentSetup, ChosenModel, FoundApp, McpServerRow, OfferedChoice, OfferedKind, OfferedSetting,
    SpecialistRow, SpecialistsPlan,
};
pub use cli::{CliState, Installed, cli_state, install_command, install_herdr_mod, install_skill};
pub use conflicts::{
    ConflictFileKind, ConflictFileView, ConflictHunkView, ConflictKind, ConflictProposalView,
    ConflictsStep, ConflictsView, FilePick, FileResolution, HunkChoice, HunkPick, ProposalPick,
};
pub use conversation::{Said, SaidKind};
pub use diff::{DiffFile, DiffLine, LineKind, Span, SpanKind, ignore_whitespace, parse_patch};
pub use following::FollowRow;
pub use forge::{CheckRow, Progress, Refreshed};
pub use holds::Snooze;
pub use hotkey::{Hotkey, hotkey_from, read_hotkey};
pub use house_files::{HouseFile, HouseNoteFile, house_files_local, place_house_files};
pub use links::{RedPenLink, link_scheme};
pub use lists::{
    ExcludeSpan, FilterSuggestion, FilterToken, ReadFilter, SavedSearchRow, read_filter, read_when,
};
pub use live::{LiveListener, PlanNote, PlanRoundDraft, PlanStatus, PlanSummary, PlanView};
pub use local::LocalChanges;
pub use logs::{LogLevel, LogSink, install_crash_reports, set_log_sink, unseen_crash_report};
pub use marks::read_mark;
pub use note_style::{NoteSizeChoice, NoteStyle};
pub use notes::DiffNote;
pub use open_with::{OpenWithRow, open_with_examples};
pub use picks::{PullState, names_pull};
pub use prompts::{AgentPrompt, PromptScope};
pub use queue::{CheckState, PullLabel, PullMark, PullRow, PullStack, QueueSection, SectionKind};
pub use review::{ForgeComment, NoteInk, RemovedNote, ReviewComment, ReviewDraft, ReviewVerdict};
pub use rounds::RoundDraft;
pub use settings::{AgentChoice, AgentOption, ExcludedRepo, SettingsRecord};
pub use specialists::{SpecialistsListener, SpecialistsRun};
pub use threads::AnswerDraft;
pub use tour::{NodeChange, TourDiagram, TourEdge, TourNode, TourStop, TourView};
pub use tour_thread::TourSaid;
pub use triggers::{TriggerAction, TriggerMatch, TriggerRule};
pub use validate::{CommentSaid, ValidateWhat, Validated, stop_validators};
pub use whole::widen_local;

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum FfiError {
    #[error(transparent)]
    Database(#[from] redpen_core::database::DatabaseError),
    #[error(transparent)]
    Local(#[from] redpen_core::local::LocalError),
    #[error("{0}")]
    Other(String),
}

/// Red Pen's engine, over one folder of data, laid out as `~/.config/redpen` is: `data.sqlite`, `settings.toml`
/// and `conversations/`.
#[derive(uniffi::Object)]
pub struct Core {
    // A connection can move between threads but not be shared, and Swift calls from whichever thread it's on.
    database: Mutex<Database>,
    folder: PathBuf,
    hooks: hooks::Hooks,
    triggers: triggers::Triggers,
    /// Whether it's over the made-up pull requests (`examples.rs`), which never reach a Forge.
    made_up: bool,
}

#[uniffi::export]
impl Core {
    /// Opens the data in `folder`, bringing its database up to date, which is why the app is given a copy.
    #[uniffi::constructor]
    pub fn open(folder: String) -> Result<Arc<Self>, FfiError> {
        let folder = PathBuf::from(folder);
        let database = Database::open(&folder.join("data.sqlite"))?;
        Ok(Arc::new(Self::over(database, folder)))
    }
}

impl Core {
    fn over(database: Database, folder: PathBuf) -> Self {
        Self {
            database: Mutex::new(database),
            folder,
            hooks: hooks::Hooks::default(),
            triggers: triggers::Triggers::default(),
            made_up: false,
        }
    }

    /// The database, for one call. A call that panicked holding it leaves it as SQLite left it, which is still whole.
    fn database(&self) -> MutexGuard<'_, Database> {
        self.database
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    fn in_memory() -> Self {
        Self::over(
            Database::in_memory().expect("an empty database in memory"),
            std::env::temp_dir().join("redpen-ffi-tests"),
        )
    }
}
