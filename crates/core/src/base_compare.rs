//! A branch compared with its base as the base is now, as JetBrains' three-way compare shows it: what the base has
//! changed since the branch left it, beside what the branch changes, in the files both have changed. Each such file
//! is merged as git would merge the branch into the base now, so the view shows what would merge cleanly and where a
//! conflict is coming, before git says so.
//!
//! Nothing in the clone is changed: each file is merged with `git merge-file -p` from copies in a folder of its own,
//! so no object is written and no index is touched.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::conflicts::{self, ConflictHunk};
use crate::merge::{self, Layout};

/// What the branch's side is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Head<'a> {
    /// A commit, such as a pull request's head.
    Commit(&'a str),
    /// The files as they are in the clone, committed or not, as Local Changes reads them.
    WorkingTree,
}

/// The branch beside its base, in the files both have changed since the branch left it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// The base as it was named: `origin/main`, say.
    pub base_ref: String,
    /// The commit that name is at, which is only as new as the clone's last fetch.
    pub base_commit: String,
    /// When that commit was made, in seconds since 1970.
    pub base_time: Option<i64>,
    /// Where the branch left the base.
    pub merge_base: String,
    /// The files both have changed, by path.
    pub files: Vec<Compared>,
    /// Files only the base has changed, which merge without a look.
    pub base_only: Vec<String>,
}

impl Comparison {
    /// How many conflicts merging the branch into the base now would stop on.
    pub fn conflicts(&self) -> usize {
        self.files
            .iter()
            .filter_map(|file| file.merged.as_ref().ok())
            .map(|merged| merged.hunks.len())
            .sum()
    }
}

/// One file both have changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compared {
    pub path: String,
    pub merged: Result<Merged, Skipped>,
}

/// A file merged as git would merge it now: its text with a conflict's markers where git would stop, and the base's
/// and the branch's versions lined up with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub text: String,
    pub hunks: Vec<ConflictHunk>,
    /// The base now on the left (`current`), the branch on the right (`incoming`).
    pub layout: Layout,
}

/// Why a file both have changed can't be shown merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skipped {
    DeletedOnBase,
    DeletedOnBranch,
    NotText,
}

#[derive(Debug, thiserror::Error)]
pub enum CompareError {
    #[error("git couldn't be run: {0}")]
    NoGit(#[source] io::Error),
    #[error("there's no {0} in this clone; fetch it to compare with it")]
    NoBase(String),
    #[error("the branch and {0} have no commit in common here, as in a shallow clone")]
    NoMergeBase(String),
    #[error("git {doing} failed: {said}")]
    Git { doing: String, said: String },
    #[error("couldn't write a file to merge in {}: {error}", path.display())]
    Disk {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
}

/// The branch at `head` in the clone at `root`, compared with `base_ref` as it is there now.
pub fn compare(root: &Path, base_ref: &str, head: Head<'_>) -> Result<Comparison, CompareError> {
    let base_commit = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{base_ref}^{{commit}}"),
        ],
    )
    .map_err(|_| CompareError::NoBase(base_ref.to_string()))?
    .trim()
    .to_string();
    let base_time = git(root, &["log", "-1", "--format=%ct", &base_commit])
        .ok()
        .and_then(|time| time.trim().parse().ok());
    let head_rev = match head {
        Head::Commit(commit) => commit,
        Head::WorkingTree => "HEAD",
    };
    let merge_base = git(root, &["merge-base", &base_commit, head_rev])
        .map_err(|_| CompareError::NoMergeBase(base_ref.to_string()))?
        .trim()
        .to_string();

    let changed = |args: &[&str]| -> Result<BTreeSet<String>, CompareError> {
        let mut all = vec!["diff", "--name-only", "-z", "--no-renames", "--no-ext-diff"];
        all.extend_from_slice(args);
        Ok(git(root, &all)?
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect())
    };
    let on_base = changed(&[&merge_base, &base_commit])?;
    let on_branch = match head {
        Head::Commit(commit) => changed(&[&merge_base, commit])?,
        Head::WorkingTree => changed(&[&merge_base])?,
    };

    let folder = scratch()?;
    let files = on_base
        .intersection(&on_branch)
        .map(|path| {
            let merged = merge_one(
                root,
                &folder,
                path,
                &merge_base,
                &base_commit,
                head,
                base_ref,
            );
            merged.map(|merged| Compared {
                path: path.clone(),
                merged,
            })
        })
        .collect::<Result<Vec<_>, _>>();
    let _ = fs::remove_dir_all(&folder);
    Ok(Comparison {
        base_ref: base_ref.to_string(),
        base_commit,
        base_time,
        merge_base,
        files: files?,
        base_only: on_base.difference(&on_branch).cloned().collect(),
    })
}

