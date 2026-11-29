//! Compare with the Base (`changes.compare-base`, ⇧B in the changes): the branch beside its base as the base is now,
//! in three panes, as JetBrains compares a branch with another. In each file both have changed since the branch
//! left the base, the base now is on the left, the branch on the right, and between them the file as merging the
//! branch in now would leave it: what merges cleanly shaded by the side it comes from, and each conflict coming
//! shown with the lines the two started from. Nothing in the clone is changed (`redpen_core::base_compare`).
//!
//! It reads Local Changes' clone, or for a pull request a clone of yours with its head commit, against
//! `origin/<base>` as that clone last fetched it, which the heading says.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::base_compare::{self, Compared, Comparison, Head, Merged, Skipped};
use redpen_core::conflicts::{self, ConflictHunk};
use redpen_core::merge::{Block, MergedFrom};
use rust_i18n::t;
use typecase::shell;

use crate::changes::ChangesView;
use crate::conflicts::{
    MERGE_UNFOLD_STEP, MergeItem, SidePane, lines_or_empty, merge_gutter, merge_items, merge_line,
    render_side_column,
};

/// Where to compare from: the clone, the base's name there, and the branch's side.
pub(crate) struct Source {
    /// Clones to try, the first with the head commit being used.
    pub roots: Vec<PathBuf>,
    pub base_ref: String,
    /// The head commit, or `None` for the clone's files as they are.
    pub head: Option<String>,
    /// What the branch is called over its pane.
    pub branch: String,
}

/// The comparison shown over the changes, while it's on.
pub(crate) struct BaseCompare {
    branch: String,
    /// The diff it was read for; another, and it's read again.
    for_diff: Option<std::sync::Arc<str>>,
    /// `None` while it's read.
    read: Option<Result<Rc<Comparison>, String>>,
    /// Which of the files both changed is shown.
    file: usize,
    scroll: ScrollHandle,
    /// Lines shown from the top of each fold, by file and block.
    unfolded: HashMap<(usize, usize), usize>,
    _reading: Task<()>,
}

impl BaseCompare {
    pub(crate) fn for_diff(&self) -> &Option<std::sync::Arc<str>> {
        &self.for_diff
    }
}

impl ChangesView {
    /// Shows the branch beside its base as it is now, or the changes again.
    pub fn toggle_base_compare(&mut self, cx: &mut Context<Self>) {
        if self.base_compare.take().is_some() {
            return cx.notify();
        }
        if self.conflicts.is_some() {
            return self.tell(t!("Not while resolving conflicts.").into_owned(), cx);
        }
        // It and the Log each take the changes' place.
        self.log = None;
        self.read_base_compare(cx);
    }

