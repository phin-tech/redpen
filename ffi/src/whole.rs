//! Whole files around the changes, and what's new since a pull request was last looked at, both read from clones on
//! this Mac: Local Changes' own folder, or a clone of yours that already has the commits (`redpen_core::clones`, found
//! under the folders Settings › Reviewing names). Nothing is fetched or checked out; without such a clone the diff
//! stays as it came.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use redpen_core::{Settings, clones, diffs};

use crate::{Core, FfiError};

/// The largest file read whole, as the GPUI app has it: past this a file stays as the diff gave it.
const WHOLE_FILE_MOST: u64 = 2_000_000;

/// How long a walk of the folders is trusted to have found every clone before a repository missing from it is looked
/// for again, in case it's been cloned since.
const LOOK_AGAIN_AFTER: Duration = Duration::from_secs(10 * 60);

/// The last walk: the folders walked, the clones found by repository, and when.
type Walk = (Vec<PathBuf>, HashMap<String, Vec<PathBuf>>, Instant);

/// Kept for the whole run, since walking the folders takes a while and the app asks for every diff it opens.
static WALKED: Mutex<Option<Walk>> = Mutex::new(None);

/// The clones of `repo` (`owner/name`) under `folders`, walking them again only when they're other folders, or when
/// `repo` wasn't found and the walk is old.
fn clones_of(repo: &str, folders: &[PathBuf]) -> Vec<PathBuf> {
    let repo = repo.to_lowercase();
    let mut walked = WALKED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fresh = walked.as_ref().is_some_and(|(at, index, when)| {
        at == folders && (index.contains_key(&repo) || when.elapsed() < LOOK_AGAIN_AFTER)
    });
    if !fresh {
        *walked = Some((folders.to_vec(), clones::index(folders), Instant::now()));
    }
    walked
        .as_ref()
        .and_then(|(_, index, _)| index.get(&repo).cloned())
        .unwrap_or_default()
}