/// Merges `path` as git would merge the branch into the base now.
fn merge_one(
    root: &Path,
    folder: &Path,
    path: &str,
    merge_base: &str,
    base_commit: &str,
    head: Head<'_>,
    base_ref: &str,
) -> Result<Result<Merged, Skipped>, CompareError> {
    let show = |rev: &str| show(root, rev, path);
    // A file both added has nothing before it, which merges as an empty one.
    let ancestor = show(merge_base).unwrap_or_default();
    let Some(ours) = show(base_commit) else {
        return Ok(Err(Skipped::DeletedOnBase));
    };
    let theirs = match head {
        Head::Commit(commit) => show(commit),
        Head::WorkingTree => fs::read(root.join(path)).ok(),
    };
    let Some(theirs) = theirs else {
        return Ok(Err(Skipped::DeletedOnBranch));
    };
    let (Ok(ancestor), Ok(ours), Ok(theirs)) = (
        String::from_utf8(ancestor),
        String::from_utf8(ours),
        String::from_utf8(theirs),
    ) else {
        return Ok(Err(Skipped::NotText));
    };

    let write = |name: &str, text: &str| {
        let file = folder.join(name);
        fs::write(&file, text).map_err(|error| CompareError::Disk {
            path: file.clone(),
            error,
        })?;
        Ok::<_, CompareError>(file)
    };
    let ours_file = write("base", &ours)?;
    let ancestor_file = write("ancestor", &ancestor)?;
    let theirs_file = write("branch", &theirs)?;
    let output = Command::new("git")
        .args([
            "merge-file",
            "-p",
            "--diff3",
            "-L",
            base_ref,
            "-L",
            "merge base",
            "-L",
            "branch",
        ])
        .arg(&ours_file)
        .arg(&ancestor_file)
        .arg(&theirs_file)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .map_err(CompareError::NoGit)?;
    // Its status is how many conflicts it left, and a status past 127 is a failure.
    if output
        .status
        .code()
        .is_none_or(|code| !(0..128).contains(&code))
    {
        return Err(failed("merge-file", &output));
    }
    let Ok(text) = String::from_utf8(output.stdout) else {
        return Ok(Err(Skipped::NotText));
    };
    let Ok(hunks) = conflicts::parse_hunks(&text) else {
        return Ok(Err(Skipped::NotText));
    };
    let layout = merge::layout(&text, &hunks, Some(&ours), Some(&theirs));
    Ok(Ok(Merged {
        text,
        hunks,
        layout,
    }))
}

/// A file's bytes at `rev`, if it's there.
fn show(root: &Path, rev: &str, path: &str) -> Option<Vec<u8>> {
    let output = command(root)
        .args(["show", &format!("{rev}:{path}")])
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

/// A folder of its own for one comparison's files, since the app and `redpen mcp` may compare at once.
fn scratch() -> Result<PathBuf, CompareError> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let folder = std::env::temp_dir().join(format!(
        "redpen-compare-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&folder).map_err(|error| CompareError::Disk {
        path: folder.clone(),
        error,
    })?;
    Ok(folder)
}

/// git in `root`, reading only: it takes no lock on the index, so an agent committing in the same clone never finds
/// it held, and asks for nothing.
fn command(root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}

