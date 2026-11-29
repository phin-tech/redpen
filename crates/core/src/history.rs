//! A clone's commits for the Log, as JetBrains' Git Log shows them: newest first, with the branches drawn beside them
//! as a graph, filtered by author, words in the message or a path, and each commit's changes on demand.
//!
//! The commits are read with `git log` a page at a time, in topological order, so a commit always comes after every
//! commit made on it and the graph's lanes can be laid out row by row as they're read (`graph`).

use std::io;
use std::path::Path;
use std::process::Command;

/// One commit in the Log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub sha: String,
    /// The commits it was made on: none for a first commit, two or more for a merge.
    pub parents: Vec<String>,
    pub author: String,
    /// When it was authored, in seconds since 1970.
    pub time: i64,
    /// Its message's first line.
    pub subject: String,
    /// Branches and tags pointing at it, as `git log` decorates it: `HEAD -> main`, `origin/main`, `tag: v1`.
    pub refs: Vec<String>,
}

/// What the Log is narrowed to; empty, everything.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filter {
    /// Commits by an author whose name or address has this in it.
    pub author: String,
    /// Commits whose message has this in it, in any case.
    pub text: String,
    /// Commits that change this path, a file or a folder.
    pub path: String,
}

impl Filter {
    /// Reads the Log's filter box: `author:` and `path:` words, and the rest words to find in the message.
    pub fn read(text: &str) -> Filter {
        let mut filter = Filter::default();
        let mut words = Vec::new();
        for word in text.split_whitespace() {
            if let Some(author) = word.strip_prefix("author:") {
                filter.author = author.to_string();
            } else if let Some(path) = word.strip_prefix("path:") {
                filter.path = path.to_string();
            } else {
                words.push(word);
            }
        }
        filter.text = words.join(" ");
        filter
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("git couldn't be run: {0}")]
    NoGit(#[source] io::Error),
    #[error("git {doing} failed: {said}")]
    Git { doing: String, said: String },
}

/// Commits between fields of a record, and records apart.
const FIELD: char = '\u{1f}';
const RECORD: char = '\u{1e}';

/// Up to `limit` commits reachable from `revs` (every branch with none), skipping the first `skip`, newest first.
pub fn log(
    root: &Path,
    revs: &[&str],
    filter: &Filter,
    skip: usize,
    limit: usize,
) -> Result<Vec<Entry>, HistoryError> {
    let mut args = vec![
        "log".to_string(),
        "--topo-order".to_string(),
        "--decorate=short".to_string(),
        format!("--format=%H{FIELD}%P{FIELD}%an{FIELD}%at{FIELD}%D{FIELD}%s{RECORD}"),
        format!("--skip={skip}"),
        format!("--max-count={limit}"),
    ];
    // Both are words to find, in any case, not patterns.
    if !filter.author.trim().is_empty() || !filter.text.trim().is_empty() {
        args.push("--regexp-ignore-case".to_string());
        args.push("--fixed-strings".to_string());
    }
    if !filter.author.trim().is_empty() {
        args.push(format!("--author={}", filter.author.trim()));
    }
    if !filter.text.trim().is_empty() {
        args.push(format!("--grep={}", filter.text.trim()));
    }
    if revs.is_empty() {
        args.push("--branches".to_string());
        args.push("--remotes".to_string());
        args.push("--tags".to_string());
        args.push("HEAD".to_string());
    } else {
        args.extend(revs.iter().map(|rev| rev.to_string()));
    }
    args.push("--".to_string());
    if !filter.path.trim().is_empty() {
        args.push(filter.path.trim().to_string());
    }
    let text = git(root, &args)?;
    Ok(parse(&text))
}

/// Reads what [`log`]'s format writes.
pub fn parse(text: &str) -> Vec<Entry> {
    text.split(RECORD)
        .filter_map(|record| {
            let record = record.trim_start_matches('\n');
            if record.is_empty() {
                return None;
            }
            let mut fields = record.split(FIELD);
            let sha = fields.next()?.to_string();
            let parents = fields
                .next()?
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let author = fields.next()?.to_string();
            let time = fields.next()?.parse().unwrap_or(0);
            let refs = fields
                .next()?
                .split(", ")
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect();
            let subject = fields.next().unwrap_or("").to_string();
            Some(Entry {
                sha,
                parents,
                author,
                time,
                subject,
                refs,
            })
        })
        .collect()
}

/// A commit's changes as a unified diff, a merge's against its first parent, as JetBrains shows a merge by default.
pub fn changes(root: &Path, sha: &str) -> Result<String, HistoryError> {
    git(
        root,
        &[
            "show",
            "--format=",
            "--patch",
            "--no-color",
            "--no-ext-diff",
            "--find-renames",
            "--diff-merges=first-parent",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            sha,
        ]
        .map(str::to_string),
    )
}

/// A commit's whole message.
pub fn message(root: &Path, sha: &str) -> Result<String, HistoryError> {
    git(
        root,
        &["show", "--no-patch", "--format=%B", sha].map(str::to_string),
    )
    .map(|text| text.trim_end().to_string())
}

fn git(root: &Path, args: &[String]) -> Result<String, HistoryError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off", "-c", "log.showSignature=false"])
        .args(args)
        // Reading only: no lock on the index, so an agent committing in the same clone never finds it held.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(HistoryError::NoGit)?;
    if !output.status.success() {
        return Err(HistoryError::Git {
            doing: args.first().cloned().unwrap_or_default(),
            said: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// How one row of the graph is drawn: lanes are columns, numbered from the left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRow {
    /// The lane the commit is in.
    pub lane: usize,
    /// Lanes running past the commit, top to bottom, not touching it.
    pub through: Vec<usize>,
    /// Lanes coming down into the commit from above: its own, if a later commit was made on it, and any other
    /// branch made on it that ends here.
    pub into: Vec<usize>,
    /// Lanes leaving the commit downwards, to its parents.
    pub out: Vec<usize>,
    /// How many lanes the row is wide.
    pub width: usize,
}

/// Lays out the graph for `entries`, newest first in topological order, a row for each.
pub fn graph(entries: &[Entry]) -> Vec<GraphRow> {
    // Each lane waits for the commit it leads down to.
    let mut lanes: Vec<Option<&str>> = Vec::new();
    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        let waiting: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, sha)| **sha == Some(entry.sha.as_str()))
            .map(|(ix, _)| ix)
            .collect();
        let lane = match waiting.first() {
            Some(&lane) => lane,
            None => free(&mut lanes),
        };
        for &ix in &waiting {
            lanes[ix] = None;
        }
        let through: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(ix, sha)| sha.is_some() && *ix != lane)
            .map(|(ix, _)| ix)
            .collect();

