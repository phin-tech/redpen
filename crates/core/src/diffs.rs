//! Diffs as the changes show them. A Forge's patch has three lines around each change; given the file as it is at
//! the head, [`widen`] fills in the rest so the diff can show more of it on request. [`ignore_whitespace`] leaves out
//! changes that only move whitespace, as `git diff -w` does. [`sections`] splits a patch into its files, and
//! [`fingerprint`] names one file's part, so a file marked Viewed stops being so once its changes change.
//!
//! Each keeps every line's number on both sides, so notes and comments stay on their lines whichever is shown.

/// One file's part of a patch: from its `diff --git` line to the next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section<'a> {
    /// The path it has after the change, or before it for a deleted file, as the diff names it.
    pub path: String,
    pub text: &'a str,
}

/// Splits `patch` into its files, in order. A patch without `diff --git` lines is one file.
pub fn sections(patch: &str) -> Vec<Section<'_>> {
    let mut starts: Vec<usize> = Vec::new();
    let mut at = 0;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            starts.push(at);
        }
        at += line.len();
    }
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    starts
        .iter()
        .enumerate()
        .map(|(ix, &start)| {
            let end = starts.get(ix + 1).copied().unwrap_or(patch.len());
            let text = &patch[start..end];
            Section {
                path: path_of(text),
                text,
            }
        })
        .filter(|section| !section.text.trim().is_empty())
        .collect()
}

/// The path a file's part of a patch names: `+++ b/…`, or `--- a/…` when it's deleted, or the `diff --git` line's.
fn path_of(section: &str) -> String {
    let named = |prefix: &str| {
        section
            .lines()
            .take_while(|line| !line.starts_with("@@"))
            .find_map(|line| line.strip_prefix(prefix))
            .map(|path| path.trim_end_matches('\r'))
            .filter(|path| *path != "/dev/null")
            .map(|path| {
                path.strip_prefix("a/")
                    .or_else(|| path.strip_prefix("b/"))
                    .unwrap_or(path)
                    .to_string()
            })
    };
    named("+++ ")
        .or_else(|| named("--- "))
        .or_else(|| {
            let first = section.lines().next()?;
            let rest = first.strip_prefix("diff --git ")?;
            Some(rest.rsplit_once(" b/")?.1.to_string())
        })
        .unwrap_or_default()
}

/// A name for `text` that's the same each time it's asked, on any Mac, unlike std's hasher: FNV-1a, in hex.
pub fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// `patch` with each file's hunks joined into one covering the whole file, the unchanged lines between and around
/// them read from the file as it is after the change (`read`, by path), since they're the same on both sides. A file
/// `read` can't give, or that doesn't match the patch, is left as it was, as are added, deleted and binary files.
pub fn widen(patch: &str, read: impl Fn(&str) -> Option<String>) -> String {
    sections(patch)
        .into_iter()
        .map(|section| {
            let whole = section.text.contains("\n@@")
                && !section.text.contains("\n+++ /dev/null")
                && !section.text.contains("\n--- /dev/null");
            whole
                .then(|| read(&section.path))
                .flatten()
                .and_then(|after| widen_file(section.text, &after))
                .unwrap_or_else(|| section.text.to_string())
        })
        .collect()
}

/// A hunk's start on each side, where its first line is, and its lines.
struct Hunk<'a> {
    old: usize,
    new: usize,
    header: &'a str,
    body: Vec<&'a str>,
}

/// Splits a file's part of a patch into the lines before its first hunk and its hunks. None if a hunk's `@@` line
/// can't be read.
fn hunks(section: &str) -> Option<(Vec<&str>, Vec<Hunk<'_>>)> {
    let mut head = Vec::new();
    let mut hunks: Vec<Hunk> = Vec::new();
    for line in section.lines() {
        if line.starts_with("@@") {
            let (old, new) = starts(line)?;
            hunks.push(Hunk {
                old,
                new,
                header: line,
                body: Vec::new(),
            });
        } else if let Some(hunk) = hunks.last_mut() {
            hunk.body.push(line);
        } else {
            head.push(line);
        }
    }
    Some((head, hunks))
}

