//! A private copy of Red Pen's data to try something in: its own database, with what's in the real one now, and its
//! own conversations, in a folder that's removed when it's dropped. An agent run in one has its MCP server pointed at
//! it (`REDPEN_SETTINGS`, which says where the data is), so it sees none of what other runs write, and what it writes
//! reaches none of what the person sees until the caller brings it over.

use std::path::{Path, PathBuf};

use crate::database::Database;

/// A copy of the data, in a folder of its own that's removed on drop, unless it's kept.
#[derive(Debug)]
pub struct Sandbox {
    folder: PathBuf,
    keep: bool,
}

impl Sandbox {
    /// A copy of `database` in a new folder called `name` under `under`.
    pub fn make(database: &Database, under: &Path, name: &str) -> Result<Sandbox, String> {
        let folder = under.join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder)
            .map_err(|error| format!("{}: {error}", folder.display()))?;
        let sandbox = Sandbox {
            folder,
            keep: false,
        };
        database
            .copy_to(&sandbox.data())
            .map_err(|error| error.to_string())?;
        Ok(sandbox)
    }

    /// Where its database is.
    pub fn data(&self) -> PathBuf {
        self.folder.join("data.sqlite")
    }

    /// What `REDPEN_SETTINGS` is set to for a program that's to use this copy: the data and the conversations are
    /// beside it, as they are beside the real settings.
    pub fn settings(&self) -> PathBuf {
        self.folder.join("settings.toml")
    }

    /// Where its conversations are kept.
    pub fn conversations(&self) -> PathBuf {
        self.folder.join("conversations")
    }

    /// Opens its database.
    pub fn open(&self) -> Result<Database, String> {
        Database::open(&self.data()).map_err(|error| error.to_string())
    }

    /// Keeps the folder when this is dropped, to look in it.
    pub fn keep(&mut self) {
        self.keep = true;
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Sandbox;
    use crate::database::Database;

    #[test]
    fn a_sandbox_is_a_copy_that_goes_when_it_is_dropped() {
        let under = std::env::temp_dir().join(format!("sandbox-test-{}", std::process::id()));
        let database = Database::in_memory().unwrap();
        let sandbox = Sandbox::make(&database, &under, "copy").unwrap();
        assert!(sandbox.data().exists());
        assert!(sandbox.open().unwrap().accounts().unwrap().is_empty());
        let folder = sandbox.folder().to_path_buf();
        drop(sandbox);
        assert!(!folder.exists());
        let mut kept = Sandbox::make(&database, &under, "kept").unwrap();
        kept.keep();
        let folder = kept.folder().to_path_buf();
        drop(kept);
        assert!(folder.exists());
        let _ = std::fs::remove_dir_all(&under);
    }
}
