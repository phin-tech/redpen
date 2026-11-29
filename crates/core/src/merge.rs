//! A conflicted file laid out whole for a three-pane merge, as JetBrains' merge shows it: Current's version on
//! the left, Incoming's on the right, and between them the Result, which is the working file with each conflict
//! still to be decided. Lines are lined up in blocks across the three: what all three agree on, the changes git
//! merged from one side without a conflict, and the conflicts.
//!
//! The working file outside its markers is already merged, so it can't stand in for either side; the sides are
//! the index's stages 2 and 3 (`conflicts::side_texts`), each diffed against the working file with that side's
//! half of every conflict filled in.

use std::ops::Range;

use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::conflicts::ConflictHunk;

/// Which side a change git merged without a conflict came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergedFrom {
    Current,
    Incoming,
    /// Both sides changed these lines alike, or changed lines next to each other.
    Both,
}

/// A run of lines lined up across the three panes. Ranges are zero-based lines of [`Layout`]'s texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// Lines all three have.
    Same {
        current: Range<usize>,
        result: Range<usize>,
        incoming: Range<usize>,
    },
    /// A change one side made that git merged: the Result has it, and the other side has what was there before.
    Merged {
        from: MergedFrom,
        current: Range<usize>,
        result: Range<usize>,
        incoming: Range<usize>,
    },
    /// A conflict, `hunk` being its index among the file's hunks. The Result's lines are whatever it's
    /// resolved to, so they aren't in [`Layout::result`].
    Conflict {
        hunk: usize,
        current: Range<usize>,
        incoming: Range<usize>,
    },
}

/// A conflicted file's three texts, as lines without their endings, and the blocks lining them up.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layout {
    pub current: Vec<String>,
    /// The working file's lines; a conflict's lines, markers and all, are left out of every block.
    pub result: Vec<String>,
    pub incoming: Vec<String>,
    pub blocks: Vec<Block>,
}

impl Layout {
    /// How many changes git merged without a conflict.
    pub fn merged(&self) -> usize {
        self.blocks
            .iter()
            .filter(|block| matches!(block, Block::Merged { .. }))
            .count()
    }

    /// The block holding conflict `hunk`.
    pub fn conflict_block(&self, hunk: usize) -> Option<usize> {
        self.blocks
            .iter()
            .position(|block| matches!(block, Block::Conflict { hunk: h, .. } if *h == hunk))
    }
}

/// One step through the working file: a line outside the conflicts, or a whole conflict.
#[derive(Clone, Copy)]
enum Anchor {
    Line(usize),
    /// A conflict's index among the hunks, and the working line its markers start on.
    Conflict(usize, usize),
}

