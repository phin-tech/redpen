//! The thread under each stop of an agent's tour: you ask there, the question goes to the agent in the pull request's
//! conversation, and the agent answers with `tour_reply`, which its MCP server, another process, keeps in the
//! database. The thread goes with its tour.

use redpen_core::notes::{self, Side};
use redpen_core::tours::{Diagram, NewTour, Stop};

use crate::{Core, FfiError};

/// One thing said at a stop of a tour.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TourSaid {
    pub id: i64,
    /// Which stop, from zero.
    pub stop: u32,
    /// "you", or the agent's name.
    pub by: String,
    pub body: String,
}

#[uniffi::export]
impl Core {
    /// What's been said at the stops of the tour `tour`, oldest first.
    pub fn tour_thread(&self, tour: i64) -> Result<Vec<TourSaid>, FfiError> {
        Ok(self
            .database()
            .tour_thread(tour)?
            .into_iter()
            .map(|said| TourSaid {
                id: said.id,
                stop: u32::try_from(said.stop).unwrap_or(u32::MAX),
                by: said.by,
                body: said.body,
            })
            .collect())
    }

    /// Keeps `body` said by `by` ("you", or as `tour_reply` keeps the agent's) at stop `stop` (from zero) of `tour`.
    pub fn say_at_tour_stop(
        &self,
        tour: i64,
        stop: u32,
        by: String,
        body: String,
    ) -> Result<i64, FfiError> {
        Ok(self
            .database()
            .add_tour_said(tour, stop as usize, &by, body.trim())?)
    }

    /// The message that asks the agent `question` about stop `stop` (from zero) of the tour of `subject` made at
    /// `head`, as the GPUI app words it, with the stop's lines quoted, and how to answer. Its lines are where its code
    /// is now in `patch`, as the tour panel shows them, so the agent is asked about the lines you see.
    pub fn tour_question(
        &self,
        subject: String,
        head: String,
        patch: String,
        stop: u32,
        question: String,
    ) -> Result<String, FfiError> {
        let tour = self
            .database()
            .tour(&subject, &head)?
            .ok_or_else(|| FfiError::Other("The tour is gone: new commits ended it.".into()))?;
        let at = stop as usize;
        let mut place = tour
            .stops
            .get(at)
            .cloned()
            .ok_or_else(|| FfiError::Other(format!("The tour has no stop {}.", at + 1)))?;
        let side = place.lines.map_or(Side::New, |lines| lines.side);
        let now = notes::lines_of(&patch, &place.path, side);
        place.lines = notes::find(&place.code, place.lines, side, &now).or(place.lines);
        let quoted = match place.code.trim_end() {
            "" => String::new(),
            code => format!("```\n{code}\n```\n"),
        };
        let n = at + 1;
        Ok(format!(
            "About stop {n} of the tour “{title}”, {place}:\n{quoted}{question}\n\n(Answer with tour_reply, stop {n}.)",
            title = tour.title,
            place = place.at(),
            question = question.trim(),
        ))
    }