/// Whether `path`, a path from a patch, stays inside the folder it's read from: a patch is the Forge's word, and a
/// `../` in it mustn't read anything else on the Mac.
fn inside(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// The file at `path` in `folder` as it is on the disk, if it's text and not too large.
fn read_on_disk(folder: &Path, path: &str) -> Option<String> {
    if !inside(path) {
        return None;
    }
    let path = folder.join(path);
    if std::fs::metadata(&path).ok()?.len() > WHOLE_FILE_MOST {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// `patch`, Local Changes' diff of the clone in `folder`, with each file widened to the whole of it as it is on the
/// disk, or None when no file could be. A file that has changed since the diff was read is left as it was.
#[uniffi::export]
pub fn widen_local(patch: &str, folder: &str) -> Option<String> {
    let folder = Path::new(folder);
    let wide = diffs::widen(patch, |path| read_on_disk(folder, path));
    (wide != patch).then_some(wide)
}

#[uniffi::export]
impl Core {
    /// `patch`, a pull request's diff of `repo` at commit `head`, with each file widened to the whole of it at `head`,
    /// read from a clone of yours that has that commit; None when there's no such clone. `folders` are where clones
    /// are looked for, or with none given, Settings' (the usual ones if it names none).
    pub fn widen_pull(
        &self,
        repo: String,
        head: String,
        patch: String,
        folders: Option<Vec<String>>,
    ) -> Option<String> {
        let root = self.clone_with(&repo, &[&head], folders)?;
        let wide = diffs::widen(&patch, |path| {
            inside(path)
                .then(|| clones::read_at(&root, &head, path))
                .flatten()
                .filter(|text| text.len() as u64 <= WHOLE_FILE_MOST)
        });
        (wide != patch).then_some(wide)
    }

    /// What changed in `repo` from commit `base` to `head`, as a unified diff, from a clone of yours that has both;
    /// None when there's no such clone. Where `folders` come from is as for [`Core::widen_pull`].
    pub fn compare_in_clone(
        &self,
        repo: String,
        base: String,
        head: String,
        folders: Option<Vec<String>>,
    ) -> Option<String> {
        let root = self.clone_with(&repo, &[&base, &head], folders)?;
        let output = Command::new("git")
            .arg("-C")
            .arg(&root)
            // As Local Changes' diff is read, so a setting of the owner's can't change what the parser is given.
            .args([
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-relative",
                "--find-renames",
                "--src-prefix=a/",
                "--dst-prefix=b/",
            ])
            .arg(&base)
            .arg(&head)
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8(output.stdout).ok())
            .flatten()
    }

    /// The head commit the changes of the pull request `key` names were last looked at, if they have been, and notes
    /// that they're looked at now with `head` as its head.
    pub fn see_changes(&self, key: String, head: String) -> Result<Option<String>, FfiError> {
        let database = self.database();
        let seen = database.changes_seen(&key)?;
        database.see_changes(&key, &head)?;
        Ok(seen)
    }

    /// What's new in the pull request `key` from commit `base` to its head `head`, asked of its Forge. It reaches the
    /// network as the pull request's Account, so it's never called in a test or a driven run.
    pub fn compare_on_forge(
        &self,
        key: String,
        base: String,
        head: String,
    ) -> Result<String, FfiError> {
        // The database isn't held while the Forge is asked.
        self.refuse_made_up()?;
        let (pull, account) = self.pull_and_account(&key)?;
        redpen_forges::compare(&account, &pull, &base, &head)
            .map_err(|error| FfiError::Other(format!("{error:#}")))
    }
}

impl Core {
    /// A clone of `repo` that has every one of `commits`.
    pub(crate) fn clone_with(
        &self,
        repo: &str,
        commits: &[&str],
        folders: Option<Vec<String>>,
    ) -> Option<PathBuf> {
        let named = folders.unwrap_or_else(|| Settings::load(&self.settings_file()).clones);
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let folders = clones::folders(&named, home.as_deref());
        clones_of(repo, &folders).into_iter().find(|root| {
            commits
                .iter()
                .all(|commit| clones::has_commit(root, commit))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::{inside, widen_local};
    use crate::Core;

    /// A clone of `acme/pool` in a folder of its own under `root`, with a commit of `pool.rs` for each text given,
    /// and those commits' ids, first to last.
    fn clone(root: &Path, versions: &[&str]) -> Vec<String> {
        let _ = fs::remove_dir_all(root);
        let folder = root.join("pool");
        fs::create_dir_all(&folder).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&folder)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q"]);
        git(&[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/pool.git",
        ]);
        versions
            .iter()
            .map(|text| {
                fs::write(folder.join("pool.rs"), text).unwrap();
                git(&["add", "."]);
                git(&["commit", "-qm", "a change"]);
                git(&["rev-parse", "HEAD"])
            })
            .collect()
    }

    fn lines(changed: &[(usize, &str)]) -> String {
        (1..=30)
            .map(|at| {
                changed
                    .iter()
                    .find(|(line, _)| *line == at)
                    .map_or(format!("line {at}"), |(_, text)| (*text).to_string())
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }

    const PATCH: &str = "diff --git a/pool.rs b/pool.rs
--- a/pool.rs
+++ b/pool.rs
@@ -14,3 +14,3 @@
 line 14
-line 15
+fifteen
 line 16
";

    #[test]
    fn a_pull_requests_files_are_widened_from_a_clone_that_has_its_head() {
        let root = std::env::temp_dir().join(format!("redpen-ffi-whole-{}", std::process::id()));
        let commits = clone(&root, &[&lines(&[]), &lines(&[(15, "fifteen")])]);
        let core = Core::in_memory();
        let folders = Some(vec![root.display().to_string()]);
        let wide = core
            .widen_pull(
                "Acme/Pool".into(),
                commits[1].clone(),
                PATCH.into(),
                folders.clone(),
            )
            .expect("widened from the clone");
        assert!(wide.contains("@@ -1,30 +1,30 @@"), "{wide}");
        assert!(wide.contains("\n line 1\n") && wide.contains("\n line 30\n"));
        // A head no clone has leaves the diff as it came.
        assert_eq!(
            core.widen_pull("acme/pool".into(), "0".repeat(40), PATCH.into(), folders),
            None
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn whats_new_is_compared_in_a_clone_that_has_both_commits() {
        let root = std::env::temp_dir().join(format!("redpen-ffi-since-{}", std::process::id()));
        let commits = clone(
            &root,
            &[
                &lines(&[]),
                &lines(&[(3, "three")]),
                &lines(&[(3, "three"), (25, "twenty-five")]),
            ],
        );
        let core = Core::in_memory();
        let folders = Some(vec![root.display().to_string()]);
        let new = core
            .compare_in_clone(
                "acme/pool".into(),
                commits[1].clone(),
                commits[2].clone(),
                folders.clone(),
            )
            .expect("compared in the clone");
        assert!(new.contains("+twenty-five"), "{new}");
        assert!(
            !new.contains("three"),
            "what was seen before isn't new: {new}"
        );
        assert_eq!(
            core.compare_in_clone(
                "other/repo".into(),
                commits[1].clone(),
                commits[2].clone(),
                folders
            ),
            None
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn local_changes_are_widened_from_the_files_on_the_disk() {
        let folder =
            std::env::temp_dir().join(format!("redpen-ffi-whole-local-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("pool.rs"), lines(&[(15, "fifteen")])).unwrap();
        let wide = widen_local(PATCH, &folder.display().to_string()).expect("widened");
        assert!(wide.contains("@@ -1,30 +1,30 @@"), "{wide}");
        // A file changed since the diff was read is left as the diff has it.
        fs::write(folder.join("pool.rs"), lines(&[])).unwrap();
        assert_eq!(widen_local(PATCH, &folder.display().to_string()), None);
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_path_from_a_patch_never_leaves_the_folder_it_is_read_from() {
        assert!(inside("src/pool.rs"));
        assert!(!inside("../secrets"));
        assert!(!inside("/etc/passwd"));
        assert!(!inside("src/../../x"));
        assert!(!inside(""));
    }

    #[test]
    fn looking_at_changes_says_the_head_they_were_last_looked_at() {
        let core = Core::in_memory();
        let key = "github.com/acme/pool#1".to_string();
        assert_eq!(core.see_changes(key.clone(), "aaa".into()).unwrap(), None);
        assert_eq!(
            core.see_changes(key.clone(), "bbb".into()).unwrap(),
            Some("aaa".into())
        );
        assert_eq!(
            core.see_changes(key, "bbb".into()).unwrap(),
            Some("bbb".into())
        );
    }
}
