//! A tour of a pull request's changes, which an Agent makes to walk you through them: stops in a reading order, each on
//! some lines with a few words on what to notice. It's kept so that Red Pen, a different process from the Agent's, can
//! show it, for as long as the changes' head commit is the one it was made on: new commits end it, since its stops may
//! no longer be where it says. The Agent making another for the same changes replaces it.
//!
//! Like a note, a stop keeps the code on its lines, so that after new commits it's found again by its code.

use std::collections::{HashMap, HashSet};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::notes::{Lines, Side, find, lines_of};

/// The most stops a tour has, so it stays a tour and not the whole diff said again.
pub const MOST_STOPS: usize = 20;

/// Limits for an optional tour diagram, keeping it scannable rather than turning into spaghetti.
pub const MOST_DIAGRAM_NODES: usize = 12;
pub const MOST_DIAGRAM_EDGES: usize = 20;

/// How a node in a tour diagram relates to the pull request's changes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    /// Existing untouched caller, dependency, or boundary shown for orientation.
    #[default]
    Context,
    /// Newly introduced component, type, endpoint, or step.
    Added,
    /// Modified component or behavior.
    Changed,
    /// Removed component or replaced path.
    Removed,
}

/// One box in a tour's flow or architecture diagram.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    /// Optional short secondary line, such as "bounded 4x" or "tokio tasks".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub kind: NodeKind,
    /// Optional 1-based stop number this node links to; clicking jumps straight there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<usize>,
}

/// A directed edge between two nodes in a tour diagram.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagramEdge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Dashed for removed, fallback, async, or indirect paths.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dashed: bool,
}

/// An optional lightweight flow or architecture diagram for a tour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagram {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    pub nodes: Vec<DiagramNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<DiagramEdge>,
}

/// Where a node sits in the layered left-to-right grid produced by [`Diagram::layout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub col: usize,
    pub row: usize,
}

/// A resolved edge referencing node indices and whether it cycles backward across columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutEdge {
    pub edge_index: usize,
    pub from: usize,
    pub to: usize,
    pub is_back_edge: bool,
}

/// Deterministic layered layout for a [`Diagram`], computed once from its nodes and edges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramLayout {
    pub columns: Vec<Vec<usize>>,
    pub placements: Vec<Placement>,
    pub edges: Vec<LayoutEdge>,
}

impl Diagram {
    /// Assigns each node to a left-to-right column and row using longest-path layering and barycenter ordering.
    /// Cycles are broken cleanly so cyclic state diagrams never loop and instead mark their back-edges.
    pub fn layout(&self) -> DiagramLayout {
        let count = self.nodes.len();
        if count == 0 {
            return DiagramLayout {
                columns: vec![],
                placements: vec![],
                edges: vec![],
            };
        }
        let ids: HashMap<&str, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(idx, node)| (node.id.as_str(), idx))
            .collect();

        // Collect valid edges (ignoring unknown ids and self-loops for layering, though self-loops become back-edges).
        let mut raw_edges: Vec<(usize, usize, usize)> = Vec::new();
        let mut adj: Vec<Vec<usize>> = vec![vec![]; count];
        for (edge_index, edge) in self.edges.iter().enumerate() {
            if let (Some(&from), Some(&to)) =
                (ids.get(edge.from.as_str()), ids.get(edge.to.as_str()))
            {
                raw_edges.push((edge_index, from, to));
                if from != to {
                    adj[from].push(to);
                }
            }
        }

        // Detect back-edges via DFS so the remaining graph is guaranteed acyclic.
        let mut state = vec![0u8; count]; // 0 = unvisited, 1 = on stack, 2 = done
        let mut back_pairs: HashSet<(usize, usize)> = HashSet::new();
        fn dfs(
            u: usize,
            adj: &[Vec<usize>],
            state: &mut [u8],
            back_pairs: &mut HashSet<(usize, usize)>,
        ) {
            state[u] = 1;
            for &v in &adj[u] {
                match state[v] {
                    0 => dfs(v, adj, state, back_pairs),
                    1 => {
                        back_pairs.insert((u, v));
                    }
                    _ => {}
                }
            }
            state[u] = 2;
        }
        for start in 0..count {
            if state[start] == 0 {
                dfs(start, &adj, &mut state, &mut back_pairs);
            }
        }

