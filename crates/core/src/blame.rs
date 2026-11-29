//! Who last changed each line of a file, and in which commit, from `git blame --porcelain`, as JetBrains' Annotate
//! shows beside the line numbers. Read from a clone: Local Changes' files as they are, lines not yet committed among
//! them, or a pull request's at its head.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::process::Command;

/// A commit some lines were last changed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub author: String,
    /// When it was authored, in seconds since 1970.
    pub time: i64,
    /// Its message's first line.
    pub summary: String,
    /// The lines are changed in the working tree and not yet committed.
    pub uncommitted: bool,
}

/// Each line of a file, by the commit it was last changed in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Blame {
    pub commits: Vec<Commit>,
    /// For line `n` (one-based) at `n - 1`, its commit's index in `commits`.
    pub lines: Vec<usize>,
}

impl Blame {
    /// The commit line `line` (one-based) was last changed in.
    pub fn at(&self, line: usize) -> Option<&Commit> {
        let commit = *self.lines.get(line.checked_sub(1)?)?;
        self.commits.get(commit)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BlameError {
    #[error("git couldn't be run: {0}")]
    NoGit(#[source] io::Error),
    #[error("git blame failed: {0}")]
    Git(String),
}

/// `path` in the clone at `root`: at commit `rev`, or with none, as it is in the working tree.
pub fn blame(root: &Path, rev: Option<&str>, path: &str) -> Result<Blame, BlameError> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off", "blame", "--porcelain"])
        // Reading only: no lock on the index, so an agent committing in the same clone never finds it held.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(rev) = rev {
        command.arg(rev);
    }
    let output = command
        .arg("--")
        .arg(path)
        .output()
        .map_err(BlameError::NoGit)?;
    if !output.status.success() {
        return Err(BlameError::Git(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(parse(&String::from_utf8_lossy(&output.stdout)))
}

/// Reads `git blame --porcelain`: each line is a header naming its commit and where it is now, the commit's details
/// the first time it's named, and the line itself after a tab.
pub fn parse(porcelain: &str) -> Blame {
    let mut blame = Blame::default();
    let mut by_sha: HashMap<String, usize> = HashMap::new();
    let mut current: Option<usize> = None;
    for line in porcelain.lines() {
        if line.starts_with('\t') {
            if let Some(commit) = current {
                blame.lines.push(commit);
            }
            continue;
        }
        let mut words = line.splitn(2, ' ');
        let (key, value) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        if key.len() == 40 && key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            let ix = *by_sha.entry(key.to_string()).or_insert_with(|| {
                blame.commits.push(Commit {
                    sha: key.to_string(),
                    author: String::new(),
                    time: 0,
                    summary: String::new(),
                    uncommitted: key.bytes().all(|byte| byte == b'0'),
                });
                blame.commits.len() - 1
            });
            current = Some(ix);
            continue;
        }
        let Some(commit) = current.and_then(|ix| blame.commits.get_mut(ix)) else {
            continue;
        };
        match key {
            "author" => commit.author = value.to_string(),
            "author-time" => commit.time = value.parse().unwrap_or(0),
            "summary" => commit.summary = value.to_string(),
            _ => {}
        }
    }
    blame
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    const ONE: &str = "1111111111111111111111111111111111111111";
    const TWO: &str = "2222222222222222222222222222222222222222";

    #[test]
    fn each_line_is_put_down_to_the_commit_named_before_it_with_that_commits_details_read_once() {
        let porcelain = format!(
            "{ONE} 1 1 2\nauthor Ada\nauthor-time 100\nsummary Start the pool\nfilename pool.rs\n\tfn a() {{}}\n\
             {ONE} 2 2\n\tfn b() {{}}\n\
             {TWO} 3 3 1\nauthor Grace\nauthor-time 200\nsummary Size it by cores\nprevious {ONE} pool.rs\nfilename pool.rs\n\tfn c() {{}}\n"
        );
        let blame = parse(&porcelain);
        assert_eq!(blame.lines, vec![0, 0, 1]);
        assert_eq!(blame.at(1).unwrap().author, "Ada");
        assert_eq!(blame.at(3).unwrap().summary, "Size it by cores");
        assert_eq!(blame.at(3).unwrap().time, 200);
        assert_eq!(blame.at(4), None);
        assert_eq!(blame.at(0), None);
    }

    #[test]
    fn lines_changed_and_not_committed_are_said_to_be_so() {
        let root: PathBuf =
            std::env::temp_dir().join(format!("redpen-blame-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.com"])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
        };
        git(&["init", "--quiet", "--initial-branch=main"]);
        fs::write(root.join("pool.rs"), "a\nb\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "Start the pool"]);
        fs::write(root.join("pool.rs"), "a\nb changed\n").unwrap();

        let working = blame(&root, None, "pool.rs").unwrap();
        assert_eq!(working.at(1).unwrap().summary, "Start the pool");
        assert_eq!(working.at(1).unwrap().author, "Ada");
        assert!(working.at(2).unwrap().uncommitted);

        let committed = blame(&root, Some("HEAD"), "pool.rs").unwrap();
        assert!(!committed.at(2).unwrap().uncommitted);
        let _ = fs::remove_dir_all(&root);
    }
}
