//! An agent's tour of the changes, with each stop found where its code is now.

use redpen_core::notes::{self, Side};
use redpen_core::tours::NodeKind;

use crate::{Core, FfiError};

/// A tour an agent made of the changes, as the native app shows it.
#[derive(uniffi::Record)]
pub struct TourView {
    /// Changes with each tour made, and names its thread.
    pub id: i64,
    pub title: String,
    pub summary: String,
    pub watch_out: Vec<String>,
    pub by: String,
    pub stops: Vec<TourStop>,
    pub diagram: Option<TourDiagram>,
}

#[derive(uniffi::Record)]
pub struct TourStop {
    pub chapter: Option<String>,
    pub path: String,
    /// The last line it's on, where it's found now; none for a whole file, or code that's gone.
    pub line: Option<u32>,
    pub old_side: bool,
    pub title: String,
    pub body: String,
    pub watch_out: Option<String>,
}

#[derive(uniffi::Record)]
pub struct TourDiagram {
    pub caption: Option<String>,
    pub nodes: Vec<TourNode>,
    pub edges: Vec<TourEdge>,
}

#[derive(uniffi::Enum)]
pub enum NodeChange {
    Context,
    Added,
    Changed,
    Removed,
}

#[derive(uniffi::Record)]
pub struct TourNode {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub change: NodeChange,
    /// The stop it goes to, counted from 1.
    pub stop: Option<u32>,
}

#[derive(uniffi::Record)]
pub struct TourEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
    pub dashed: bool,
}

#[uniffi::export]
impl Core {
    /// The tour of `subject` made at `head`, with each stop found where its code is now in `patch`.
    pub fn load_tour(
        &self,
        subject: String,
        head: String,
        patch: String,
    ) -> Result<Option<TourView>, FfiError> {
        let Some(tour) = self.database().tour(&subject, &head)? else {
            return Ok(None);
        };
        let stops = tour
            .stops
            .into_iter()
            .map(|stop| {
                let side = stop.lines.map_or(Side::New, |lines| lines.side);
                let found = notes::find(
                    &stop.code,
                    stop.lines,
                    side,
                    &notes::lines_of(&patch, &stop.path, side),
                );
                TourStop {
                    chapter: stop.chapter,
                    line: found.map(|lines| lines.end),
                    old_side: side == Side::Old,
                    path: stop.path,
                    title: stop.title,
                    body: stop.body,
                    watch_out: stop.watch_out,
                }
            })
            .collect();
        Ok(Some(TourView {
            id: tour.id,
            title: tour.title,
            summary: tour.summary,
            watch_out: tour.watch_out,
            by: tour.by,
            stops,
            diagram: tour.diagram.map(|diagram| TourDiagram {
                caption: diagram.caption,
                nodes: diagram
                    .nodes
                    .into_iter()
                    .map(|node| TourNode {
                        id: node.id,
                        label: node.label,
                        detail: node.detail,
                        change: match node.kind {
                            NodeKind::Context => NodeChange::Context,
                            NodeKind::Added => NodeChange::Added,
                            NodeKind::Changed => NodeChange::Changed,
                            NodeKind::Removed => NodeChange::Removed,
                        },
                        stop: node.stop.map(|stop| stop as u32),
                    })
                    .collect(),
                edges: diagram
                    .edges
                    .into_iter()
                    .map(|edge| TourEdge {
                        from: edge.from,
                        to: edge.to,
                        label: edge.label,
                        dashed: edge.dashed,
                    })
                    .collect(),
            }),
        }))
    }
}