        // Longest-path column assignment over DAG edges.
        let mut dag_preds: Vec<Vec<usize>> = vec![vec![]; count];
        let mut dag_succs: Vec<Vec<usize>> = vec![vec![]; count];
        let mut indegree = vec![0usize; count];
        for &(_, from, to) in &raw_edges {
            if from != to && !back_pairs.contains(&(from, to)) {
                dag_succs[from].push(to);
                dag_preds[to].push(from);
                indegree[to] += 1;
            }
        }
        let mut queue: Vec<usize> = (0..count).filter(|&i| indegree[i] == 0).collect();
        let mut cols = vec![0usize; count];
        let mut head = 0;
        while head < queue.len() {
            let u = queue[head];
            head += 1;
            for &v in &dag_succs[u] {
                cols[v] = cols[v].max(cols[u] + 1);
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    queue.push(v);
                }
            }
        }

        let max_col = cols.iter().copied().max().unwrap_or(0);
        let mut columns: Vec<Vec<usize>> = vec![vec![]; max_col + 1];
        for (idx, &col) in cols.iter().enumerate() {
            columns[col].push(idx);
        }

        // Order each column after the first by the average row of its predecessors to reduce crossings.
        let mut row_of = vec![0usize; count];
        for (row, &node) in columns[0].iter().enumerate() {
            row_of[node] = row;
        }
        for column in columns.iter_mut().skip(1) {
            column.sort_by(|&a, &b| {
                let avg = |n: usize| -> f32 {
                    if dag_preds[n].is_empty() {
                        n as f32
                    } else {
                        let sum: usize = dag_preds[n].iter().map(|&p| row_of[p]).sum();
                        sum as f32 / dag_preds[n].len() as f32
                    }
                };
                avg(a)
                    .partial_cmp(&avg(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.cmp(&b))
            });
            for (row, &node) in column.iter().enumerate() {
                row_of[node] = row;
            }
        }

        let placements: Vec<Placement> = (0..count)
            .map(|idx| Placement {
                col: cols[idx],
                row: row_of[idx],
            })
            .collect();

        let edges: Vec<LayoutEdge> = raw_edges
            .into_iter()
            .map(|(edge_index, from, to)| LayoutEdge {
                edge_index,
                from,
                to,
                is_back_edge: from == to
                    || back_pairs.contains(&(from, to))
                    || placements[from].col > placements[to].col,
            })
            .collect();

        DiagramLayout {
            columns,
            placements,
            edges,
        }
    }
}

/// One place in a tour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    /// Optional short narrative section heading for grouping larger tours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter: Option<String>,
    pub path: String,
    /// The lines, or none for a stop on the whole file.
    pub lines: Option<Lines>,
    /// The code on those lines when the tour was made, which finds them again.
    pub code: String,
    pub title: String,
    /// Markdown explaining what changed and why.
    pub body: String,
    /// Optional reviewer callout: subtle behavior, assumption, or edge case to verify on these lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_out: Option<String>,
}

/// A tour, as kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tour {
    /// Changes with each tour made, so a view can tell a new one from the one it has.
    #[serde(default)]
    pub id: i64,
    pub title: String,
    /// What the change does and why, in 2–4 plain sentences.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// Concrete before -> after shifts in behavior, architecture, or data flow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<String>,
    /// Cross-cutting things to look out for not tied to a single stop.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watch_out: Vec<String>,
    /// Short note naming mechanical, generated, or boilerplate files intentionally left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    /// Optional interactive flow or architecture diagram linked to stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagram: Option<Diagram>,
    /// Who made it: the agent's name.
    pub by: String,
    pub at: Timestamp,
    /// The head commit of the changes when it was made, which it's kept for.
    #[serde(default)]
    pub head: String,
    /// Whether you've been shown it, so one you haven't is offered when the changes open.
    #[serde(skip)]
    pub seen: bool,
    pub stops: Vec<Stop>,
}

