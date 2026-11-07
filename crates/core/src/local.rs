//! Local Changes: what a branch in a clone on this Mac changes, reviewed before it's a pull request. That's the whole
//! branch, as it would be proposed: its commits since it left the default branch, and whatever isn't committed yet,
//! untracked files included. Read with the `git` program, as the clone's owner would, so nothing new is needed to read
//! a repository and its own settings (hooks aside, which reading never runs) are the ones it has.
//!
//! Notes on Local Changes are kept like notes on a pull request, under [`Checkout::key`], and never go to a Forge.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::house::{self, HouseNote};

/// What the beginning of a key says it's Local Changes, not a pull request.
pub const KEY_PREFIX: &str = "local:";

/// An untracked file bigger than this is left out of the diff: it's more likely build output nobody ignored than code
/// to review, and a diff of it would be slow to show.
const LARGEST_UNTRACKED: u64 = 1024 * 1024;

/// A branch checked out in a clone, as it was when last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    /// The top of the clone (or the worktree), with links followed.
    pub root: PathBuf,
    /// `owner/name`, from where `origin` points, so its House notes are the repository's; the folder's name without
    /// an `origin`.
    pub repo: String,
    /// The branch checked out, or the commit's short name if none is.
    pub branch: String,
    /// What the branch is compared with: `origin/main`, say.
    pub base: String,
    /// The commit checked out.
    pub head: String,
}

#[derive(Debug, thiserror::Error)]
pub enum LocalError {
    #[error("{} isn't in a git repository", .0.display())]
    NotARepository(PathBuf),
    #[error("git couldn't be run: {0}")]
    NoGit(#[source] io::Error),
    #[error("there's nothing committed on {0} yet to compare")]
    NoCommits(String),
    #[error("couldn't tell what {0} is based on: there's no origin/HEAD, main or master")]
    NoBase(String),
    #[error("git {doing} failed: {said}")]
    Git { doing: String, said: String },
}

impl Checkout {
    /// The checkout `path` is in, read now.
    pub fn open(path: &Path) -> Result<Checkout, LocalError> {
        let top = git(path, &["rev-parse", "--show-toplevel"]).map_err(|error| match error {
            LocalError::Git { .. } => LocalError::NotARepository(path.to_path_buf()),
            other => other,
        })?;
        let root = PathBuf::from(top.trim());
        let root = fs::canonicalize(&root).unwrap_or(root);
        let head = git(
            &root,
            &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        )
        .map(|head| head.trim().to_string())
        .unwrap_or_default();
        let branch = match git(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
            Ok(branch) => branch.trim().to_string(),
            // Detached, as a rebase or a bisect leaves it.
            Err(_) => short(&head).to_string(),
        };
        if head.is_empty() {
            return Err(LocalError::NoCommits(branch));
        }
        let base = base_of(&root).ok_or_else(|| LocalError::NoBase(branch.clone()))?;
        let repo = git(&root, &["remote", "get-url", "origin"])
            .ok()
            .and_then(|url| repo_of(url.trim()))
            .unwrap_or_else(|| {
                root.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        Ok(Checkout {
            root,
            repo,
            branch,
            base,
            head,
        })
    }

    /// What notes on these changes are kept under: the clone and the branch, so each worktree and each branch has its
    /// own, and they never meet a pull request's.
    pub fn key(&self) -> String {
        key(&self.root, &self.branch)
    }

    /// The branch as it's named in a heading: the repository's name, then the branch.
    pub fn name(&self) -> String {
        let name = self.repo.rsplit('/').next().unwrap_or(&self.repo);
        format!("{name} · {}", self.branch)
    }

    /// The whole branch as a unified diff: from where it left its base to the files as they are now, committed or
    /// not, with untracked files as new ones.
    pub fn diff(&self) -> Result<String, LocalError> {
        let since = git(&self.root, &["merge-base", &self.base, "HEAD"])?;
        // Prefixes and renames are spelled out, so a setting of the owner's such as `diff.noprefix` can't change what
        // the diff looks like to the parser.
        let mut text = git(
            &self.root,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-relative",
                "--find-renames",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                since.trim(),
            ],
        )?;
        let untracked = git(
            &self.root,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )?;
        for file in untracked.split('\0').filter(|file| !file.is_empty()) {
            let size = fs::metadata(self.root.join(file)).map_or(0, |data| data.len());
            if size > LARGEST_UNTRACKED {
                continue;
            }
            text.push_str(&new_file(&self.root, file)?);
        }
        Ok(text)
    }

    /// The House note files in the clone as they are now, written or not, committed or not.
    pub fn house_notes(&self) -> Vec<HouseNote> {
        let Ok(entries) = fs::read_dir(self.root.join(house::FOLDER)) else {
            return vec![];
        };
        let mut notes: Vec<HouseNote> = entries
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "md"))
            .filter_map(|entry| {
                let file = format!("{}/{}", house::FOLDER, entry.file_name().to_string_lossy());
                house::read(&file, &fs::read_to_string(entry.path()).ok()?)
            })
            .collect();
        notes.sort_by(|a, b| a.file.cmp(&b.file));
        notes
    }
}