    /// Keeps a tour of `subject` at `head` from `json`, as `start_tour` is given it (`title`, `summary`, `stops`, each
    /// with `path`, `lines`, `code`, `title` and `body`, and a `diagram`), by `by`. For a driven run's made-up tour,
    /// and for tests: the agent's own come through its MCP server.
    pub fn keep_tour(
        &self,
        subject: String,
        head: String,
        by: String,
        json: String,
    ) -> Result<i64, FfiError> {
        let value: serde_json::Value =
            serde_json::from_str(&json).map_err(|error| FfiError::Other(error.to_string()))?;
        let text = |key: &str| {
            value
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let list = |key: &str| -> Vec<String> {
            value
                .get(key)
                .and_then(|v| v.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let stops: Vec<Stop> =
            serde_json::from_value(value.get("stops").cloned().unwrap_or_default())
                .map_err(|error| FfiError::Other(format!("stops: {error}")))?;
        let diagram: Option<Diagram> = match value.get("diagram") {
            Some(diagram) => Some(
                serde_json::from_value(diagram.clone())
                    .map_err(|error| FfiError::Other(format!("diagram: {error}")))?,
            ),
            None => None,
        };
        Ok(self.database().set_tour(
            &subject,
            &NewTour {
                title: text("title"),
                summary: text("summary"),
                changes: list("changes"),
                watch_out: list("watch_out"),
                skipped: None,
                diagram,
                by,
                head,
                stops,
            },
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::tests::PATCH;

    const TOUR: &str = r#"{"title": "Pools", "summary": "Adds a pool.",
        "stops": [{"path": "src/pool.rs", "lines": {"side": "new", "start": 2, "end": 2},
                   "code": "let busy = true;", "title": "The flag", "body": "Why a flag."}],
        "diagram": {"nodes": [{"id": "a", "label": "Pool", "kind": "added", "stop": 1}], "edges": []}}"#;

    #[test]
    fn a_question_at_a_stop_and_the_agents_reply_are_kept_in_its_thread() {
        let core = Core::in_memory();
        let tour = core
            .keep_tour(
                "acme/api#7".into(),
                "abc".into(),
                "Claude".into(),
                TOUR.into(),
            )
            .unwrap();
        core.say_at_tour_stop(tour, 0, "you".into(), " Why not an enum? ".into())
            .unwrap();
        core.say_at_tour_stop(tour, 0, "Claude".into(), "It only has two states.".into())
            .unwrap();
        let thread = core.tour_thread(tour).unwrap();
        assert_eq!(thread.len(), 2);
        assert_eq!(thread[0].body, "Why not an enum?");
        assert_eq!(thread[1].by, "Claude");
        assert!(core.tour_thread(tour + 1).unwrap().is_empty());
    }

    #[test]
    fn a_question_is_sent_with_the_stops_lines_and_how_to_answer() {
        let core = Core::in_memory();
        core.keep_tour(
            "acme/api#7".into(),
            "abc".into(),
            "Claude".into(),
            TOUR.into(),
        )
        .unwrap();
        let asked = core
            .tour_question(
                "acme/api#7".into(),
                "abc".into(),
                PATCH.into(),
                0,
                "Why not an enum?".into(),
            )
            .unwrap();
        assert_eq!(
            asked,
            "About stop 1 of the tour “Pools”, src/pool.rs:2:\n```\nlet busy = true;\n```\nWhy not an enum?\n\n\
             (Answer with tour_reply, stop 1.)"
        );
        assert!(
            core.tour_question(
                "acme/api#7".into(),
                "def".into(),
                PATCH.into(),
                0,
                "?".into()
            )
            .is_err()
        );
    }

    #[test]
    fn a_question_names_the_lines_where_the_stops_code_is_now() {
        let core = Core::in_memory();
        let moved = TOUR.replace("\"start\": 2, \"end\": 2", "\"start\": 5, \"end\": 5");
        core.keep_tour("acme/api#7".into(), "abc".into(), "Claude".into(), moved)
            .unwrap();
        let asked = core
            .tour_question(
                "acme/api#7".into(),
                "abc".into(),
                PATCH.into(),
                0,
                "?".into(),
            )
            .unwrap();
        assert!(asked.contains("src/pool.rs:2:"), "{asked}");
    }

    #[test]
    fn a_kept_tour_is_shown_with_its_id_and_diagram() {
        let core = Core::in_memory();
        let id = core
            .keep_tour(
                "acme/api#7".into(),
                "abc".into(),
                "Claude".into(),
                TOUR.into(),
            )
            .unwrap();
        let shown = core
            .load_tour("acme/api#7".into(), "abc".into(), String::new())
            .unwrap()
            .unwrap();
        assert_eq!(shown.id, id);
        assert_eq!(shown.diagram.unwrap().nodes.len(), 1);
        assert!(
            core.keep_tour("x".into(), "y".into(), "z".into(), "{".into())
                .is_err()
        );
    }
}