/// Where a hunk's lines start on each side, from `@@ -a,b +c,d @@`. A side with no lines names the line before
/// them, so the next is one on.
fn starts(header: &str) -> Option<(usize, usize)> {
    let mut fields = header.split_whitespace().skip(1);
    let side = |field: &str, sign: char| -> Option<usize> {
        let field = field.strip_prefix(sign)?;
        let (start, count) = match field.split_once(',') {
            Some((start, count)) => (start.parse::<usize>().ok()?, count.parse::<usize>().ok()?),
            None => (field.parse().ok()?, 1),
        };
        Some(if count == 0 { start + 1 } else { start })
    };
    let old = side(fields.next()?, '-')?;
    let new = side(fields.next()?, '+')?;
    Some((old, new))
}

/// One file's part of a patch as a single hunk over the whole of `after`, the file as it is after the change. None
/// if they disagree: a line the patch has as unchanged or added that isn't in `after` where it says.
fn widen_file(section: &str, after: &str) -> Option<String> {
    let (head, hunks) = hunks(section)?;
    let ends_newline = after.ends_with('\n');
    let lines: Vec<&str> = after
        .strip_suffix('\n')
        .unwrap_or(after)
        .split('\n')
        .collect();
    let lines = if after.is_empty() { vec![] } else { lines };
    let line = |number: usize| lines.get(number.checked_sub(1)?).copied();
    let mut body: Vec<String> = Vec::new();
    let (mut old, mut new) = (1, 1);
    for hunk in &hunks {
        let gap = hunk.new.checked_sub(new)?;
        if hunk.old.checked_sub(old)? != gap {
            return None;
        }
        for number in new..hunk.new {
            body.push(format!(" {}", line(number)?));
        }
        old += gap;
        new += gap;
        for said in &hunk.body {
            match said.chars().next() {
                Some('-') => old += 1,
                Some('+') => {
                    if line(new)? != &said[1..] {
                        return None;
                    }
                    new += 1;
                }
                Some('\\') => {}
                // Some tools leave an unchanged empty line without its space.
                Some(' ') | None => {
                    if line(new)? != said.get(1..).unwrap_or("") {
                        return None;
                    }
                    old += 1;
                    new += 1;
                }
                Some(_) => return None,
            }
            body.push((*said).to_string());
        }
    }
    let rest = new..=lines.len();
    let reaches_end = !rest.is_empty();
    for number in rest {
        body.push(format!(" {}", line(number)?));
        old += 1;
        new += 1;
    }
    if reaches_end && !ends_newline {
        body.push("\\ No newline at end of file".to_string());
    }
    let mut text = String::new();
    for line in head {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&format!("@@ -1,{} +1,{} @@\n", old - 1, new - 1));
    for line in body {
        text.push_str(&line);
        text.push('\n');
    }
    Some(text)
}

/// The most removed lines times added lines in a run that [`ignore_whitespace`] compares, so a huge rewrite isn't
/// compared line against line.
const COMPARED_MOST: usize = 250_000;

/// `patch` with changes that only add, remove or move whitespace shown as unchanged lines, as `git diff -w` would,
/// and a hunk or file left with no other changes left out. Line numbers stay as they were.
pub fn ignore_whitespace(patch: &str) -> String {
    sections(patch)
        .into_iter()
        .filter_map(|section| {
            let Some((head, hunks)) = hunks(section.text) else {
                return Some(section.text.to_string());
            };
            if hunks.is_empty() {
                return Some(section.text.to_string());
            }
            let kept: Vec<(&str, Vec<String>)> = hunks
                .iter()
                .map(|hunk| (hunk.header, quiet(&hunk.body)))
                .filter(|(_, body)| {
                    body.iter()
                        .any(|line| line.starts_with('-') || line.starts_with('+'))
                })
                .collect();
            if kept.is_empty() {
                return None;
            }
            let mut text = String::new();
            for line in head {
                text.push_str(line);
                text.push('\n');
            }
            for (header, body) in kept {
                text.push_str(header);
                text.push('\n');
                for line in body {
                    text.push_str(&line);
                    text.push('\n');
                }
            }
            Some(text)
        })
        .collect()
}

