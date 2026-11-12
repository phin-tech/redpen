//! Where a name is defined in a repository's files, for an Agent asking "where is this defined?": each function,
//! method, type or module of that name, found by parsing the files with tree-sitter and its grammars' tags queries,
//! the ones GitHub's code navigation uses. Unlike a search, it skips the name's every use and finds only definitions.
//!
//! Only files that mention the name are parsed, found first as ripgrep would find the word, so asking costs little
//! more than a search however big the repository is.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use grep_regex::RegexMatcherBuilder;
use grep_searcher::SearcherBuilder;
use grep_searcher::sinks::Lossy;
use tree_sitter_tags::{TagsConfiguration, TagsContext};

use crate::tree;

/// The languages whose definitions are found, as an answer says them.
pub const LANGUAGES: &str = "Rust, Go, Python, JavaScript, TypeScript and Swift";

/// A file bigger than this isn't parsed: it's more likely generated or bundled than written, and slow to parse.
const LARGEST: u64 = 2 * 1024 * 1024;

/// A line longer than this is cut, as in a search.
const LONGEST_LINE: usize = 200;

/// A grammar with a tags query, and the files it reads.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Grammar {
    Rust,
    Go,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Swift,
}

impl Grammar {
    fn of(path: &str) -> Option<Grammar> {
        let extension = path.rsplit_once('.')?.1;
        Some(match extension {
            "rs" => Grammar::Rust,
            "go" => Grammar::Go,
            "py" | "pyi" => Grammar::Python,
            "js" | "jsx" | "mjs" | "cjs" => Grammar::JavaScript,
            "ts" | "mts" | "cts" => Grammar::TypeScript,
            "tsx" => Grammar::Tsx,
            "swift" => Grammar::Swift,
            _ => return None,
        })
    }

    fn configuration(self) -> Option<TagsConfiguration> {
        // TypeScript's query has only what TypeScript adds; its grammar is JavaScript's and more, so JavaScript's
        // query finds the rest.
        let typescript = || {
            format!(
                "{}\n{}",
                tree_sitter_javascript::TAGS_QUERY,
                tree_sitter_typescript::TAGS_QUERY
            )
        };
        let (language, query) = match self {
            Grammar::Rust => (
                tree_sitter_rust::LANGUAGE.into(),
                tree_sitter_rust::TAGS_QUERY.to_string(),
            ),
            Grammar::Go => (
                tree_sitter_go::LANGUAGE.into(),
                tree_sitter_go::TAGS_QUERY.to_string(),
            ),
            Grammar::Python => (
                tree_sitter_python::LANGUAGE.into(),
                tree_sitter_python::TAGS_QUERY.to_string(),
            ),
            Grammar::JavaScript => (
                tree_sitter_javascript::LANGUAGE.into(),
                tree_sitter_javascript::TAGS_QUERY.to_string(),
            ),
            Grammar::TypeScript => (
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                typescript(),
            ),
            Grammar::Tsx => (tree_sitter_typescript::LANGUAGE_TSX.into(), typescript()),
            Grammar::Swift => (
                tree_sitter_swift::LANGUAGE.into(),
                tree_sitter_swift::TAGS_QUERY.to_string(),
            ),
        };
        TagsConfiguration::new(language, &query, "").ok()
    }
}

/// One definition of a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub path: String,
    /// From 1.
    pub line: usize,
    /// As the tags query says it: `function`, `method`, `class`, `interface`, `module`, `macro`…
    pub kind: String,
    /// The line it starts on, trimmed.
    pub text: String,
}

/// What was found: up to the most asked for, and how many more.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Defined {
    pub found: Vec<Definition>,
    pub more: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum DefinitionsError {
    #[error("{0} isn't a name a definition could have")]
    Name(String),
}