/// Lays out `working`, whose conflicts are `hunks`, against the two sides' whole texts. A side that couldn't be
/// read is taken to be the working file with that side's half of each conflict, so the view still shows every
/// conflict, only not what git merged from the other side.
pub fn layout(
    working: &str,
    hunks: &[ConflictHunk],
    current: Option<&str>,
    incoming: Option<&str>,
) -> Layout {
    let result: Vec<String> = working.lines().map(str::to_string).collect();
    let mut anchors = Vec::new();
    let mut line = 0;
    let mut sorted: Vec<&ConflictHunk> = hunks.iter().collect();
    sorted.sort_by_key(|hunk| hunk.start_line);
    for hunk in sorted {
        let start = hunk.start_line.saturating_sub(1).min(result.len());
        let end = hunk.end_line.saturating_sub(1).clamp(start, result.len());
        if start < line {
            continue;
        }
        anchors.extend((line..start).map(Anchor::Line));
        anchors.push(Anchor::Conflict(hunk.index, start));
        line = end;
    }
    anchors.extend((line..result.len()).map(Anchor::Line));

    let by_index = |ix: usize| hunks.iter().find(|hunk| hunk.index == ix);
    let ours = Side::lay(&anchors, &result, current, |ix| {
        by_index(ix).map_or("", |hunk| hunk.current.as_str())
    });
    let theirs = Side::lay(&anchors, &result, incoming, |ix| {
        by_index(ix).map_or("", |hunk| hunk.incoming.as_str())
    });

    let mut runs = Runs::default();
    for (ix, anchor) in anchors.iter().enumerate() {
        let (gap_ours, gap_theirs) = (ours.gaps[ix].clone(), theirs.gaps[ix].clone());
        match *anchor {
            Anchor::Line(line) => {
                if !gap_ours.is_empty() || !gap_theirs.is_empty() {
                    runs.changed(gap_ours, line..line, gap_theirs);
                }
                let (span_ours, span_theirs) = (ours.spans[ix].clone(), theirs.spans[ix].clone());
                if span_ours.len() == 1 && span_theirs.len() == 1 {
                    runs.same(span_ours, line..line + 1, span_theirs);
                } else {
                    runs.changed(span_ours, line..line + 1, span_theirs);
                }
            }
            Anchor::Conflict(hunk, at) => {
                if !gap_ours.is_empty() || !gap_theirs.is_empty() {
                    runs.changed(gap_ours, at..at, gap_theirs);
                }
                runs.close();
                runs.blocks.push(Block::Conflict {
                    hunk,
                    current: ours.spans[ix].clone(),
                    incoming: theirs.spans[ix].clone(),
                });
            }
        }
    }
    if !ours.tail.is_empty() || !theirs.tail.is_empty() {
        let end = result.len();
        runs.changed(ours.tail.clone(), end..end, theirs.tail.clone());
    }
    runs.close();
    Layout {
        current: ours.text,
        result,
        incoming: theirs.text,
        blocks: runs.blocks,
    }
}

/// Lines gathered into blocks as they're met: a run the same on all three, or a run that isn't.
#[derive(Default)]
struct Runs {
    blocks: Vec<Block>,
    same: Option<[Range<usize>; 3]>,
    /// The ranges, and whether Current and Incoming each differ from the Result somewhere in them.
    changed: Option<([Range<usize>; 3], bool, bool)>,
}

impl Runs {
    fn same(&mut self, current: Range<usize>, result: Range<usize>, incoming: Range<usize>) {
        self.close_changed();
        match &mut self.same {
            Some(run) => extend(run, [current, result, incoming]),
            None => self.same = Some([current, result, incoming]),
        }
    }

    fn changed(&mut self, current: Range<usize>, result: Range<usize>, incoming: Range<usize>) {
        self.close_same();
        let ours_differ = current.len() != result.len();
        let theirs_differ = incoming.len() != result.len();
        match &mut self.changed {
            Some((run, ours, theirs)) => {
                extend(run, [current, result, incoming]);
                *ours |= ours_differ;
                *theirs |= theirs_differ;
            }
            None => self.changed = Some(([current, result, incoming], ours_differ, theirs_differ)),
        }
    }

    fn close(&mut self) {
        self.close_same();
        self.close_changed();
    }

    fn close_same(&mut self) {
        if let Some([current, result, incoming]) = self.same.take() {
            self.blocks.push(Block::Same {
                current,
                result,
                incoming,
            });
        }
    }

    fn close_changed(&mut self) {
        if let Some(([current, result, incoming], ours, theirs)) = self.changed.take() {
            // The side whose lines differ from the Result's didn't make the change: the other side did.
            let from = match (ours, theirs) {
                (true, false) => MergedFrom::Incoming,
                (false, true) => MergedFrom::Current,
                _ => MergedFrom::Both,
            };
            self.blocks.push(Block::Merged {
                from,
                current,
                result,
                incoming,
            });
        }
    }
}

/// Runs only grow forward, each part starting where the last ended.
fn extend(run: &mut [Range<usize>; 3], next: [Range<usize>; 3]) {
    for (range, next) in run.iter_mut().zip(next) {
        range.end = next.end.max(range.end);
    }
}

/// One side's text, and where its lines fall among the working file's anchors.
struct Side {
    text: Vec<String>,
    /// Per anchor: the side's lines just before it that the Result doesn't have, then the side's lines that
    /// stand for the anchor itself (one or none for a line, the side's half for a conflict).
    gaps: Vec<Range<usize>>,
    spans: Vec<Range<usize>>,
    /// The side's lines after the last anchor that the Result doesn't have.
    tail: Range<usize>,
}