/// The key notes on `branch` in the clone at `root` are kept under.
pub fn key(root: &Path, branch: &str) -> String {
    format!("{KEY_PREFIX}{}#{branch}", root.display())
}

/// Whether `key` is Local Changes' rather than a pull request's.
pub fn is_local(key: &str) -> bool {
    key.starts_with(KEY_PREFIX)
}

/// What the branch is compared with: where `origin`'s default branch is, or else the first of the usual names there is.
fn base_of(root: &Path) -> Option<String> {
    if let Ok(remote) = git(
        root,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    ) {
        return Some(remote.trim().to_string());
    }
    ["origin/main", "origin/master", "main", "master"]
        .into_iter()
        .find(|name| {
            git(
                root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{name}^{{commit}}"),
                ],
            )
            .is_ok()
        })
        .map(str::to_string)
}

/// An untracked file as a diff adding it.
fn new_file(root: &Path, file: &str) -> Result<String, LocalError> {
    let output = run(
        root,
        &[
            "diff",
            "--no-index",
            "--no-color",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--",
            "/dev/null",
            file,
        ],
    )?;
    // Comparing two files says 1 when they differ, which a new one always does.
    match output.status.code() {
        Some(0 | 1) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        _ => Err(failed("diff --no-index", &output)),
    }
}

/// `owner/name` from where a remote points: `git@github.com:owner/name.git`, `https://host/owner/name`,
/// `ssh://git@host:2222/owner/name.git`, or an SSH alias such as `forgejo:owner/name.git`.
pub fn repo_of(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?.1,
        None => url.rsplit_once(':').map_or(url, |(_, path)| path),
    };
    let mut parts = path.rsplit('/').filter(|part| !part.is_empty());
    let (name, owner) = (parts.next()?, parts.next()?);
    Some(format!("{owner}/{name}"))
}

fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