/// A hunk's lines with each run of removed and added lines compared ignoring whitespace: a pair the same but for it
/// becomes one unchanged line, as it reads after the change.
fn quiet(body: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let changed = |line: &str| line.starts_with('-') || line.starts_with('+');
        if !changed(body[at]) {
            out.push(body[at].to_string());
            at += 1;
            continue;
        }
        let end = (at..body.len())
            .find(|&ix| !changed(body[ix]))
            .unwrap_or(body.len());
        let run = &body[at..end];
        // A "no newline" marker after the run says which side it belongs to, which pairing would lose.
        let marked = body.get(end).is_some_and(|line| line.starts_with('\\'));
        let removed: Vec<&str> = run.iter().copied().filter(|l| l.starts_with('-')).collect();
        let added: Vec<&str> = run.iter().copied().filter(|l| l.starts_with('+')).collect();
        if marked
            || removed.is_empty()
            || added.is_empty()
            || removed.len() * added.len() > COMPARED_MOST
        {
            out.extend(run.iter().map(|line| line.to_string()));
        } else {
            out.extend(paired(&removed, &added));
        }
        at = end;
    }
    out
}

/// Removed and added lines in the order a diff shows them, with the longest run that's the same but for whitespace
/// kept as unchanged lines between them.
fn paired(removed: &[&str], added: &[&str]) -> Vec<String> {
    let bare =
        |line: &str| -> String { line[1..].chars().filter(|c| !c.is_whitespace()).collect() };
    let (old, new): (Vec<String>, Vec<String>) = (
        removed.iter().map(|l| bare(l)).collect(),
        added.iter().map(|l| bare(l)).collect(),
    );
    // Longest common run from each pair of positions to the end.
    let mut longest = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            longest[i][j] = if old[i] == new[j] {
                longest[i + 1][j + 1] + 1
            } else {
                longest[i + 1][j].max(longest[i][j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    // Removed lines go before added ones between unchanged lines, as git shows them.
    let (mut minus, mut plus) = (Vec::new(), Vec::new());
    let flush = |out: &mut Vec<String>, minus: &mut Vec<String>, plus: &mut Vec<String>| {
        out.append(minus);
        out.append(plus);
    };
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            flush(&mut out, &mut minus, &mut plus);
            out.push(format!(" {}", &added[j][1..]));
            i += 1;
            j += 1;
        } else if j == new.len() || (i < old.len() && longest[i + 1][j] >= longest[i][j + 1]) {
            minus.push(removed[i].to_string());
            i += 1;
        } else {
            plus.push(added[j].to_string());
            j += 1;
        }
    }
    flush(&mut out, &mut minus, &mut plus);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "\
diff --git a/src/pool.rs b/src/pool.rs
index 1111111..2222222 100644
--- a/src/pool.rs
+++ b/src/pool.rs
@@ -2,3 +2,3 @@ fn one() {
 two
-three
+THREE
 four
@@ -8,2 +8,3 @@ fn two() {
 eight
+eight and a half
 nine
diff --git a/docs/new.md b/docs/new.md
new file mode 100644
--- /dev/null
+++ b/docs/new.md
@@ -0,0 +1,1 @@
+hello
";

    const AFTER: &str =
        "one\ntwo\nTHREE\nfour\nfive\nsix\nseven\neight\neight and a half\nnine\nten\n";

    #[test]
    fn a_patch_is_split_into_its_files_by_path() {
        let found: Vec<String> = sections(PATCH).into_iter().map(|s| s.path).collect();
        assert_eq!(found, ["src/pool.rs", "docs/new.md"]);
    }

    #[test]
    fn a_files_fingerprint_changes_only_when_its_part_of_the_patch_does() {
        let parts = sections(PATCH);
        assert_eq!(fingerprint(parts[0].text), fingerprint(parts[0].text));
        assert_ne!(fingerprint(parts[0].text), fingerprint(parts[1].text));
    }

    #[test]
    fn widening_fills_in_the_whole_file_around_the_changes() {
        let wide = widen(PATCH, |path| {
            (path == "src/pool.rs").then(|| AFTER.to_string())
        });
        insta::assert_snapshot!(wide);
    }

    #[test]
    fn widening_leaves_a_file_alone_when_its_head_disagrees_with_the_patch() {
        let wide = widen(PATCH, |_| Some("something else entirely\n".to_string()));
        assert_eq!(wide, PATCH);
    }

    #[test]
    fn whitespace_only_changes_are_shown_as_unchanged_lines() {
        let patch = "\
diff --git a/a.rs b/a.rs
--- a/a.rs
+++ b/a.rs
@@ -1,4 +1,4 @@
 fn a() {
-  let x = 1;
-  let y = 2;
+    let x = 1;
+    let y = 3;
 }
diff --git a/b.rs b/b.rs
--- a/b.rs
+++ b/b.rs
@@ -1,1 +1,1 @@
-b( )
+b()
";
        insta::assert_snapshot!(ignore_whitespace(patch));
    }
}