    /// Compares the branch with its base, keeping the file shown.
    pub(crate) fn read_base_compare(&mut self, cx: &mut Context<Self>) {
        let source = match self.compare_source(cx) {
            Ok(source) => source,
            Err(said) => {
                self.base_compare = None;
                return self.tell(said, cx);
            }
        };
        let branch = source.branch.clone();
        let task = cx.background_spawn(async move { compare(source) });
        let reading = cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(compare) = &mut this.base_compare {
                    compare.read = Some(read.map(Rc::new));
                    cx.notify();
                }
            });
        });
        let file = self.base_compare.as_ref().map_or(0, |compare| compare.file);
        self.base_compare = Some(BaseCompare {
            branch,
            for_diff: self.diff.clone(),
            read: None,
            file,
            scroll: ScrollHandle::new(),
            unfolded: HashMap::new(),
            _reading: reading,
        });
        cx.notify();
    }

    pub fn base_compare_shown(&self) -> bool {
        self.base_compare.is_some()
    }

    /// Shows the next (`by` 1) or previous (-1) file both have changed.
    pub fn base_compare_step(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(compare) = &mut self.base_compare else {
            return;
        };
        let Some(Ok(comparison)) = &compare.read else {
            return;
        };
        let count = comparison.files.len() as isize;
        if count == 0 {
            return;
        }
        compare.file = (compare.file as isize + by).rem_euclid(count) as usize;
        compare.scroll.scroll_to_item(0);
        cx.notify();
    }

    /// The comparison, in place of the diff, while it's on.
    pub(crate) fn render_base_compare(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let body = self.base_compare_body(cx)?;
        Some(
            div()
                .size_full()
                // The diff it stands in for had the keys, which go on reaching the changes through it.
                .track_focus(&self.state.focus_handle(cx))
                .child(body)
                .into_any_element(),
        )
    }

    fn base_compare_body(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let compare = self.base_compare.as_ref()?;
        let theme = cx.theme();
        let close = Button::new("compare-close")
            .xsmall()
            .ghost()
            .icon(IconName::Close)
            .tooltip(t!("Back to the Changes").into_owned())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_base_compare(cx)));
        let bar = |children: Vec<AnyElement>| {
            h_flex()
                .px_4()
                .py_2()
                .gap_2()
                .items_center()
                .border_b_1()
                .border_color(shell::hairline(theme))
                .children(children)
        };
        let note = |text: String| {
            div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(text)
                .into_any_element()
        };
        let comparison = match &compare.read {
            None => {
                return Some(
                    v_flex()
                        .size_full()
                        .child(bar(vec![
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(t!("Comparing with the base…").into_owned())
                                .into_any_element(),
                            close.into_any_element(),
                        ]))
                        .into_any_element(),
                );
            }
            Some(Err(said)) => {
                return Some(
                    v_flex()
                        .size_full()
                        .child(bar(vec![
                            div().flex_1().into_any_element(),
                            close.into_any_element(),
                        ]))
                        .child(note(said.clone()))
                        .into_any_element(),
                );
            }
            Some(Ok(comparison)) => comparison.clone(),
        };

        let short = &comparison.base_commit[..comparison.base_commit.len().min(7)];
        let base_said = match comparison.base_time {
            Some(time) => t!(
                "%{base} at %{commit}, %{age} old",
                base = comparison.base_ref.clone(),
                commit = short,
                age = jiff::Timestamp::from_second(time)
                    .map(crate::view::age)
                    .unwrap_or_default()
            ),
            None => t!(
                "%{base} at %{commit}",
                base = comparison.base_ref.clone(),
                commit = short
            ),
        }
        .into_owned();
        let summary = t!(
            "Merging in now: %{files} files changed on both sides, %{conflicts} conflicts · %{only} files only the base changed",
            files = comparison.files.len(),
            conflicts = comparison.conflicts(),
            only = comparison.base_only.len()
        )
        .into_owned();
        let header = bar(vec![
            v_flex()
                .flex_1()
                .min_w_0()
                .text_xs()
                .child(
                    div()
                        .truncate()
                        .font_medium()
                        .child(t!("Against %{base}", base = base_said).into_owned()),
                )
                .child(
                    div()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(summary),
                )
                .into_any_element(),
            close.into_any_element(),
        ]);

        let Some(file) = comparison.files.get(compare.file) else {
            return Some(
                v_flex()
                    .size_full()
                    .child(header)
                    .child(note(
                        t!(
                            "Nothing the branch changes has changed on %{base} since the branch left it, so it merges in cleanly.",
                            base = comparison.base_ref.clone()
                        )
                        .into_owned(),
                    ))
                    .into_any_element(),
            );
        };
        let count = comparison.files.len();
        let stepper = h_flex()
            .px_4()
            .py_1p5()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(shell::hairline(theme))
            .child(shell::code_chip(file.path.clone(), cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(file_said(file, compare.file, count)),
            )
            .child(
                Button::new("compare-prev")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronLeft)
                    .tooltip(t!("Previous File").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.base_compare_step(-1, cx))),
            )
            .child(
                Button::new("compare-next")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronRight)
                    .tooltip(t!("Next File").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.base_compare_step(1, cx))),
            );

        let body = match &file.merged {
            Err(skipped) => note(
                match skipped {
                    Skipped::DeletedOnBase => t!(
                        "%{base} deleted this file, which the branch changes: merging would stop on it.",
                        base = comparison.base_ref.clone()
                    ),
                    Skipped::DeletedOnBranch => t!(
                        "The branch deletes this file, which %{base} has changed: merging would stop on it.",
                        base = comparison.base_ref.clone()
                    ),
                    Skipped::NotText => t!("This file isn't text, so it isn't shown merged."),
                }
                .into_owned(),
            ),
            Ok(merged) => self.render_merged(compare, &comparison, merged, cx),
        };
        Some(
            v_flex()
                .size_full()
                .child(header)
                .child(stepper)
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element(),
        )
    }

    /// A file merged: its three panes, lined up block by block in one scroll.
    fn render_merged(
        &self,
        compare: &BaseCompare,
        comparison: &Comparison,
        merged: &Merged,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let layout = &merged.layout;
        let file_ix = compare.file;
        let title = |name: String| {
            div()
                .flex_1()
                .min_w_0()
                .px_3()
                .truncate()
                .font_medium()
                .child(name)
        };
        let titles = h_flex()
            .h(rems(1.9))
            .items_center()
            .text_xs()
            .bg(shell::recessed_colour(theme))
            .border_b_1()
            .border_color(shell::hairline(theme))
            .child(title(
                t!("%{base} now", base = comparison.base_ref.clone()).into_owned(),
            ))
            .child(div().flex_none().w(rems(1.75)))
            .child(title(t!("Merged").into_owned()))
            .child(div().flex_none().w(rems(1.75)))
            .child(title(compare.branch.clone()));

        // Where each block starts in the merged file, a conflict counting as the lines both started from.
        let mut result_starts = Vec::with_capacity(layout.blocks.len());
        let mut next = 1;
        for block in &layout.blocks {
            result_starts.push(next);
            next += match block {
                Block::Same { result, .. } | Block::Merged { result, .. } => result.len(),
                Block::Conflict { hunk, .. } => merged
                    .hunks
                    .get(*hunk)
                    .and_then(|hunk| hunk.base.as_deref())
                    .map_or(0, |base| base.lines().count()),
            };
        }
        let items = merge_items(layout, |block| {
            compare
                .unfolded
                .get(&(file_ix, block))
                .copied()
                .unwrap_or(0)
        });
        let rows = items.into_iter().map(|item| match item {
            MergeItem::Same { block, lines } => {
                let Some(Block::Same {
                    current,
                    result,
                    incoming,
                }) = layout.blocks.get(block)
                else {
                    return div().into_any_element();
                };
                v_flex()
                    .w_full()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .children(lines.filter_map(|offset| {
                        let text = layout.result.get(result.start + offset)?.as_str();
                        Some(
                            h_flex()
                                .w_full()
                                .items_stretch()
                                .child(div().flex_1().min_w_0().child(merge_line(
                                    current.start + offset + 1,
                                    text,
                                    cx,
                                )))
                                .child(merge_gutter(cx))
                                .child(div().flex_1().min_w_0().child(merge_line(
                                    result_starts[block] + offset,
                                    text,
                                    cx,
                                )))
                                .child(merge_gutter(cx))
                                .child(div().flex_1().min_w_0().child(merge_line(
                                    incoming.start + offset + 1,
                                    text,
                                    cx,
                                ))),
                        )
                    }))
                    .into_any_element()
            }
            MergeItem::Fold { block, lines } => h_flex()
                .id(SharedString::from(format!("compare-fold-{block}")))
                .w_full()
                .h(rems(1.6))
                .justify_center()
                .items_center()
                .bg(shell::recessed_colour(theme))
                .border_y_1()
                .border_color(shell::hairline(theme))
                .text_xs()
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|row| row.text_color(theme.foreground))
                .child(if lines.len() > MERGE_UNFOLD_STEP {
                    t!(
                        "⋯ %{n} unchanged lines · show %{step} more",
                        n = lines.len(),
                        step = MERGE_UNFOLD_STEP
                    )
                    .into_owned()
                } else {
                    t!("⋯ %{n} unchanged lines", n = lines.len()).into_owned()
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(compare) = &mut this.base_compare {
                        *compare.unfolded.entry((file_ix, block)).or_insert(0) += MERGE_UNFOLD_STEP;
                        cx.notify();
                    }
                }))
                .into_any_element(),
            MergeItem::Merged { block } => {
                let Some(Block::Merged {
                    from,
                    current,
                    result,
                    incoming,
                }) = layout.blocks.get(block)
                else {
                    return div().into_any_element();
                };
                let tint = match from {
                    MergedFrom::Current => theme.success,
                    MergedFrom::Incoming => theme.info,
                    MergedFrom::Both => theme.warning,
                };
                let column = |lines: &[String], range: &Range<usize>, first: usize| {
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .py_0p5()
                        .bg(tint.opacity(if range.is_empty() { 0.04 } else { 0.10 }))
                        .children(
                            lines
                                .get(range.clone())
                                .unwrap_or_default()
                                .iter()
                                .enumerate()
                                .map(|(n, line)| merge_line(first + n, line, cx)),
                        )
                };
                let carried = |shown: bool, arrow: &'static str| {
                    merge_gutter(cx)
                        .pt_0p5()
                        .bg(tint.opacity(0.10))
                        .text_color(tint)
                        .when(shown, |gutter| gutter.child(arrow))
                };
                h_flex()
                    .w_full()
                    .items_stretch()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(column(&layout.current, current, current.start + 1))
                    .child(carried(
                        matches!(from, MergedFrom::Current | MergedFrom::Both),
                        "»",
                    ))
                    .child(column(&layout.result, result, result_starts[block]))
                    .child(carried(
                        matches!(from, MergedFrom::Incoming | MergedFrom::Both),
                        "«",
                    ))
                    .child(column(&layout.incoming, incoming, incoming.start + 1))
                    .into_any_element()
            }
            MergeItem::Conflict { block, hunk } => {
                let (
                    Some(Block::Conflict {
                        current, incoming, ..
                    }),
                    Some(hunk),
                ) = (layout.blocks.get(block), merged.hunks.get(hunk))
                else {
                    return div().into_any_element();
                };
                conflict_coming(
                    hunk,
                    [current.start + 1, result_starts[block], incoming.start + 1],
                    &comparison.base_ref,
                    &compare.branch,
                    cx,
                )
            }
        });
        v_flex()
            .size_full()
            .child(titles)
            .child(
                v_flex()
                    .id("compare-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&compare.scroll)
                    .children(rows),
            )
            .into_any_element()
    }
}

