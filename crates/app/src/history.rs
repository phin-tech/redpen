//! The Log (`changes.log`, ⇧L in the changes, On the Diff): the clone's commits newest first, with the branches drawn
//! beside them as a graph, as JetBrains' Git Log shows them, and the selected commit's message and changes beside the
//! list. A box filters them, by words in the message, `author:` and `path:`. It's in place of the changes, as Compare
//! with the Base is, and reads the same clone: for Local Changes every branch in it, for a pull request its head and
//! its base. Commits are read a page at a time (`PAGE`), and the next page as the list nears its end.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::history::{self, Entry, Filter, GraphRow};
use rust_i18n::t;
use typecase::shell;

use crate::changes::ChangesView;

/// Commits read at a time.
const PAGE: usize = 200;
/// How wide each of the graph's lanes is, in rems.
const LANE: f32 = 0.75;
/// The most lanes drawn; past them, a row's graph is cut off.
const WIDEST: usize = 12;

/// The Log, while it's shown.
pub(crate) struct Log {
    /// The clone, once it's found.
    root: Option<PathBuf>,
    revs: Vec<String>,
    filter: Entity<InputState>,
    entries: Vec<Entry>,
    rows: Vec<GraphRow>,
    /// Every commit there is has been read.
    done: bool,
    /// A filter is on, which leaves gaps between the commits, so no graph is drawn.
    filtered: bool,
    reading: Option<Task<()>>,
    /// Counts each new filter, so a page read for an old one is dropped.
    asked: usize,
    failed: Option<String>,
    selected: Option<usize>,
    shown: Option<Shown>,
    scroll: UniformListScrollHandle,
    _filtering: Subscription,
}

/// The selected commit, as it's shown beside the list.
struct Shown {
    sha: String,
    message: Option<String>,
    changes: Option<Result<Entity<DiffState>, String>>,
    /// Redraws the Log as the commit's diff changes, as when a fold in it is opened.
    _redrawing: Option<Subscription>,
    _reading: Task<()>,
}