        let mut out = Vec::new();
        for (n, parent) in entry.parents.iter().enumerate() {
            let parent = parent.as_str();
            // A parent another lane already waits for is joined there; the first parent carries on in this lane.
            let joined = lanes.iter().position(|sha| *sha == Some(parent));
            let to = match joined {
                Some(ix) => ix,
                None if n == 0 => {
                    lanes[lane] = Some(parent);
                    lane
                }
                None => {
                    let ix = free(&mut lanes);
                    lanes[ix] = Some(parent);
                    ix
                }
            };
            if !out.contains(&to) {
                out.push(to);
            }
        }
        while lanes.last() == Some(&None) {
            lanes.pop();
        }
        let width = waiting
            .iter()
            .chain(&through)
            .chain(&out)
            .chain(std::iter::once(&lane))
            .max()
            .map_or(1, |widest| widest + 1);
        rows.push(GraphRow {
            lane,
            through,
            into: waiting,
            out,
            width,
        });
    }
    rows
}

/// The leftmost lane free, made if none is.
fn free(lanes: &mut Vec<Option<&str>>) -> usize {
    match lanes.iter().position(Option::is_none) {
        Some(ix) => ix,
        None => {
            lanes.push(None);
            lanes.len() - 1
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    fn entry(sha: &str, parents: &[&str]) -> Entry {
        Entry {
            sha: sha.to_string(),
            parents: parents.iter().map(|parent| parent.to_string()).collect(),
            author: String::new(),
            time: 0,
            subject: sha.to_string(),
            refs: Vec::new(),
        }
    }

    /// The graph as text, a row a line: `*` the commit, `|` a lane running past, then where lanes came from and go.
    fn drawn(entries: &[Entry]) -> String {
        let mut text = String::new();
        for (entry, row) in entries.iter().zip(graph(entries)) {
            let cells: String = (0..row.width)
                .map(|ix| {
                    if ix == row.lane {
                        '*'
                    } else if row.through.contains(&ix) {
                        '|'
                    } else {
                        ' '
                    }
                })
                .collect();
            writeln!(
                text,
                "{cells:<4} {}  in {:?} out {:?}",
                entry.subject, row.into, row.out
            )
            .unwrap();
        }
        text
    }

    #[test]
    fn a_branch_merged_back_runs_beside_the_line_it_left_until_they_meet() {
        // m merges f2 into b; f1 and f2 are the branch, made on a, which b was too.
        let entries = [
            entry("m", &["b", "f2"]),
            entry("f2", &["f1"]),
            entry("b", &["a"]),
            entry("f1", &["a"]),
            entry("a", &[]),
        ];
        insta::assert_snapshot!(drawn(&entries), @r"
        *    m  in [] out [0, 1]
        |*   f2  in [1] out [1]
        *|   b  in [0] out [0]
        |*   f1  in [1] out [0]
        *    a  in [0] out []
        ");
    }

    #[test]
    fn two_branches_from_one_commit_take_a_lane_each_and_the_first_free_one_is_reused() {
        let entries = [
            entry("x", &["a"]),
            entry("y", &["a"]),
            entry("a", &["root"]),
            entry("z", &["root"]),
            entry("root", &[]),
        ];
        insta::assert_snapshot!(drawn(&entries), @r"
        *    x  in [] out [0]
        |*   y  in [] out [0]
        *    a  in [0] out [0]
        |*   z  in [] out [0]
        *    root  in [0] out []
        ");
    }

    #[test]
    fn the_filter_box_reads_author_and_path_words_and_the_rest_as_words_to_find() {
        assert_eq!(
            Filter::read("size the pool author:ada path:src/net"),
            Filter {
                author: "ada".to_string(),
                text: "size the pool".to_string(),
                path: "src/net".to_string(),
            }
        );
        assert_eq!(Filter::read("  "), Filter::default());
    }

    #[test]
    fn a_commit_is_read_with_its_parents_refs_and_subject() {
        let text = format!(
            "abc{FIELD}p1 p2{FIELD}Ada{FIELD}100{FIELD}HEAD -> main, origin/main, tag: v1{FIELD}Merge the pool{RECORD}\n\
             p1{FIELD}{FIELD}Grace{FIELD}50{FIELD}{FIELD}Start{RECORD}\n"
        );
        let entries = parse(&text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].parents, vec!["p1", "p2"]);
        assert_eq!(
            entries[0].refs,
            vec!["HEAD -> main", "origin/main", "tag: v1"]
        );
        assert_eq!(entries[0].subject, "Merge the pool");
        assert!(entries[1].parents.is_empty());
        assert!(entries[1].refs.is_empty());
    }

    #[test]
    fn the_log_pages_newest_first_and_narrows_to_an_author_words_or_a_path() {
        let root: PathBuf =
            std::env::temp_dir().join(format!("redpen-history-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        let git = |args: &[&str], who: &str| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&root)
                .args([
                    "-c",
                    &format!("user.name={who}"),
                    "-c",
                    "user.email=x@example.com",
                ])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
        };
        git(&["init", "--quiet", "--initial-branch=main"], "Ada");
        for (n, (file, who, message)) in [
            ("README", "Ada", "Start"),
            ("src/pool.rs", "Grace", "Add the pool"),
            ("README", "Ada", "Say how to size the pool"),
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(root.join(file), format!("{n}\n")).unwrap();
            git(&["add", "-A"], who);
            git(&["commit", "-qm", message], who);
        }

        let all = log(&root, &[], &Filter::default(), 0, 10).unwrap();
        let subjects: Vec<&str> = all.iter().map(|entry| entry.subject.as_str()).collect();
        assert_eq!(
            subjects,
            ["Say how to size the pool", "Add the pool", "Start"]
        );
        assert!(all[0].refs.iter().any(|name| name == "HEAD -> main"));

        let page = log(&root, &[], &Filter::default(), 1, 1).unwrap();
        assert_eq!(page[0].subject, "Add the pool");

        let by = |filter: Filter| -> Vec<String> {
            log(&root, &[], &filter, 0, 10)
                .unwrap()
                .into_iter()
                .map(|entry| entry.subject)
                .collect()
        };
        let grace = Filter {
            author: "grace".to_string(),
            ..Filter::default()
        };
        assert_eq!(by(grace), ["Add the pool"]);
        let words = Filter {
            text: "POOL".to_string(),
            ..Filter::default()
        };
        assert_eq!(by(words), ["Say how to size the pool", "Add the pool"]);
        let path = Filter {
            path: "src".to_string(),
            ..Filter::default()
        };
        assert_eq!(by(path), ["Add the pool"]);

        let changes = changes(&root, &all[1].sha).unwrap();
        assert!(changes.contains("+++ b/src/pool.rs"));
        let _ = fs::remove_dir_all(&root);
    }
}