/// Where `name` is defined in the files under `root` whose path contains `within`; up to `most` places. A name
/// written with its owner, `Pool::lease` or `pool.lease`, is looked for by its last part.
pub fn definitions(
    root: &Path,
    name: &str,
    within: Option<&str>,
    most: usize,
) -> Result<Defined, DefinitionsError> {
    let name = name.rsplit(['.', ':']).next().unwrap_or(name).trim();
    let matcher = RegexMatcherBuilder::new()
        .fixed_strings(true)
        .word(true)
        .build(name)
        .ok()
        .filter(|_| !name.is_empty() && !name.contains(char::is_whitespace))
        .ok_or_else(|| DefinitionsError::Name(name.to_string()))?;
    let mut searcher = SearcherBuilder::new().max_matches(Some(1)).build();
    let mut configurations: HashMap<Grammar, Option<TagsConfiguration>> = HashMap::new();
    let mut context = TagsContext::new();
    let mut defined = Defined::default();
    for path in tree::files(root, within) {
        let Some(grammar) = Grammar::of(&path) else {
            continue;
        };
        let file = root.join(&path);
        if fs::metadata(&file).map_or(true, |data| data.len() > LARGEST) {
            continue;
        }
        let mut mentioned = false;
        let _ = searcher.search_path(
            &matcher,
            &file,
            Lossy(|_, _| {
                mentioned = true;
                Ok(false)
            }),
        );
        if !mentioned {
            continue;
        }
        let Some(configuration) = configurations
            .entry(grammar)
            .or_insert_with(|| grammar.configuration())
        else {
            continue;
        };
        let Ok(source) = fs::read(&file) else {
            continue;
        };
        let Ok((tags, _)) = context.generate_tags(configuration, &source, None) else {
            continue;
        };
        for tag in tags.flatten() {
            if !tag.is_definition || source.get(tag.name_range.clone()) != Some(name.as_bytes()) {
                continue;
            }
            if defined.found.len() >= most {
                defined.more += 1;
                continue;
            }
            let text = String::from_utf8_lossy(&source[tag.line_range.clone()]);
            defined.found.push(Definition {
                path: path.clone(),
                line: tag.span.start.row + 1,
                kind: configuration
                    .syntax_type_name(tag.syntax_type_id)
                    .to_string(),
                text: match text.char_indices().nth(LONGEST_LINE) {
                    Some((at, _)) => format!("{}…", &text[..at]),
                    None => text.into_owned(),
                },
            });
        }
    }
    Ok(defined)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::{Defined, DefinitionsError, Grammar, definitions};

    fn folder(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("redpen-definitions-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("web")).unwrap();
        fs::write(
            root.join("src/pool.rs"),
            "pub struct Pool;\n\nimpl Pool {\n    pub fn lease(&self) {}\n}\n\npub fn run(pool: &Pool) {\n    pool.lease();\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("web/pool.ts"),
            "export class Pool {\n  lease(): void {}\n}\n\nexport function lease(pool: Pool) {\n  pool.lease();\n}\n",
        )
        .unwrap();
        fs::write(root.join("pool.py"), "def lease():\n    pass\n\nlease()\n").unwrap();
        fs::write(root.join("README.md"), "Call `lease` to lease.\n").unwrap();
        root
    }

    fn said(defined: &Defined) -> String {
        defined
            .found
            .iter()
            .map(|found| {
                format!(
                    "{}:{} {} {}",
                    found.path, found.line, found.kind, found.text
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn every_grammar_with_a_tags_query_reads_it() {
        for grammar in [
            Grammar::Rust,
            Grammar::Go,
            Grammar::Python,
            Grammar::JavaScript,
            Grammar::TypeScript,
            Grammar::Tsx,
            Grammar::Swift,
        ] {
            assert!(grammar.configuration().is_some());
        }
    }

    #[test]
    fn a_name_is_found_where_its_defined_in_each_language_and_not_where_its_used() {
        let root = folder("lease");
        insta::assert_snapshot!(said(&definitions(&root, "lease", None, 50).unwrap()), @"
        pool.py:1 function def lease():
        src/pool.rs:4 method pub fn lease(&self) {}
        web/pool.ts:2 method lease(): void {}
        web/pool.ts:5 function export function lease(pool: Pool) {
        ");
        insta::assert_snapshot!(said(&definitions(&root, "Pool::lease", Some("src/"), 50).unwrap()), @"src/pool.rs:4 method pub fn lease(&self) {}");
    }

    #[test]
    fn definitions_stop_at_the_most_asked_for_and_count_the_rest() {
        let root = folder("most");
        let defined = definitions(&root, "Pool", None, 1).unwrap();
        assert_eq!(defined.found.len(), 1);
        assert_eq!(defined.more, 1);
    }

    #[test]
    fn a_name_with_spaces_in_it_isnt_one() {
        let root = folder("spaces");
        assert!(matches!(
            definitions(&root, "lease pool", None, 10),
            Err(DefinitionsError::Name(_))
        ));
    }
}