fn git(root: &Path, args: &[&str]) -> Result<String, CompareError> {
    let output = command(root)
        .args(args)
        .output()
        .map_err(CompareError::NoGit)?;
    if !output.status.success() {
        return Err(failed(args.first().copied().unwrap_or("git"), &output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn failed(doing: &str, output: &Output) -> CompareError {
    CompareError::Git {
        doing: doing.to_string(),
        said: String::from_utf8_lossy(&output.stderr).trim().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::{Block, MergedFrom};

    fn repo(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("redpen-compare-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        run(&root, &["init", "--quiet", "--initial-branch=main"]);
        root
    }

    fn run(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    fn commit(root: &Path, files: &[(&str, &str)], message: &str) {
        for (path, text) in files {
            fs::write(root.join(path), text).unwrap();
        }
        run(root, &["add", "-A"]);
        run(root, &["commit", "-qm", message]);
    }

    fn numbered(n: usize) -> String {
        (1..=n).map(|line| format!("line {line}\n")).collect()
    }

    /// A clone whose `feature` branch and `main` have each moved on since `feature` left `main`.
    fn diverged(name: &str) -> PathBuf {
        let root = repo(name);
        commit(
            &root,
            &[
                ("pool.rs", &numbered(20)),
                ("only_base.rs", "a\n"),
                ("only_branch.rs", "b\n"),
            ],
            "start",
        );
        run(&root, &["switch", "-qc", "feature"]);
        let branch = numbered(20).replace("line 15\n", "line 15 on the branch\n");
        commit(
            &root,
            &[("pool.rs", &branch), ("only_branch.rs", "b2\n")],
            "branch",
        );
        run(&root, &["switch", "-q", "main"]);
        let base = numbered(20).replace("line 3\n", "line 3 on the base\n");
        commit(
            &root,
            &[("pool.rs", &base), ("only_base.rs", "a2\n")],
            "base",
        );
        run(&root, &["switch", "-q", "feature"]);
        root
    }

    #[test]
    fn a_file_both_changed_apart_is_merged_with_each_sides_change_marked_as_its_own() {
        let root = diverged("apart");
        let comparison = compare(&root, "main", Head::Commit("feature")).unwrap();

        assert_eq!(comparison.base_only, vec!["only_base.rs".to_string()]);
        assert_eq!(comparison.files.len(), 1);
        assert_eq!(comparison.conflicts(), 0);
        let file = &comparison.files[0];
        assert_eq!(file.path, "pool.rs");
        let merged = file.merged.as_ref().unwrap();
        assert!(merged.text.contains("line 3 on the base\n"));
        assert!(merged.text.contains("line 15 on the branch\n"));
        let from: Vec<MergedFrom> = merged
            .layout
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Merged { from, .. } => Some(*from),
                _ => None,
            })
            .collect();
        assert_eq!(from, vec![MergedFrom::Current, MergedFrom::Incoming]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lines_both_changed_differently_are_a_conflict_coming() {
        let root = repo("conflict");
        commit(
            &root,
            &[("retry.rs", "fn retry() -> u32 {\n    1\n}\n")],
            "start",
        );
        run(&root, &["switch", "-qc", "feature"]);
        commit(
            &root,
            &[("retry.rs", "fn retry() -> u32 {\n    5\n}\n")],
            "branch",
        );
        run(&root, &["switch", "-q", "main"]);
        commit(
            &root,
            &[("retry.rs", "fn retry() -> u32 {\n    3\n}\n")],
            "base",
        );

        let comparison = compare(&root, "main", Head::Commit("feature")).unwrap();
        assert_eq!(comparison.conflicts(), 1);
        let merged = comparison.files[0].merged.as_ref().unwrap();
        let hunk = &merged.hunks[0];
        assert_eq!(hunk.current, "    3\n");
        assert_eq!(hunk.base.as_deref(), Some("    1\n"));
        assert_eq!(hunk.incoming, "    5\n");
        assert_eq!(hunk.current_label, "main");
        assert!(matches!(
            merged.layout.blocks[1],
            Block::Conflict { hunk: 0, .. }
        ));
        // Nothing in the clone was touched: no merge was started and the branch is where it was.
        let status = command(&root)
            .args(["status", "--porcelain"])
            .output()
            .unwrap();
        assert!(status.stdout.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_working_tree_counts_as_the_branch_committed_or_not() {
        let root = diverged("working");
        let edited = numbered(20)
            .replace("line 15\n", "line 15 on the branch\n")
            .replace("line 3\n", "line 3 not committed\n");
        fs::write(root.join("pool.rs"), edited).unwrap();

        let comparison = compare(&root, "main", Head::WorkingTree).unwrap();
        assert_eq!(comparison.conflicts(), 1);
        let hunk = &comparison.files[0].merged.as_ref().unwrap().hunks[0];
        assert_eq!(hunk.current, "line 3 on the base\n");
        assert_eq!(hunk.incoming, "line 3 not committed\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_the_base_deleted_is_listed_but_not_merged() {
        let root = repo("deleted");
        commit(&root, &[("gone.rs", "a\n"), ("keep.rs", "k\n")], "start");
        run(&root, &["switch", "-qc", "feature"]);
        commit(&root, &[("gone.rs", "a changed\n")], "branch");
        run(&root, &["switch", "-q", "main"]);
        run(&root, &["rm", "-q", "gone.rs"]);
        run(&root, &["commit", "-qm", "base"]);

        let comparison = compare(&root, "main", Head::Commit("feature")).unwrap();
        assert_eq!(comparison.files[0].merged, Err(Skipped::DeletedOnBase));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_base_the_clone_hasnt_fetched_says_so() {
        let root = diverged("nobase");
        let error = compare(&root, "origin/main", Head::Commit("feature")).unwrap_err();
        assert!(matches!(error, CompareError::NoBase(ref base) if base == "origin/main"));
        let _ = fs::remove_dir_all(&root);
    }
}
