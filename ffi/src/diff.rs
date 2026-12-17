//! A patch as rows a native table can draw: each line with its numbers and its syntax colours.

use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

use redpen_core::diffs;
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

#[derive(Debug, Clone, uniffi::Record)]
pub struct DiffFile {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LineKind {
    Hunk,
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
    pub spans: Vec<Span>,
}

/// A run of one syntax colour, counted in UTF-16 units as `NSAttributedString` counts.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct Span {
    pub start: u32,
    pub length: u32,
    pub kind: SpanKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SpanKind {
    Keyword,
    String,
    Comment,
    Type,
    Function,
    Constant,
    Attribute,
    /// A field, a key in a table or an object.
    Property,
    /// A Markdown heading.
    Heading,
}

/// The captures asked of every grammar, each with the colour it's drawn in. A capture takes the longest name here that
/// it starts with, so `string.special.key` is a property while `string.special` is a string.
const CAPTURES: [(&str, SpanKind); 21] = [
    ("keyword", SpanKind::Keyword),
    ("variable.builtin", SpanKind::Keyword),
    ("string", SpanKind::String),
    ("text.literal", SpanKind::String),
    ("comment", SpanKind::Comment),
    ("type", SpanKind::Type),
    ("constructor", SpanKind::Type),
    ("tag", SpanKind::Type),
    ("function", SpanKind::Function),
    ("text.uri", SpanKind::Function),
    ("text.reference", SpanKind::Function),
    ("constant", SpanKind::Constant),
    ("escape", SpanKind::Constant),
    ("number", SpanKind::Constant),
    ("boolean", SpanKind::Constant),
    ("attribute", SpanKind::Attribute),
    ("label", SpanKind::Attribute),
    ("property", SpanKind::Property),
    ("string.special.key", SpanKind::Property),
    ("variable.member", SpanKind::Property),
    ("text.title", SpanKind::Heading),
];

/// The languages coloured, each told by its file's extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    Rust,
    Swift,
    Go,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Toml,
    Json,
    Yaml,
    Markdown,
    Bash,
}

impl Language {
    const ALL: [Language; 12] = [
        Language::Rust,
        Language::Swift,
        Language::Go,
        Language::Python,
        Language::JavaScript,
        Language::TypeScript,
        Language::Tsx,
        Language::Toml,
        Language::Json,
        Language::Yaml,
        Language::Markdown,
        Language::Bash,
    ];

    fn of(path: &str) -> Option<Language> {
        let name = path.rsplit('/').next().unwrap_or(path);
        if name == "Cargo.lock" {
            return Some(Language::Toml);
        }
        let (_, extension) = name.rsplit_once('.')?;
        Some(match extension.to_ascii_lowercase().as_str() {
            "rs" => Language::Rust,
            "swift" => Language::Swift,
            "go" => Language::Go,
            "py" | "pyi" => Language::Python,
            "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
            "ts" | "mts" | "cts" => Language::TypeScript,
            "tsx" => Language::Tsx,
            "toml" => Language::Toml,
            "json" | "jsonc" => Language::Json,
            "yaml" | "yml" => Language::Yaml,
            "md" | "markdown" => Language::Markdown,
            "sh" | "bash" | "zsh" => Language::Bash,
            _ => return None,
        })
    }

