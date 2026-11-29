//! What Red Pen does, free of UI, so tests reach it without a window: pull requests, and the lists they go in.

pub mod agent;
pub mod base_compare;
pub mod blame;
pub mod cli;
pub mod clones;
pub mod conflicts;
pub mod copies;
pub mod crash;
pub mod database;
pub mod definitions;
pub mod diffs;
mod files;
pub mod headless;
pub mod history;
pub mod hooks;
pub mod house;
mod links;
pub mod lists;
pub mod local;
mod locale;
pub mod merge;
pub mod notes;
pub mod open_with;
pub mod prompts;
pub mod pull;
pub mod rounds;
pub mod sandbox;
pub mod seen;
mod settings;
pub mod specialists;
mod state;
pub mod tours;
pub mod tree;
pub mod validate;

pub use agent::{AcpAgent, AgentKind, Chosen};
pub use files::{move_files, write_atomically};
pub use hooks::{EVENTS, Event, Hook, HooksError, Watch};
pub use links::{link_target, path_from_file_url, pull_to_pick, repo_to_follow, repos_to_match};
pub use lists::{
    GROUPS, Group, Hold, IS, Item, Lists, MARKS, ME, Narrow, SORTS, Section, SnoozeFor, Sort,
    SortBy, Stack, filter_kinds, mark_said, mark_word, stacks,
};
pub use locale::best_locale;
pub use pull::{
    Account, Checks, Comment, CommentKind, Forge, GithubStack, Label, Merge, Pull, Review,
    Reviewer, TokenSource, Verdict, conversation, looks_like_bot, orgs_from,
};
pub use seen::{Change, Seen, changes};
pub use settings::{
    AcpChoice, Appearance, Cards, ConflictAgent, ExcludeFor, Excluded, McpServer, NoteFont,
    NoteSize, SavedSearch, Settings, TEXT_SCALES, TourDiagrams, exclude, excludes, leaves_out,
    limit_shows, repo_matches, step_text_scale,
};
pub use state::{Frame, OpenTab, Screen, State, Validator};

/// The app's version: the first `version` in the workspace's Cargo.toml.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The build number beside it, under `[workspace.metadata.release]`. `just bump` raises both.
pub const BUILD: &str = env!("BUILD");

/// The version as the About box shows it, with the build after it: `0.1.0 (1)`.
pub fn version() -> String {
    format!("{VERSION} ({BUILD})")
}

#[cfg(test)]
mod tests {
    use super::{BUILD, VERSION, version};

    #[test]
    fn the_version_and_build_are_the_ones_in_cargo_toml() {
        let manifest = include_str!("../../../Cargo.toml");
        let table: toml::Table = manifest.parse().unwrap();
        let workspace = &table["workspace"];
        assert_eq!(workspace["package"]["version"].as_str(), Some(VERSION));
        assert_eq!(
            workspace["metadata"]["release"]["build"].as_str(),
            Some(BUILD)
        );
        assert_eq!(version(), format!("{VERSION} ({BUILD})"));
    }
}
