//! Annotate (`changes.annotate`, ⇧A in the changes, On the Diff): who last changed each line and how long ago, in a
//! lane beside the diff's line numbers, as JetBrains' Annotate shows it, the commit's message on hover. Read with
//! `git blame` (`redpen_core::blame`) from the same clone Compare with the Base reads: Local Changes' files as they
//! are, or a pull request's at its head in a clone of yours. It's the lines as they are after the change that are
//! annotated; a removed line has nothing beside it.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::DiffLinePosition;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;
use redpen_core::blame::{self, Blame};
use rust_i18n::t;

use crate::changes::ChangesView;

/// How wide the lane is, in rems.
pub(crate) const LANE_WIDTH: f32 = 9.;

/// Each file's blame, while Annotate is on.
pub(crate) struct Annotate {
    blames: Rc<HashMap<String, Blame>>,
    /// The diff they were read for; another, and they're read again.
    for_diff: Option<Arc<str>>,
    _reading: Task<()>,
}

/// Whether `a` and `b` are the same diff, as read, not merely the same text.
pub(crate) fn same_diff(a: &Option<Arc<str>>, b: &Option<Arc<str>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

impl ChangesView {
    /// Shows who last changed each line, or stops.
    pub fn toggle_annotate(&mut self, cx: &mut Context<Self>) {
        if self.annotate.take().is_some() {
            return cx.notify();
        }
        if self.conflicts.is_some() {
            return self.tell(t!("Not while resolving conflicts.").into_owned(), cx);
        }
        self.read_annotations(cx);
    }

    /// Reads who last changed each line of the diff showing, keeping what's shown until it's read.
    fn read_annotations(&mut self, cx: &mut Context<Self>) {
        let source = match self.compare_source(cx) {
            Ok(source) => source,
            Err(said) => {
                self.annotate = None;
                return self.tell(said, cx);
            }
        };
        let paths: Vec<String> = self
            .state
            .read(cx)
            .files()
            .iter()
            .map(|file| file.path().to_string())
            .collect();
        let task = cx.background_spawn(async move {
            let root = match &source.head {
                None => source.roots.first().cloned(),
                Some(head) => source
                    .roots
                    .iter()
                    .find(|root| redpen_core::clones::has_commit(root, head))
                    .cloned(),
            }
            .ok_or_else(|| {
                t!("None of your clones of this repository has the pull request's head commit. Fetch it in one to annotate.")
                    .into_owned()
            })?;
            // A file new to the branch has no history to blame yet, or a deleted one no lines; neither is a failure.
            Ok::<_, String>(
                paths
                    .into_iter()
                    .filter_map(|path| {
                        let blame = blame::blame(&root, source.head.as_deref(), &path).ok()?;
                        Some((path, blame))
                    })
                    .collect::<HashMap<_, _>>(),
            )
        });
        let reading = cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(blames) => {
                    if let Some(annotate) = &mut this.annotate {
                        annotate.blames = Rc::new(blames);
                        cx.notify();
                    }
                }
                Err(said) => {
                    this.annotate = None;
                    this.tell(said, cx);
                }
            });
        });
        let blames = self
            .annotate
            .as_ref()
            .map(|annotate| annotate.blames.clone())
            .unwrap_or_default();
        self.annotate = Some(Annotate {
            blames,
            for_diff: self.diff.clone(),
            _reading: reading,
        });
        cx.notify();
    }

    /// Reads again what's read from the clone beside the diff, Annotate's lane and Compare with the Base, once the
    /// diff they were read for is replaced, as a new commit or a reread replaces it.
    pub(crate) fn keep_fresh(&mut self, cx: &mut Context<Self>) {
        if self
            .annotate
            .as_ref()
            .is_some_and(|annotate| !same_diff(&annotate.for_diff, &self.diff))
        {
            self.read_annotations(cx);
        }
        if self
            .base_compare
            .as_ref()
            .is_some_and(|compare| !same_diff(compare.for_diff(), &self.diff))
        {
            self.read_base_compare(cx);
        }
    }

    /// What the lane shows of each line, while Annotate is on.
    pub(crate) fn annotation_lane(
        &self,
    ) -> Option<impl Fn(&DiffLinePosition, &mut Window, &mut App) -> Option<AnyElement> + 'static>
    {
        let blames = self.annotate.as_ref()?.blames.clone();
        Some(
            move |position: &DiffLinePosition, _: &mut Window, cx: &mut App| {
                if position.side() != gpui_kit::component::diff::DiffSide::Modified {
                    return None;
                }
                let commit = blames.get(position.path().as_ref())?.at(position.line())?;
                let theme = cx.theme();
                let (said, tip) = if commit.uncommitted {
                    (
                        t!("Not committed").into_owned(),
                        t!("Changed in the clone and not committed yet").into_owned(),
                    )
                } else {
                    let age = jiff::Timestamp::from_second(commit.time)
                        .map(crate::view::age)
                        .unwrap_or_default();
                    (
                        format!("{age} {}", commit.author),
                        format!(
                            "{} · {} · {}",
                            &commit.sha[..commit.sha.len().min(7)],
                            commit.author,
                            commit.summary
                        ),
                    )
                };
                Some(
                    div()
                        .id(SharedString::from(format!(
                            "annotate-{}-{}",
                            position.path(),
                            position.line()
                        )))
                        .w_full()
                        .px_1()
                        .truncate()
                        .text_xs()
                        .text_color(if commit.uncommitted {
                            theme.warning
                        } else {
                            theme.muted_foreground
                        })
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .child(said)
                        .into_any_element(),
                )
            },
        )
    }
}