/// A conflict merging the branch in now would stop on: each side shaded where it changed what both started from, and
/// between them what that was.
fn conflict_coming(
    hunk: &ConflictHunk,
    [current_line, result_line, incoming_line]: [usize; 3],
    base_ref: &str,
    branch: &str,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let current: Vec<&str> = lines_or_empty(&hunk.current);
    let incoming: Vec<&str> = lines_or_empty(&hunk.incoming);
    let started = hunk.base.as_deref().unwrap_or("");
    let started_lines: Vec<&str> = lines_or_empty(started);
    let current_changes = conflicts::changed_lines(started, &hunk.current);
    let incoming_changes = conflicts::changed_lines(started, &hunk.incoming);
    let unchanged: Vec<conflicts::LineChange> = started_lines
        .iter()
        .enumerate()
        .map(|(ix, _)| conflicts::LineChange {
            changed: false,
            was: Some(ix),
        })
        .collect();
    let detail = t!("conflict").into_owned();
    let pane = |pane: SidePane<'_>| {
        div()
            .flex_1()
            .min_w_0()
            .child(render_side_column(pane, None, cx))
    };
    let gutter = || {
        v_flex()
            .flex_none()
            .w(rems(1.75))
            .bg(theme.warning.opacity(0.10))
            .border_l_1()
            .border_r_1()
            .border_color(shell::hairline(theme))
    };
    let started_title = t!("Both started from").into_owned();
    v_flex()
        .w_full()
        .my_1()
        .border_y_1()
        .border_color(theme.warning)
        .child(
            h_flex()
                .w_full()
                .items_stretch()
                .child(pane(SidePane {
                    id: "compare-base-side",
                    title: base_ref,
                    detail: Some(&detail),
                    lines: &current,
                    from: &started_lines,
                    changes: &current_changes,
                    start_line_no: current_line,
                    tint: theme.success,
                    chosen: false,
                }))
                .child(gutter())
                .child(pane(SidePane {
                    id: "compare-started",
                    title: &started_title,
                    detail: None,
                    lines: &started_lines,
                    from: &started_lines,
                    changes: &unchanged,
                    start_line_no: result_line,
                    tint: theme.warning,
                    chosen: false,
                }))
                .child(gutter())
                .child(pane(SidePane {
                    id: "compare-branch-side",
                    title: branch,
                    detail: Some(&detail),
                    lines: &incoming,
                    from: &started_lines,
                    changes: &incoming_changes,
                    start_line_no: incoming_line,
                    tint: theme.info,
                    chosen: false,
                })),
        )
        .into_any_element()
}