impl Side {
    fn lay<'a>(
        anchors: &[Anchor],
        result: &[String],
        text: Option<&str>,
        half: impl Fn(usize) -> &'a str,
    ) -> Self {
        // The Result as this side would have it: its own half of each conflict filled in.
        let mut projected: Vec<&str> = Vec::new();
        let mut first = Vec::with_capacity(anchors.len());
        for anchor in anchors {
            first.push(projected.len());
            match *anchor {
                Anchor::Line(line) => projected.push(&result[line]),
                Anchor::Conflict(ix, _) => projected.extend(half(ix).lines()),
            }
        }
        let side: Vec<String> = match text {
            Some(text) => text.lines().map(str::to_string).collect(),
            None => projected.iter().map(|line| line.to_string()).collect(),
        };
        let side_refs: Vec<&str> = side.iter().map(String::as_str).collect();

        // For each projected line, whether the side has it; and the side's lines missing from the
        // projection, counted before each projected line.
        let mut matched = vec![false; projected.len()];
        let mut dropped = vec![0usize; projected.len() + 1];
        for op in capture_diff_slices(Algorithm::Myers, &side_refs, &projected) {
            match op {
                DiffOp::Equal { new_index, len, .. } => {
                    matched[new_index..new_index + len].fill(true);
                }
                DiffOp::Delete {
                    old_len, new_index, ..
                } => dropped[new_index] += old_len,
                DiffOp::Replace {
                    old_len, new_index, ..
                } => dropped[new_index] += old_len,
                DiffOp::Insert { .. } => {}
            }
        }

        let mut at = 0;
        let mut gaps = Vec::with_capacity(anchors.len());
        let mut spans = Vec::with_capacity(anchors.len());
        // Each run of dropped lines is taken once: a conflict whose half is empty has no lines of its own, so
        // it starts where the next anchor does, and only the first of them may have the lines before it.
        for ix in 0..anchors.len() {
            let start = first[ix];
            let end = first.get(ix + 1).copied().unwrap_or(projected.len());
            let gap = std::mem::take(&mut dropped[start]);
            gaps.push(at..at + gap);
            at += gap;
            let from = at;
            for p in start..end {
                // Lines the side has inside a conflict but the projection doesn't belong to the conflict.
                if p > start {
                    at += std::mem::take(&mut dropped[p]);
                }
                at += usize::from(matched[p]);
            }
            spans.push(from..at);
        }
        let tail = at..at + dropped[projected.len()];
        Side {
            text: side,
            gaps,
            spans,
            tail,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conflicts::parse_hunks;

    fn laid(working: &str, current: &str, incoming: &str) -> Layout {
        let hunks = parse_hunks(working).expect("the markers parse");
        let layout = layout(working, &hunks, Some(current), Some(incoming));
        holds_every_line(&layout);
        layout
    }

    /// Every line of each side is in exactly one block, in order, so the panes show each side whole.
    fn holds_every_line(layout: &Layout) {
        let mut ours = 0;
        let mut theirs = 0;
        for block in &layout.blocks {
            let (current, incoming) = match block {
                Block::Same {
                    current, incoming, ..
                }
                | Block::Merged {
                    current, incoming, ..
                }
                | Block::Conflict {
                    current, incoming, ..
                } => (current, incoming),
            };
            assert_eq!(
                current.start, ours,
                "Current's lines follow on in {block:?}"
            );
            assert_eq!(
                incoming.start, theirs,
                "Incoming's lines follow on in {block:?}"
            );
            ours = current.end;
            theirs = incoming.end;
        }
        assert_eq!(ours, layout.current.len());
        assert_eq!(theirs, layout.incoming.len());
    }

    const WORKING: &str = "a\nB\nc\nd\n<<<<<<< HEAD\nE1\n=======\nE2\n>>>>>>> feature\nf\nG\n";
    const CURRENT: &str = "a\nB\nc\nd\nE1\nf\ng\n";
    const INCOMING: &str = "a\nb\nc\nd\nE2\nf\nG\n";

    #[test]
    fn a_file_is_lined_up_into_what_is_the_same_what_git_merged_and_the_conflicts() {
        let layout = laid(WORKING, CURRENT, INCOMING);
        assert_eq!(
            layout.blocks,
            vec![
                Block::Same {
                    current: 0..1,
                    result: 0..1,
                    incoming: 0..1
                },
                Block::Merged {
                    from: MergedFrom::Current,
                    current: 1..2,
                    result: 1..2,
                    incoming: 1..2
                },
                Block::Same {
                    current: 2..4,
                    result: 2..4,
                    incoming: 2..4
                },
                Block::Conflict {
                    hunk: 0,
                    current: 4..5,
                    incoming: 4..5
                },
                Block::Same {
                    current: 5..6,
                    result: 9..10,
                    incoming: 5..6
                },
                Block::Merged {
                    from: MergedFrom::Incoming,
                    current: 6..7,
                    result: 10..11,
                    incoming: 6..7
                },
            ]
        );
        assert_eq!(layout.merged(), 2);
        assert_eq!(layout.conflict_block(0), Some(3));
    }

    #[test]
    fn a_line_one_side_deleted_is_shown_beside_nothing_in_the_result() {
        let working = "a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> feature\nd\n";
        let current = "a\nc\nx\nd\n";
        let incoming = "a\ny\nd\n";
        let layout = laid(working, current, incoming);
        assert_eq!(
            layout.blocks[1],
            Block::Merged {
                from: MergedFrom::Incoming,
                current: 1..2,
                result: 1..1,
                incoming: 1..1
            }
        );
    }

    #[test]
    fn changes_at_the_first_and_last_lines_are_merged_blocks_of_their_own() {
        let working = "top\nb\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> feature\nc\nend\n";
        let current = "top\nb\nx\nc\n";
        let incoming = "b\ny\nc\nend\n";
        let layout = laid(working, current, incoming);
        assert!(matches!(
            layout.blocks.first(),
            Some(Block::Merged {
                from: MergedFrom::Current,
                ..
            })
        ));
        assert!(matches!(
            layout.blocks.last(),
            Some(Block::Merged {
                from: MergedFrom::Incoming,
                ..
            })
        ));
    }

    #[test]
    fn each_of_two_conflicts_is_a_block_with_its_own_sides() {
        let working = "a\n<<<<<<< HEAD\n1\n=======\n2\n>>>>>>> f\nm\n<<<<<<< HEAD\n3\n3b\n=======\n>>>>>>> f\nz\n";
        let current = "a\n1\nm\n3\n3b\nz\n";
        let incoming = "a\n2\nm\nz\n";
        let layout = laid(working, current, incoming);
        assert_eq!(
            layout.blocks[3],
            Block::Conflict {
                hunk: 1,
                current: 3..5,
                incoming: 3..3
            }
        );
        assert_eq!(layout.conflict_block(1), Some(3));
    }

    #[test]
    fn a_conflict_one_side_emptied_takes_the_lines_dropped_before_it_once() {
        let working = "a\n<<<<<<< HEAD\nx\n=======\n>>>>>>> feature\nd\n";
        laid(working, "a\nx\nd\n", "a\nq\nd\n");
        let at_the_end = "a\n<<<<<<< HEAD\nx\n=======\n>>>>>>> feature\n";
        laid(at_the_end, "a\nx\n", "a\nq\n");
    }

    #[test]
    fn without_the_sides_every_conflict_is_still_shown_and_nothing_is_merged() {
        let hunks = parse_hunks(WORKING).expect("the markers parse");
        let layout = layout(WORKING, &hunks, None, None);
        holds_every_line(&layout);
        assert_eq!(layout.merged(), 0);
        assert_eq!(layout.conflict_block(0), Some(1));
        assert_eq!(layout.current[4], "E1");
        assert_eq!(layout.incoming[4], "E2");
    }

    #[test]
    fn windows_line_endings_in_the_working_file_still_line_up_with_the_sides() {
        let working = WORKING.replace('\n', "\r\n");
        let layout = laid(&working, CURRENT, INCOMING);
        assert_eq!(layout.merged(), 2);
    }
}
