//! A repository's files in a folder, for an Agent to look past the diff: what calls the code that changed, where
//! something is defined, the tests. The folder is a pull request's Repository Copy (`crate::copies`) or the clone of
//! Local Changes, read as it is now, uncommitted and untracked files included.
//!
//! Searching is ripgrep's own libraries in the process, not the `rg` program, which a Mac needn't have: the same
//! regular expressions, and the same files left out (`.gitignore`, `.ignore`, and binary files).

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::Lossy;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::WalkBuilder;

/// A line found longer than this is cut, so one minified file can't fill an agent's context.
const LONGEST_LINE: usize = 300;

#[derive(Debug, thiserror::Error)]
pub enum TreeError {
    #[error("{0} isn't a regular expression ripgrep reads: {1}")]
    Pattern(String, String),
    #[error("{0} isn't a file in the repository")]
    NoFile(String),
    #[error("{0} is outside the repository")]
    Outside(String),
    #[error("{0} is a binary file")]
    Binary(String),
    #[error("couldn't read {0}: {1}")]
    Unreadable(String, #[source] io::Error),
}

/// What a search found: up to the most asked for, and how many more there were.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// `path:line:text`, in the order of the paths.
    pub lines: Vec<String>,
    pub more: usize,
}

/// Every file under `root` that ripgrep would look in, as paths from `root` with `/` between folders, in order.
/// `within` keeps those whose path contains it.
pub fn files(root: &Path, within: Option<&str>) -> Vec<String> {
    walk(root)
        .filter(|path| within.is_none_or(|within| path.contains(within)))
        .collect()
}

/// The lines of files under `root` matching `pattern`, a regular expression as ripgrep reads it, in files whose path
/// contains `within`; up to `most` of them.
pub fn search(
    root: &Path,
    pattern: &str,
    within: Option<&str>,
    ignore_case: bool,
    most: usize,
) -> Result<Found, TreeError> {
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(ignore_case)
        .line_terminator(Some(b'\n'))
        .build(pattern)
        .map_err(|error| TreeError::Pattern(pattern.to_string(), error.to_string()))?;
    let mut searcher = SearcherBuilder::new()
        .line_number(true)
        // As ripgrep does by default: a file with a NUL byte in it is binary, and left out.
        .binary_detection(BinaryDetection::quit(0))
        .build();
    let mut found = Found::default();
    for path in files(root, within) {
        let result = searcher.search_path(
            &matcher,
            root.join(&path),
            Lossy(|number, line| {
                if found.lines.len() < most {
                    found
                        .lines
                        .push(format!("{path}:{number}:{}", cut(line.trim_end())));
                } else {
                    found.more += 1;
                }
                Ok(true)
            }),
        );
        // A file that went away or can't be read while searching is passed over, as ripgrep does.
        let _ = result;
    }
    Ok(found)
}

/// The text of `path`, a path from `root`, which mustn't lead out of it, by `..` or a link.
pub fn read(root: &Path, path: &str) -> Result<String, TreeError> {
    let file = inside(root, path)?;
    let bytes = fs::read(&file).map_err(|error| TreeError::Unreadable(path.to_string(), error))?;
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        return Err(TreeError::Binary(path.to_string()));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Where `path` is under `root`, if it's a file there. A repository may hold a link to anywhere on the Mac, such as
/// `~/.ssh`, so the path is checked after links are followed, not only as it's written.
fn inside(root: &Path, path: &str) -> Result<PathBuf, TreeError> {
    let relative = Path::new(path.trim_start_matches("./"));
    if relative.is_absolute()
        || relative
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(TreeError::Outside(path.to_string()));
    }
    let root = fs::canonicalize(root).map_err(|_| TreeError::NoFile(path.to_string()))?;
    let file =
        fs::canonicalize(root.join(relative)).map_err(|_| TreeError::NoFile(path.to_string()))?;
    if !file.starts_with(&root) {
        return Err(TreeError::Outside(path.to_string()));
    }
    if file.components().any(|part| part.as_os_str() == ".git") {
        return Err(TreeError::NoFile(path.to_string()));
    }
    if !file.is_file() {
        return Err(TreeError::NoFile(path.to_string()));
    }
    Ok(file)
}