/// One thing said at a stop of a tour, by you or the Agent, in the thread under it. A thread goes with its tour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub id: i64,
    /// Which stop, from zero.
    pub stop: usize,
    /// "you", or the agent's name.
    pub by: String,
    pub body: String,
    pub at: Timestamp,
}

/// A tour to keep, before it has an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTour {
    pub title: String,
    pub summary: String,
    pub changes: Vec<String>,
    pub watch_out: Vec<String>,
    pub skipped: Option<String>,
    pub diagram: Option<Diagram>,
    pub by: String,
    pub head: String,
    pub stops: Vec<Stop>,
}

impl Tour {
    /// How many stops carry a reviewer watch-out callout.
    pub fn watch_out_stops(&self) -> usize {
        self.stops
            .iter()
            .filter(|stop| stop.watch_out.is_some())
            .count()
    }

    /// Total things to look out for across the tour overview and its stops.
    pub fn watch_out_count(&self) -> usize {
        self.watch_out.len() + self.watch_out_stops()
    }

    /// Whether the tour includes top-level briefing context before its first stop.
    pub fn has_briefing(&self) -> bool {
        !self.summary.is_empty() || !self.changes.is_empty() || !self.watch_out.is_empty()
    }
}

/// Where `stop` is in `diff` now: the lines it was made on if its code is still there, or wherever its code has moved
/// to, or none if it's on a whole file or its code is gone.
pub fn place(stop: &Stop, diff: &str) -> Option<Lines> {
    let lines = stop.lines?;
    find(
        &stop.code,
        Some(lines),
        lines.side,
        &lines_of(diff, &stop.path, lines.side),
    )
}

impl Stop {
    /// What the stop is called in a list: its file, and its lines if it has any, as the diff numbers them.
    pub fn at(&self) -> String {
        match self.lines {
            Some(Lines { start, end, .. }) if start == end => format!("{}:{start}", self.path),
            Some(Lines { start, end, .. }) => format!("{}:{start}-{end}", self.path),
            None => self.path.clone(),
        }
    }

    /// Whether it's on lines of the new side, which is where a stop on code to read is.
    pub fn is_on_new_side(&self) -> bool {
        self.lines.is_none_or(|lines| lines.side == Side::New)
    }
}

#[cfg(test)]
mod tests {
    use super::{Stop, place};
    use crate::notes::{Lines, Side};

    const DIFF: &str = "diff --git a/src/pool.rs b/src/pool.rs
--- a/src/pool.rs
+++ b/src/pool.rs
@@ -1,2 +1,4 @@
+use tokio::task::JoinSet;
+
 pub struct Pool {
     workers: Vec<Worker>,
";

    fn stop(code: &str, start: u32, end: u32) -> Stop {
        Stop {
            chapter: None,
            path: "src/pool.rs".into(),
            lines: Some(Lines {
                side: Side::New,
                start,
                end,
            }),
            code: code.into(),
            title: "The pool".into(),
            body: "Start here.".into(),
            watch_out: None,
        }
    }

    #[test]
    fn a_stop_is_found_again_by_its_code_and_named_by_its_lines() {
        let found = place(&stop("pub struct Pool {", 1, 1), DIFF).unwrap();
        assert_eq!((found.start, found.end), (3, 3));
        assert_eq!(place(&stop("fn gone() {}", 1, 1), DIFF), None);
        assert_eq!(stop("x", 3, 4).at(), "src/pool.rs:3-4");
        assert_eq!(stop("x", 3, 3).at(), "src/pool.rs:3");
        let whole = Stop {
            lines: None,
            ..stop("", 0, 0)
        };
        assert_eq!(whole.at(), "src/pool.rs");
        assert_eq!(place(&whole, DIFF), None);
    }