    /// The grammar, its name, and its highlight query. Where two patterns match the same node the later one wins, so
    /// TypeScript's query, which holds only what it adds to JavaScript's, comes after it.
    fn grammar(self) -> (tree_sitter_language::LanguageFn, &'static str, String) {
        use tree_sitter_javascript as js;
        use tree_sitter_typescript as ts;
        match self {
            Language::Rust => (
                tree_sitter_rust::LANGUAGE,
                "rust",
                tree_sitter_rust::HIGHLIGHTS_QUERY.into(),
            ),
            Language::Swift => (
                tree_sitter_swift::LANGUAGE,
                "swift",
                tree_sitter_swift::HIGHLIGHTS_QUERY.into(),
            ),
            Language::Go => (
                tree_sitter_go::LANGUAGE,
                "go",
                tree_sitter_go::HIGHLIGHTS_QUERY.into(),
            ),
            Language::Python => (
                tree_sitter_python::LANGUAGE,
                "python",
                tree_sitter_python::HIGHLIGHTS_QUERY.into(),
            ),
            Language::JavaScript => (
                js::LANGUAGE,
                "javascript",
                [js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY].join("\n"),
            ),
            Language::TypeScript => (
                ts::LANGUAGE_TYPESCRIPT,
                "typescript",
                [js::HIGHLIGHT_QUERY, ts::HIGHLIGHTS_QUERY].join("\n"),
            ),
            Language::Tsx => (
                ts::LANGUAGE_TSX,
                "tsx",
                [
                    js::HIGHLIGHT_QUERY,
                    js::JSX_HIGHLIGHT_QUERY,
                    ts::HIGHLIGHTS_QUERY,
                ]
                .join("\n"),
            ),
            Language::Toml => (
                tree_sitter_toml_ng::LANGUAGE,
                "toml",
                tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into(),
            ),
            // JSON's own query colours a key as a string after colouring it as a key, and the later pattern wins.
            Language::Json => (
                tree_sitter_json::LANGUAGE,
                "json",
                [
                    tree_sitter_json::HIGHLIGHTS_QUERY,
                    "(pair key: (_) @property)",
                ]
                .join("\n"),
            ),
            Language::Yaml => (
                tree_sitter_yaml::LANGUAGE,
                "yaml",
                tree_sitter_yaml::HIGHLIGHTS_QUERY.into(),
            ),
            Language::Markdown => (
                tree_sitter_md::LANGUAGE,
                "markdown",
                tree_sitter_md::HIGHLIGHT_QUERY_BLOCK.into(),
            ),
            Language::Bash => (
                tree_sitter_bash::LANGUAGE,
                "bash",
                tree_sitter_bash::HIGHLIGHT_QUERY.into(),
            ),
        }
    }

    /// The language's highlighting, made the first time a diff has one of its files and kept, since compiling a query
    /// takes longer than colouring a file.
    fn config(self) -> Option<&'static HighlightConfiguration> {
        static MADE: [OnceLock<Option<HighlightConfiguration>>; Language::ALL.len()] =
            [const { OnceLock::new() }; Language::ALL.len()];
        let at = Language::ALL
            .iter()
            .position(|&language| language == self)?;
        MADE[at]
            .get_or_init(|| {
                let (grammar, name, query) = self.grammar();
                let mut config =
                    HighlightConfiguration::new(grammar.into(), name, &query, "", "").ok()?;
                config.configure(&CAPTURES.map(|(name, _)| name));
                Some(config)
            })
            .as_ref()
    }
}

/// The files of `patch`, in order, each as rows. Files are read on every core at once, each by the next thread free,
/// since one large file shouldn't hold up the rest.
#[uniffi::export]
pub fn parse_patch(patch: &str) -> Vec<DiffFile> {
    let sections = diffs::sections(patch);
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(4, |count| count.get())
        .min(sections.len().max(1));
    let mut done: Vec<(usize, DiffFile)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut highlighter = Highlighter::new();
                    let mut made = vec![];
                    loop {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        let Some(section) = sections.get(at) else {
                            break made;
                        };
                        let mut file = file(section.path.clone(), section.text);
                        if let Some(config) = Language::of(&file.path).and_then(Language::config) {
                            highlight(&mut file.lines, config, &mut highlighter);
                        }
                        made.push((at, file));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            // A worker that panicked would lose its files without a word, so its panic carries on here.
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, file)| file).collect()
}

/// `patch` with changes only to whitespace shown as unchanged lines, and a hunk or file left with nothing else left out,
/// for Hide Whitespace. Line numbers stay as they were, so notes keep their places.
#[uniffi::export]
pub fn ignore_whitespace(patch: &str) -> String {
    diffs::ignore_whitespace(patch)
}

fn file(path: String, text: &str) -> DiffFile {
    let mut file = DiffFile {
        path,
        added: 0,
        removed: 0,
        lines: vec![],
    };
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for line in text.lines() {
        if let Some((from, to)) = hunk_starts(line) {
            (old, new, in_hunk) = (from, to, true);
            file.lines.push(row(LineKind::Hunk, None, None, line));
            continue;
        }
        if !in_hunk {
            continue;
        }
        let Some(mark) = line.chars().next() else {
            continue;
        };
        let rest = &line[mark.len_utf8()..];
        match mark {
            '+' => {
                file.added += 1;
                file.lines.push(row(LineKind::Added, None, Some(new), rest));
                new += 1;
            }
            '-' => {
                file.removed += 1;
                file.lines
                    .push(row(LineKind::Removed, Some(old), None, rest));
                old += 1;
            }
            ' ' => {
                file.lines
                    .push(row(LineKind::Context, Some(old), Some(new), rest));
                old += 1;
                new += 1;
            }
            _ => {}
        }
    }
    file
}

