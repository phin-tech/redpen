//! Your own clones of repositories, found under the folders you keep them in, so a pull request's files can be read
//! at its head without fetching anything: when a clone already has the head commit, `git show` gives each file.
//!
//! Only what's on the disk is read. Nothing is fetched or checked out, and a clone without the commit is passed over.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::local::repo_of;

/// Where clones are looked for when the settings name no folders: the places people usually keep them.
pub const USUAL: &[&str] = &["~/src", "~/Developer", "~/Projects", "~/code"];

/// How many folders down from one of yours a clone is looked for: `~/src/github.com/owner/name` is three.
const DEEPEST: usize = 4;

/// Folders never looked in for clones: they hold built or fetched files, never one of yours.
const PASSED_OVER: &[&str] = &[
    "node_modules",
    "target",
    "build",
    "dist",
    "vendor",
    "Library",
];

/// `folders` as paths, `~` at their start meaning the home folder; the usual ones if there are none.
pub fn folders(named: &[String], home: Option<&Path>) -> Vec<PathBuf> {
    let named: Vec<String> = if named.is_empty() {
        USUAL.iter().map(|folder| folder.to_string()).collect()
    } else {
        named.to_vec()
    };
    named
        .iter()
        .map(|folder| folder.trim())
        .filter(|folder| !folder.is_empty())
        .filter_map(|folder| match folder.strip_prefix('~') {
            Some(rest) => Some(home?.join(rest.trim_start_matches('/'))),
            None => Some(PathBuf::from(folder)),
        })
        .collect()
}

/// Every clone under `folders`, by the `owner/name` of each of its remotes, in lower case: a fork's clone is listed
/// under the repository it was forked from too, when it has that as a remote.
pub fn index(folders: &[PathBuf]) -> HashMap<String, Vec<PathBuf>> {
    let mut found: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for folder in folders {
        walk(folder, 0, &mut found);
    }
    found
}

fn walk(folder: &Path, depth: usize, found: &mut HashMap<String, Vec<PathBuf>>) {
    let git = folder.join(".git");
    // A worktree's `.git` is a file pointing at its clone, which is found in its own right.
    if git.is_dir() {
        for repo in remotes(&git.join("config")) {
            let clones = found.entry(repo.to_lowercase()).or_default();
            if !clones.contains(&folder.to_path_buf()) {
                clones.push(folder.to_path_buf());
            }
        }
        return;
    }
    if depth >= DEEPEST {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || PASSED_OVER.contains(&name.as_ref()) {
            continue;
        }
        // Not through links, which could lead round in circles.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            walk(&entry.path(), depth + 1, found);
        }
    }
}

/// The `owner/name` each remote in a clone's git config points at.
fn remotes(config: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(config) else {
        return vec![];
    };
    let mut in_remote = false;
    let mut found = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_remote = line.starts_with("[remote ");
        } else if in_remote
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "url"
            && let Some(repo) = repo_of(value.trim())
        {
            found.push(repo);
        }
    }
    found
}

/// Whether the clone at `root` has commit `head`.
pub fn has_commit(root: &Path, head: &str) -> bool {
    !head.is_empty()
        && head.chars().all(|c| c.is_ascii_hexdigit())
        && git(root)
            .args(["cat-file", "-e", &format!("{head}^{{commit}}")])
            .output()
            .is_ok_and(|output| output.status.success())
}

/// The file at `path` as it is at commit `head` in the clone at `root`, if it's there and is text.
pub fn read_at(root: &Path, head: &str, path: &str) -> Option<String> {
    let output = git(root)
        .arg("show")
        .arg(format!("{head}:{path}"))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn git(root: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(root);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clone(at: &Path, url: &str) {
        fs::create_dir_all(at.join(".git")).unwrap();
        fs::write(
            at.join(".git/config"),
            format!("[core]\n\tbare = false\n[remote \"origin\"]\n\turl = {url}\n\tfetch = +refs/heads/*\n"),
        )
        .unwrap();
    }

    #[test]
    fn clones_are_found_under_your_folders_by_their_remotes() {
        let root = std::env::temp_dir().join(format!("redpen-clones-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        clone(
            &root.join("github.com/acme/api"),
            "git@github.com:Acme/API.git",
        );
        clone(
            &root.join("other/scheduler"),
            "https://github.com/acme/scheduler",
        );
        clone(
            &root.join("node_modules/left-pad"),
            "https://github.com/x/left-pad",
        );
        let found = index(std::slice::from_ref(&root));
        assert_eq!(
            found.get("acme/api"),
            Some(&vec![root.join("github.com/acme/api")])
        );
        assert_eq!(
            found.get("acme/scheduler"),
            Some(&vec![root.join("other/scheduler")])
        );
        assert!(
            !found.contains_key("x/left-pad"),
            "built folders are passed over"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn folders_start_from_home_and_are_the_usual_ones_when_none_are_named() {
        let home = Path::new("/Users/me");
        assert_eq!(
            folders(&["~/src".to_string(), "/work".to_string()], Some(home)),
            [home.join("src"), PathBuf::from("/work")]
        );
        assert_eq!(folders(&[], Some(home)).len(), USUAL.len());
    }

    #[test]
    fn a_file_is_read_at_a_commit_the_clone_has() {
        let root = std::env::temp_dir().join(format!("redpen-clone-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let run = |args: &[&str]| {
            assert!(
                git(&root).args(args).output().unwrap().status.success(),
                "git {args:?}"
            );
        };
        run(&["init", "-q"]);
        fs::write(root.join("a.rs"), "fn a() {}\n").unwrap();
        run(&["add", "."]);
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "a",
        ]);
        let head = String::from_utf8(
            git(&root)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        fs::write(root.join("a.rs"), "changed since\n").unwrap();
        assert!(has_commit(&root, &head));
        assert!(!has_commit(
            &root,
            "0000000000000000000000000000000000000000"
        ));
        assert_eq!(
            read_at(&root, &head, "a.rs").as_deref(),
            Some("fn a() {}\n")
        );
        let _ = fs::remove_dir_all(&root);
    }
}