    #[test]
    fn a_legacy_tour_without_briefing_or_watch_out_fields_still_reads_cleanly() {
        let legacy = r#"{
            "title": "Moving the pool onto tokio",
            "by": "Claude Code",
            "at": "2026-01-01T00:00:00Z",
            "head": "abc123",
            "stops": [
                {
                    "path": "src/pool.rs",
                    "lines": { "side": "new", "start": 3, "end": 3 },
                    "code": "pub struct Pool {",
                    "title": "The pool",
                    "body": "Start here."
                }
            ]
        }"#;
        let tour: super::Tour = serde_json::from_str(legacy).unwrap();
        assert_eq!(tour.title, "Moving the pool onto tokio");
        assert!(tour.summary.is_empty());
        assert!(tour.changes.is_empty());
        assert!(tour.watch_out.is_empty());
        assert_eq!(tour.skipped, None);
        assert!(!tour.has_briefing());
        assert_eq!(tour.watch_out_count(), 0);
        assert_eq!(tour.stops[0].chapter, None);
        assert_eq!(tour.stops[0].watch_out, None);
    }

    #[test]
    fn a_rich_tour_counts_watch_outs_across_the_briefing_and_stops() {
        let mut s = stop("pub struct Pool {", 3, 3);
        s.chapter = Some("Core runtime".into());
        s.watch_out = Some("Dropping JoinSet aborts in-flight jobs.".into());
        let tour = super::Tour {
            id: 1,
            title: "Move pool onto tokio".into(),
            summary: "Replaces OS threads with tokio tasks.".into(),
            changes: vec!["Bounded channel replaces unbounded mpsc.".into()],
            watch_out: vec!["Check graceful shutdown callers.".into()],
            skipped: Some("Cargo.lock".into()),
            diagram: None,
            by: "Claude Code".into(),
            at: jiff::Timestamp::UNIX_EPOCH,
            head: "abc123".into(),
            seen: false,
            stops: vec![s, stop("workers: Vec<Worker>,", 4, 4)],
        };
        assert!(tour.has_briefing());
        assert_eq!(tour.watch_out_stops(), 1);
        assert_eq!(tour.watch_out_count(), 2);
        let json = serde_json::to_string(&tour).unwrap();
        let read: super::Tour = serde_json::from_str(&json).unwrap();
        assert_eq!(read.summary, tour.summary);
        assert_eq!(read.changes, tour.changes);
        assert_eq!(read.watch_out, tour.watch_out);
        assert_eq!(read.skipped, tour.skipped);
        assert_eq!(read.stops[0].chapter, Some("Core runtime".into()));
        assert_eq!(
            read.stops[0].watch_out,
            Some("Dropping JoinSet aborts in-flight jobs.".into())
        );
    }

    #[test]
    fn a_diagram_lays_out_nodes_left_to_right_and_handles_cycles_cleanly() {
        use super::{Diagram, DiagramEdge, DiagramNode, NodeKind};
        let diagram = Diagram {
            caption: Some("Worker pool flow".into()),
            nodes: vec![
                DiagramNode {
                    id: "callers".into(),
                    label: "Callers".into(),
                    detail: None,
                    kind: NodeKind::Context,
                    stop: None,
                },
                DiagramNode {
                    id: "queue".into(),
                    label: "Bounded mpsc".into(),
                    detail: Some("4x workers".into()),
                    kind: NodeKind::Added,
                    stop: Some(2),
                },
                DiagramNode {
                    id: "pool".into(),
                    label: "JoinSet".into(),
                    detail: Some("tokio tasks".into()),
                    kind: NodeKind::Changed,
                    stop: Some(1),
                },
            ],
            edges: vec![
                DiagramEdge {
                    from: "callers".into(),
                    to: "queue".into(),
                    label: Some("submit".into()),
                    dashed: false,
                },
                DiagramEdge {
                    from: "queue".into(),
                    to: "pool".into(),
                    label: None,
                    dashed: false,
                },
                // Back-edge to verify cycles terminate cleanly.
                DiagramEdge {
                    from: "pool".into(),
                    to: "queue".into(),
                    label: Some("retry".into()),
                    dashed: true,
                },
            ],
        };
        let layout = diagram.layout();
        assert_eq!(layout.columns.len(), 3);
        assert_eq!(layout.placements[0].col, 0);
        assert_eq!(layout.placements[1].col, 1);
        assert_eq!(layout.placements[2].col, 2);
        assert!(!layout.edges[0].is_back_edge);
        assert!(!layout.edges[1].is_back_edge);
        assert!(layout.edges[2].is_back_edge);
    }
}