/// The first old and new line numbers of a hunk header, `@@ -12,3 +14,4 @@`.
fn hunk_starts(line: &str) -> Option<(u32, u32)> {
    let mut parts = line.strip_prefix("@@ -")?.split_whitespace();
    let start = |part: &str| part.split(',').next()?.parse().ok();
    let old = start(parts.next()?)?;
    let new = start(parts.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

fn row(kind: LineKind, old: Option<u32>, new: Option<u32>, text: &str) -> DiffLine {
    DiffLine {
        kind,
        old,
        new,
        // Tabs are kept, so what's copied from the diff is the code as written; the table draws them as tab stops.
        text: text.to_string(),
        spans: vec![],
    }
}

/// Colours each hunk, reading its two sides apart so removed code doesn't confuse the parse of what replaced it.
fn highlight(
    lines: &mut [DiffLine],
    config: &HighlightConfiguration,
    highlighter: &mut Highlighter,
) {
    for hunk in lines.split_mut(|line| line.kind == LineKind::Hunk) {
        for skipped in [LineKind::Removed, LineKind::Added] {
            let side: Vec<usize> = (0..hunk.len())
                .filter(|&at| hunk[at].kind != skipped)
                .collect();
            let mut source = String::new();
            let mut starts = vec![];
            for &at in &side {
                starts.push(source.len());
                source.push_str(&hunk[at].text);
                source.push('\n');
            }
            let spans = spans(&source, &starts, config, highlighter);
            for (at, spans) in side.into_iter().zip(spans) {
                hunk[at].spans = spans;
            }
        }
    }
}

/// The spans of each line of `source`, whose lines begin at the bytes in `starts`.
fn spans(
    source: &str,
    starts: &[usize],
    config: &HighlightConfiguration,
    highlighter: &mut Highlighter,
) -> Vec<Vec<Span>> {
    let mut found = vec![vec![]; starts.len()];
    let Ok(events) = highlighter.highlight(config, source.as_bytes(), None, |_| None) else {
        return found;
    };
    let mut open: Vec<SpanKind> = vec![];
    for event in events.flatten() {
        match event {
            HighlightEvent::HighlightStart(highlight) => open.push(CAPTURES[highlight.0].1),
            HighlightEvent::HighlightEnd => {
                open.pop();
            }
            HighlightEvent::Source { start, end } => {
                let Some(&kind) = open.last() else { continue };
                let mut line = starts.partition_point(|&at| at <= start).saturating_sub(1);
                while line < starts.len() && starts[line] < end {
                    let line_end = starts.get(line + 1).copied().unwrap_or(source.len()) - 1;
                    let (from, to) = (start.max(starts[line]), end.min(line_end));
                    if from < to {
                        let utf16 = |text: &str| text.encode_utf16().count() as u32;
                        found[line].push(Span {
                            start: utf16(&source[starts[line]..from]),
                            length: utf16(&source[from..to]),
                            kind,
                        });
                    }
                    line += 1;
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::{Language, LineKind, SpanKind, ignore_whitespace, parse_patch};

    /// A patch adding `code` as a new file at `path`.
    fn added(path: &str, code: &str) -> String {
        let lines: Vec<String> = code.lines().map(|line| format!("+{line}")).collect();
        format!(
            "diff --git a/{path} b/{path}\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n{}\n",
            lines.len(),
            lines.join("\n")
        )
    }

    /// The kinds of the spans over each word of `code` added at `path`, in order.
    fn kinds(path: &str, code: &str) -> Vec<(String, SpanKind)> {
        let files = parse_patch(&added(path, code));
        files[0]
            .lines
            .iter()
            .flat_map(|line| {
                let units: Vec<u16> = line.text.encode_utf16().collect();
                line.spans.iter().map(move |span| {
                    let at = span.start as usize;
                    let word = String::from_utf16_lossy(&units[at..at + span.length as usize]);
                    (word, span.kind)
                })
            })
            .collect()
    }

    fn has(path: &str, code: &str, word: &str, kind: SpanKind) {
        let found = kinds(path, code);
        assert!(
            // A query may colour more than the word: TOML's colours a key with the `=` after it.
            found
                .iter()
                .any(|(at, got)| at.starts_with(word) && *got == kind),
            "{word} as {kind:?} in {path}: {found:?}"
        );
    }

    #[test]
    fn every_language_has_highlighting_that_compiles() {
        for language in Language::ALL {
            assert!(language.config().is_some(), "{language:?}");
        }
    }

    #[test]
    fn each_language_is_coloured_by_its_extension() {
        has(
            "a.swift",
            "func go() { let x = \"s\" }",
            "func",
            SpanKind::Keyword,
        );
        has(
            "a.go",
            "package main\nfunc main() {}",
            "package",
            SpanKind::Keyword,
        );
        has(
            "a.py",
            "def run():\n    return 'x'",
            "def",
            SpanKind::Keyword,
        );
        has("a.js", "const a = 'x';", "const", SpanKind::Keyword);
        has(
            "a.jsx",
            "const a = <div className=\"x\" />;",
            "className",
            SpanKind::Attribute,
        );
        has("a.ts", "let a: number = 1;", "number", SpanKind::Type);
        // `readonly` is TypeScript's alone, a keyword only in its query.
        has(
            "a.ts",
            "class A { readonly b = 1 }",
            "readonly",
            SpanKind::Keyword,
        );
        has(
            "a.tsx",
            "const a: string = \"x\";",
            "string",
            SpanKind::Type,
        );
        has(
            "Cargo.toml",
            "[package]\nname = \"x\"",
            "name",
            SpanKind::Property,
        );
        has("Cargo.lock", "version = 3", "version", SpanKind::Property);
        has("a.json", "{\"key\": 1}", "\"key\"", SpanKind::Property);
        has("a.yml", "on: push # why", "# why", SpanKind::Comment);
        has(
            "README.md",
            "# Red Pen\n\nWords.",
            "Red Pen",
            SpanKind::Heading,
        );
        has(
            "run.sh",
            "if true; then echo hi; fi",
            "if",
            SpanKind::Keyword,
        );
        assert!(kinds("notes.txt", "if true then").is_empty());
    }

    #[test]
    fn tabs_are_kept_so_copied_code_is_as_written() {
        let files = parse_patch(&added("main.go", "func main() {\n\treturn\n}"));
        assert_eq!(files[0].lines[2].text, "\treturn");
    }

    #[test]
    fn hiding_whitespace_leaves_out_a_change_only_to_indentation() {
        let patch = "diff --git a/a.rs b/a.rs
--- a/a.rs
+++ b/a.rs
@@ -1,1 +1,1 @@
-fn a() {}
+    fn a() {}
";
        assert!(parse_patch(&ignore_whitespace(patch)).is_empty());
    }

    const PATCH: &str = "diff --git a/src/pool.rs b/src/pool.rs
--- a/src/pool.rs
+++ b/src/pool.rs
@@ -3,2 +3,3 @@ impl Pool {
 // é
-let a = 1;
+let a = \"two\";
+let b = 3;
";

    #[test]
    fn each_line_keeps_its_numbers_on_both_sides() {
        let files = parse_patch(PATCH);
        let numbers: Vec<_> = files[0]
            .lines
            .iter()
            .map(|line| (line.kind, line.old, line.new))
            .collect();
        assert_eq!(
            numbers,
            [
                (LineKind::Hunk, None, None),
                (LineKind::Context, Some(3), Some(3)),
                (LineKind::Removed, Some(4), None),
                (LineKind::Added, None, Some(4)),
                (LineKind::Added, None, Some(5)),
            ]
        );
        assert_eq!((files[0].added, files[0].removed), (2, 1));
    }

    #[test]
    fn syntax_colours_are_counted_as_a_mac_counts_text() {
        let files = parse_patch(PATCH);
        let comment = files[0].lines[1].spans[0];
        assert_eq!(comment.kind, SpanKind::Comment);
        // Four characters, though the é is two bytes.
        assert_eq!((comment.start, comment.length), (0, 4));
        assert!(
            files[0].lines[3]
                .spans
                .iter()
                .any(|span| span.kind == SpanKind::String)
        );
    }
}