/// The files ripgrep would search under `root`, hidden ones among them (`.github`, say), but not git's own.
fn walk(root: &Path) -> impl Iterator<Item = String> {
    let top = root.to_path_buf();
    WalkBuilder::new(root)
        .hidden(false)
        // A Repository Copy isn't a git repository itself, yet its `.gitignore` files still say what's not code.
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .sort_by_file_path(Ord::cmp)
        .build()
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(move |entry| {
            let path = entry.path().strip_prefix(&top).ok()?;
            let parts: Vec<String> = path
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect();
            Some(parts.join("/"))
        })
}

fn cut(line: &str) -> String {
    match line.char_indices().nth(LONGEST_LINE) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::{Found, TreeError, files, read, search};

    /// A folder of files like a small repository's, with an ignored one and a binary one.
    fn folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("redpen-tree-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".github")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join(".gitignore"), "target/\n").unwrap();
        fs::write(
            root.join("src/pool.rs"),
            "pub fn lease() {}\n\nfn run() {\n    lease();\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("src/main.rs"),
            "fn main() {\n    pool::Lease::new();\n}\n",
        )
        .unwrap();
        fs::write(root.join(".github/ci.yml"), "run: cargo test\n").unwrap();
        fs::write(root.join("target/built.rs"), "fn lease() {}\n").unwrap();
        fs::write(root.join("logo.png"), b"\x89PNG\0lease").unwrap();
        root
    }

    #[test]
    fn files_are_listed_as_ripgrep_sees_them_hidden_ones_too_but_not_ignored_ones() {
        let root = folder("files");
        assert_eq!(
            files(&root, None),
            [
                ".github/ci.yml",
                ".gitignore",
                "logo.png",
                "src/main.rs",
                "src/pool.rs"
            ]
        );
        assert_eq!(files(&root, Some("src/")), ["src/main.rs", "src/pool.rs"]);
    }

    #[test]
    fn a_search_finds_lines_by_regular_expression_in_text_files_only() {
        let root = folder("search");
        insta::assert_snapshot!(search(&root, r"lease\(", None, false, 100).unwrap().lines.join("\n"), @"
        src/pool.rs:1:pub fn lease() {}
        src/pool.rs:4:    lease();
        ");
        let any_case = search(&root, "lease", Some("main"), true, 100).unwrap();
        assert_eq!(any_case.lines, ["src/main.rs:2:    pool::Lease::new();"]);
    }

    #[test]
    fn a_search_stops_at_the_most_asked_for_and_counts_the_rest() {
        let root = folder("most");
        let found = search(&root, "lease", None, true, 1).unwrap();
        assert_eq!(
            found,
            Found {
                lines: vec!["src/main.rs:2:    pool::Lease::new();".to_string()],
                more: 2,
            }
        );
    }

    #[test]
    fn a_pattern_that_isnt_a_regular_expression_says_so() {
        let root = folder("pattern");
        assert!(matches!(
            search(&root, "lease(", None, false, 10),
            Err(TreeError::Pattern(..))
        ));
    }

    #[test]
    fn a_file_is_read_but_nothing_outside_the_repository_even_through_a_link() {
        let root = folder("read");
        assert_eq!(
            read(&root, "src/main.rs").unwrap(),
            "fn main() {\n    pool::Lease::new();\n}\n"
        );
        assert!(matches!(
            read(&root, "../read/src/main.rs"),
            Err(TreeError::Outside(_))
        ));
        assert!(matches!(
            read(&root, "/etc/hosts"),
            Err(TreeError::Outside(_))
        ));
        std::os::unix::fs::symlink("/etc/hosts", root.join("hosts")).unwrap();
        assert!(matches!(read(&root, "hosts"), Err(TreeError::Outside(_))));
        assert!(matches!(read(&root, "logo.png"), Err(TreeError::Binary(_))));
        assert!(matches!(read(&root, "src"), Err(TreeError::NoFile(_))));
    }
}