/// Runs git in `root` and says what it printed, or why it failed.
fn git(root: &Path, args: &[&str]) -> Result<String, LocalError> {
    let output = run(root, args)?;
    if !output.status.success() {
        return Err(failed(args.first().copied().unwrap_or("git"), &output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run(root: &Path, args: &[&str]) -> Result<Output, LocalError> {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        // Reading takes no lock on the index, so an agent committing in the same clone never finds it held.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(LocalError::NoGit)
}

fn failed(doing: &str, output: &Output) -> LocalError {
    LocalError::Git {
        doing: doing.to_string(),
        said: String::from_utf8_lossy(&output.stderr).trim().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{Checkout, LocalError, is_local, key, repo_of};

    /// A clone of its own in the temporary folder, with `main` committed and a branch off it, kept from the owner's
    /// own git settings.
    fn clone(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("redpen-local-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "--quiet", "--initial-branch=main"]);
        fs::write(root.join("pool.rs"), "fn run() {\n    work();\n}\n").unwrap();
        fs::write(root.join("old.rs"), "fn gone() {}\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "--quiet", "-m", "Start"]);
        git(
            &root,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:phin-tech/pool.git",
            ],
        );
        git(&root, &["switch", "--quiet", "-c", "lease"]);
        root
    }

    fn git(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn a_branch_is_compared_with_main_and_named_for_its_repository() {
        let root = clone("named");
        let checkout = Checkout::open(&root.join(".")).unwrap();
        assert_eq!(checkout.repo, "phin-tech/pool");
        assert_eq!(checkout.branch, "lease");
        assert_eq!(checkout.base, "main");
        assert_eq!(checkout.name(), "pool · lease");
        assert_eq!(checkout.root, fs::canonicalize(&root).unwrap());
        assert_eq!(checkout.head.len(), 40);
    }

    #[test]
    fn local_changes_are_the_whole_branch_committed_or_not_with_untracked_files() {
        let root = clone("whole");
        // Committed on the branch.
        fs::write(
            root.join("pool.rs"),
            "fn run() {\n    lease();\n    work();\n}\n",
        )
        .unwrap();
        git(&root, &["commit", "--quiet", "-am", "Lease first"]);
        // Not committed.
        fs::remove_file(root.join("old.rs")).unwrap();
        // Not even added.
        fs::write(root.join("lease.rs"), "pub fn lease() {}\n").unwrap();
        let diff = Checkout::open(&root).unwrap().diff().unwrap();
        insta::assert_snapshot!(diff, @r"
        diff --git a/old.rs b/old.rs
        deleted file mode 100644
        index 3dd43dd..0000000
        --- a/old.rs
        +++ /dev/null
        @@ -1 +0,0 @@
        -fn gone() {}
        diff --git a/pool.rs b/pool.rs
        index 698064e..12030a8 100644
        --- a/pool.rs
        +++ b/pool.rs
        @@ -1,3 +1,4 @@
         fn run() {
        +    lease();
             work();
         }
        diff --git a/lease.rs b/lease.rs
        new file mode 100644
        index 0000000..1fab1db
        --- /dev/null
        +++ b/lease.rs
        @@ -0,0 +1 @@
        +pub fn lease() {}
        ");
    }

    #[test]
    fn a_branch_that_changes_nothing_has_an_empty_diff() {
        let root = clone("nothing");
        assert_eq!(Checkout::open(&root).unwrap().diff().unwrap(), "");
    }

    #[test]
    fn house_notes_are_read_from_the_clone_as_they_are_now() {
        let root = clone("house");
        fs::create_dir_all(root.join("docs/house-notes")).unwrap();
        fs::write(
            root.join("docs/house-notes/work-runs-last.md"),
            "---\npath: pool.rs\ncode: |\n  work();\n---\nWork runs last.\n",
        )
        .unwrap();
        fs::write(root.join("docs/house-notes/README.md"), "# House notes\n").unwrap();
        let notes = Checkout::open(&root).unwrap().house_notes();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].file, "docs/house-notes/work-runs-last.md");
        assert_eq!(notes[0].code, "work();");
    }

    #[test]
    fn a_folder_outside_any_repository_says_so() {
        let folder = std::env::temp_dir().join(format!("redpen-local-{}-none", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        assert!(matches!(
            Checkout::open(&folder),
            Err(LocalError::NotARepository(_))
        ));
    }

    #[test]
    fn notes_on_each_branch_of_each_clone_are_kept_apart_from_pull_requests() {
        let here = key(Path::new("/src/pool"), "lease");
        assert_eq!(here, "local:/src/pool#lease");
        assert_ne!(here, key(Path::new("/src/pool"), "main"));
        assert_ne!(here, key(Path::new("/src/pool-2"), "lease"));
        assert!(is_local(&here));
        assert!(!is_local("1:phin-tech/pool#12"));
    }

    #[test]
    fn a_remote_names_its_repository_however_it_is_written() {
        for url in [
            "git@github.com:phin-tech/redpen.git",
            "https://github.com/phin-tech/redpen",
            "https://github.com/phin-tech/redpen.git/",
            "ssh://git@git.phin.tech:2222/phin-tech/redpen.git",
            "forgejo-bender:phin-tech/redpen.git",
        ] {
            assert_eq!(repo_of(url).as_deref(), Some("phin-tech/redpen"), "{url}");
        }
        assert_eq!(repo_of("redpen"), None);
    }
}