/// The stepper's words for `file`, the `at`th of `count`.
fn file_said(file: &Compared, at: usize, count: usize) -> String {
    let what = match &file.merged {
        Ok(merged) if !merged.hunks.is_empty() => {
            t!("conflicts coming: %{n}", n = merged.hunks.len()).into_owned()
        }
        Ok(merged) => t!("merges cleanly, changes: %{n}", n = merged.layout.merged()).into_owned(),
        Err(_) => t!("can't be merged by lines").into_owned(),
    };
    t!(
        "File %{at} of %{count} · %{what}",
        at = at + 1,
        count = count,
        what = what
    )
    .into_owned()
}

/// Compares in the first of `source`'s clones that has its head commit.
fn compare(source: Source) -> Result<Comparison, String> {
    let root = match &source.head {
        None => source.roots.first().cloned(),
        Some(head) => source
            .roots
            .iter()
            .find(|root| redpen_core::clones::has_commit(root, head))
            .cloned(),
    }
    .ok_or_else(|| {
        t!("None of your clones of this repository has the pull request's head commit. Fetch it in one to compare.")
            .into_owned()
    })?;
    let head = match &source.head {
        Some(head) => Head::Commit(head),
        None => Head::WorkingTree,
    };
    base_compare::compare(&root, &source.base_ref, head).map_err(|error| error.to_string())
}