impl ChangesView {
    /// Shows the Log in place of the changes, or the changes again.
    pub fn toggle_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.log.take().is_some() {
            return cx.notify();
        }
        if self.conflicts.is_some() {
            return self.tell(t!("Not while resolving conflicts.").into_owned(), cx);
        }
        let source = match self.compare_source(cx) {
            Ok(source) => source,
            Err(said) => return self.tell(said, cx),
        };
        let revs = match &source.head {
            None => Vec::new(),
            Some(head) => vec![head.clone(), source.base_ref.clone()],
        };
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(
                t!("Filter: words in the message, author:name, path:folder").into_owned(),
            )
        });
        let filtering = cx.subscribe_in(
            &filter,
            window,
            |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => this.log_read(true, cx),
                    // Return goes back to the list, so its keys move through what the filter left.
                    InputEvent::PressEnter { .. } => this.state.focus_handle(cx).focus(window, cx),
                    _ => {}
                }
            },
        );
        // It and Compare with the Base each take the changes' place.
        self.base_compare = None;
        self.log = Some(Log {
            root: None,
            revs,
            filter,
            entries: Vec::new(),
            rows: Vec::new(),
            done: false,
            filtered: false,
            reading: None,
            asked: 0,
            failed: None,
            selected: None,
            shown: None,
            scroll: UniformListScrollHandle::new(),
            _filtering: filtering,
        });
        // The clone is found once, as the first page is read.
        let task = cx.background_spawn(async move {
            match &source.head {
                None => source.roots.first().cloned(),
                Some(head) => source
                    .roots
                    .iter()
                    .find(|root| redpen_core::clones::has_commit(root, head))
                    .cloned(),
            }
        });
        cx.spawn(async move |this, cx| {
            let root = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(log) = &mut this.log else {
                    return;
                };
                match root {
                    Some(root) => {
                        log.root = Some(root);
                        this.log_read(true, cx);
                    }
                    None => {
                        log.failed = Some(
                            t!("None of your clones of this repository has the pull request's head commit. Fetch it in one to see its log.")
                                .into_owned(),
                        );
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn log_shown(&self) -> bool {
        self.log.is_some()
    }

    /// Reads the next page of commits, or with `afresh` the first, for the filter as it is now.
    fn log_read(&mut self, afresh: bool, cx: &mut Context<Self>) {
        let Some(log) = &mut self.log else {
            return;
        };
        let Some(root) = log.root.clone() else {
            return;
        };
        if afresh {
            log.asked += 1;
            log.entries.clear();
            log.rows.clear();
            log.done = false;
            log.selected = None;
            log.shown = None;
        } else if log.done || log.reading.is_some() {
            return;
        }
        let asked = log.asked;
        let filter = Filter::read(&log.filter.read(cx).value());
        log.filtered = filter != Filter::default();
        let revs = log.revs.clone();
        let skip = log.entries.len();
        let task = cx.background_spawn(async move {
            let revs: Vec<&str> = revs.iter().map(String::as_str).collect();
            history::log(&root, &revs, &filter, skip, PAGE)
        });
        log.reading = Some(cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(log) = &mut this.log else {
                    return;
                };
                if log.asked != asked {
                    return;
                }
                log.reading = None;
                match read {
                    Ok(page) => {
                        log.done = page.len() < PAGE;
                        log.entries.extend(page);
                        // The lanes depend on every commit above, so they're laid out again whole.
                        log.rows = history::graph(&log.entries);
                        log.failed = None;
                        if log.selected.is_none() && !log.entries.is_empty() {
                            this.log_select(0, cx);
                        }
                    }
                    Err(error) => log.failed = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    /// Selects commit `ix`, and reads its message and changes.
    fn log_select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(log) = &mut self.log else {
            return;
        };
        let (Some(root), Some(entry)) = (log.root.clone(), log.entries.get(ix)) else {
            return;
        };
        log.selected = Some(ix);
        log.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        if log
            .shown
            .as_ref()
            .is_some_and(|shown| shown.sha == entry.sha)
        {
            return cx.notify();
        }
        let sha = entry.sha.clone();
        let reading = sha.clone();
        let task = cx.background_spawn(async move {
            let message = history::message(&root, &reading).ok();
            let changes = history::changes(&root, &reading).map_err(|error| error.to_string());
            (message, changes)
        });
        let read = cx.spawn(async move |this, cx| {
            let (message, changes) = task.await;
            let _ = this.update(cx, |this, cx| {
                let files = changes
                    .and_then(|text| DiffFile::parse(&text).map_err(|error| error.to_string()));
                let changes = files.map(|files| {
                    cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Unified))
                });
                let redrawing = changes
                    .as_ref()
                    .ok()
                    .map(|state| cx.observe(state, |_, _, cx| cx.notify()));
                if let Some(shown) = this.log.as_mut().and_then(|log| log.shown.as_mut())
                    && shown.sha == sha
                {
                    shown.message = message;
                    shown.changes = Some(changes);
                    shown._redrawing = redrawing;
                    cx.notify();
                }
            });
        });
        log.shown = Some(Shown {
            sha: entry.sha.clone(),
            message: None,
            changes: None,
            _redrawing: None,
            _reading: read,
        });
        cx.notify();
    }

    /// Selects the next (`by` 1) or previous (-1) commit.
    pub fn log_step(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(log) = &self.log else {
            return;
        };
        if log.entries.is_empty() {
            return;
        }
        let at = log.selected.map_or(0, |ix| {
            (ix as isize + by).clamp(0, log.entries.len() as isize - 1) as usize
        });
        self.log_select(at, cx);
    }

    /// The Log, in place of the changes, while it's shown.
    pub(crate) fn render_log(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let log = self.log.as_ref()?;
        let theme = cx.theme();
        let bar = h_flex()
            .px_3()
            .py_1p5()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(shell::hairline(theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&log.filter).small().h(rems(1.75))),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(if log.done {
                        t!("%{n} commits", n = log.entries.len()).into_owned()
                    } else {
                        t!("%{n} commits so far", n = log.entries.len()).into_owned()
                    }),
            )
            .child(
                Button::new("log-close")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip(t!("Back to the Changes").into_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_log(window, cx))),
            );

        let list = if let Some(failed) = &log.failed {
            div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(failed.clone())
                .into_any_element()
        } else if log.entries.is_empty() {
            div()
                .p_4()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(if log.reading.is_some() || log.root.is_none() {
                    t!("Reading the log…").into_owned()
                } else {
                    t!("No commits match the filter.").into_owned()
                })
                .into_any_element()
        } else {
            let lanes = if log.filtered {
                0
            } else {
                log.rows
                    .iter()
                    .map(|row| row.width)
                    .max()
                    .unwrap_or(1)
                    .min(WIDEST)
            };
            uniform_list(
                "log-commits",
                log.entries.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    let Some(log) = &this.log else {
                        return Vec::new();
                    };
                    // Nearing the end of what's read, the next page is asked for.
                    let more = range.end + PAGE / 4 >= log.entries.len() && !log.done;
                    let rows = range
                        .filter_map(|ix| {
                            let entry = log.entries.get(ix)?;
                            let row = log.rows.get(ix)?;
                            Some(commit_row(
                                ix,
                                entry,
                                row,
                                this.rem * LANE,
                                lanes,
                                log.selected == Some(ix),
                                cx,
                            ))
                        })
                        .collect::<Vec<_>>();
                    if more {
                        cx.defer_in(window, |this, _, cx| this.log_read(false, cx));
                    }
                    rows
                }),
            )
            .track_scroll(&log.scroll)
            .size_full()
            .into_any_element()
        };

        let detail = match &log.shown {
            None => div().into_any_element(),
            Some(shown) => {
                let entry = log.selected.and_then(|ix| log.entries.get(ix));
                let heading = v_flex()
                    .px_4()
                    .py_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(shell::hairline(theme))
                    .children(entry.map(|entry| {
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(shell::code_chip(
                                entry.sha[..entry.sha.len().min(10)].to_string(),
                                cx,
                            ))
                            .child(entry.author.clone())
                            .child(
                                jiff::Timestamp::from_second(entry.time)
                                    .map(|time| time.strftime("%Y-%m-%d %H:%M").to_string())
                                    .unwrap_or_default(),
                            )
                    }))
                    .child(
                        div().text_sm().whitespace_normal().child(
                            shown
                                .message
                                .clone()
                                .or_else(|| entry.map(|entry| entry.subject.clone()))
                                .unwrap_or_default(),
                        ),
                    );
                let changes = match &shown.changes {
                    None => div()
                        .p_4()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t!("Reading the commit's changes…").into_owned())
                        .into_any_element(),
                    Some(Err(said)) => div()
                        .p_4()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(said.clone())
                        .into_any_element(),
                    Some(Ok(state)) if state.read(cx).files().is_empty() => div()
                        .p_4()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t!("This commit changes no files.").into_owned())
                        .into_any_element(),
                    Some(Ok(state)) => Diff::new(state)
                        .soft_wrap(true)
                        .size_full()
                        .into_any_element(),
                };
                v_flex()
                    .size_full()
                    .child(heading)
                    .child(div().flex_1().min_h_0().child(changes))
                    .into_any_element()
            }
        };

        Some(
            v_flex()
                .size_full()
                .child(bar)
                .child(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .h_full()
                                .w(relative(0.45))
                                .flex_none()
                                .border_r_1()
                                .border_color(shell::hairline(theme))
                                .track_focus(&self.state.focus_handle(cx))
                                .child(list),
                        )
                        .child(div().flex_1().min_w_0().h_full().child(detail)),
                )
                .into_any_element(),
        )
    }
}

/// One commit's row: its place in the graph, the branches and tags at it, its subject, author and age.
fn commit_row(
    ix: usize,
    entry: &Entry,
    row: &GraphRow,
    lane_width: Pixels,
    lanes: usize,
    selected: bool,
    cx: &mut Context<ChangesView>,
) -> AnyElement {
    let theme = cx.theme();
    let colours = Rc::new([
        theme.primary,
        theme.success,
        theme.info,
        theme.warning,
        theme.danger,
    ]);
    let row = row.clone();
    let graph = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint_graph(&row, bounds, lane_width, &colours, window),
    )
    .flex_none()
    .w(lane_width * lanes as f32)
    .h_full();
    let refs = entry.refs.iter().map(|name| {
        let head = name.starts_with("HEAD");
        let tag = name.starts_with("tag: ");
        div()
            .flex_none()
            .px_1()
            .rounded_sm()
            .text_xs()
            .bg(if head {
                theme.primary.opacity(0.18)
            } else if tag {
                theme.warning.opacity(0.18)
            } else {
                theme.info.opacity(0.15)
            })
            .child(name.strip_prefix("tag: ").unwrap_or(name).to_string())
    });
    h_flex()
        .id(("log-row", ix))
        .w_full()
        .h(rems(1.6))
        .px_2()
        .gap_2()
        .items_center()
        .text_xs()
        .cursor_pointer()
        .when(selected, |row| row.bg(theme.list_active))
        .when(!selected, |row| row.hover(|row| row.bg(theme.list_hover)))
        .when(lanes > 0, |row| row.child(graph))
        .children(refs)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(entry.subject.clone()),
        )
        .child(
            div()
                .flex_none()
                .max_w(rems(8.))
                .truncate()
                .text_color(theme.muted_foreground)
                .child(entry.author.clone()),
        )
        .child(
            div()
                .flex_none()
                .w(rems(2.5))
                .text_right()
                .text_color(theme.muted_foreground)
                .child(
                    jiff::Timestamp::from_second(entry.time)
                        .map(crate::view::age)
                        .unwrap_or_default(),
                ),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.log_select(ix, cx)))
        .into_any_element()
}

/// Draws a row's lanes: each passing straight down, those coming into the commit from above, those leaving it for its
/// parents below, and the commit itself as a dot, each lane in a colour of its own.
fn paint_graph(
    row: &GraphRow,
    bounds: Bounds<Pixels>,
    lane: Pixels,
    colours: &[Hsla; 5],
    window: &mut Window,
) {
    let x = |ix: usize| bounds.left() + lane * (ix as f32 + 0.5);
    let (top, bottom) = (bounds.top(), bounds.bottom());
    let middle = top + bounds.size.height / 2.;
    let colour = |ix: usize| colours[ix % colours.len()];
    let line = |from: Point<Pixels>, to: Point<Pixels>, colour: Hsla, window: &mut Window| {
        if from.x > bounds.right() || to.x > bounds.right() {
            return;
        }
        let mut path = PathBuilder::stroke(px(1.5));
        path.move_to(from);
        if from.x == to.x {
            path.line_to(to);
        } else {
            // Bends from one lane into another, as a curve rather than a corner.
            path.curve_to(to, point(from.x, to.y));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, colour);
        }
    };
    for &ix in &row.through {
        line(point(x(ix), top), point(x(ix), bottom), colour(ix), window);
    }
    for &ix in &row.into {
        line(
            point(x(ix), top),
            point(x(row.lane), middle),
            colour(ix),
            window,
        );
    }
    for &ix in &row.out {
        line(
            point(x(row.lane), middle),
            point(x(ix), bottom),
            colour(ix),
            window,
        );
    }
    if x(row.lane) < bounds.right() {
        let radius = px(3.5);
        let dot = Bounds::new(
            point(x(row.lane) - radius, middle - radius),
            size(radius * 2., radius * 2.),
        );
        window.paint_quad(fill(dot, colour(row.lane)).corner_radii(radius));
    }
}
