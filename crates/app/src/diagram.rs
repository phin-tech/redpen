//! Native GPUI interactive flow diagram for guided tours: layered node cards with smooth vector edges, semantic
//! change-status styling, live active-stop sync, clickable stop navigation, and an expandable zoomed modal view for
//! complex diagrams.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use redpen_core::tours::{Diagram, NodeKind};
use rust_i18n::t;

/// Callback invoked when the user clicks a diagram node linked to a stop (receives the zero-based stop index).
pub type OnStop = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Computed geometry for a single node box inside the diagram canvas.
#[derive(Clone, Copy)]
struct NodeRect {
    x: Pixels,
    y: Pixels,
    w: Pixels,
    h: Pixels,
}

impl NodeRect {
    fn right_center(&self) -> Point<Pixels> {
        point(self.x + self.w, self.y + self.h * 0.5)
    }

    fn left_center(&self) -> Point<Pixels> {
        point(self.x, self.y + self.h * 0.5)
    }

    fn bottom_center(&self) -> Point<Pixels> {
        point(self.x + self.w * 0.5, self.y + self.h)
    }

    fn top_center(&self) -> Point<Pixels> {
        point(self.x + self.w * 0.5, self.y)
    }
}

/// Edge geometry shared between the vector canvas and the positioned label chips.
#[derive(Clone)]
struct DrawnEdge {
    start: Point<Pixels>,
    c1: Point<Pixels>,
    c2: Point<Pixels>,
    end: Point<Pixels>,
    mid: Point<Pixels>,
    /// Direction of the arrowhead tip at `end` (unit vector).
    dir: (f32, f32),
    dashed: bool,
    highlighted: bool,
    label: Option<String>,
}

/// Evaluates a cubic Bézier curve at `t = 0.5` for centering edge labels cleanly on the curve.
fn bezier_mid(
    p0: Point<Pixels>,
    p1: Point<Pixels>,
    p2: Point<Pixels>,
    p3: Point<Pixels>,
) -> Point<Pixels> {
    let x = (f32::from(p0.x) + 3. * f32::from(p1.x) + 3. * f32::from(p2.x) + f32::from(p3.x)) / 8.;
    let y = (f32::from(p0.y) + 3. * f32::from(p1.y) + 3. * f32::from(p2.y) + f32::from(p3.y)) / 8.;
    point(px(x), px(y))
}

/// Renders the compact semantic legend showing only the node kinds present in `diagram`.
fn render_legend(diagram: &Diagram, cx: &App) -> Vec<AnyElement> {
    let theme = cx.theme();
    let kinds_order = [
        (NodeKind::Added, "+", t!("Added"), theme.success),
        (NodeKind::Changed, "~", t!("Changed"), theme.primary),
        (NodeKind::Removed, "−", t!("Removed"), theme.danger),
        (
            NodeKind::Context,
            "·",
            t!("Context"),
            theme.muted_foreground,
        ),
    ];
    kinds_order
        .into_iter()
        .filter(|(kind, _, _, _)| diagram.nodes.iter().any(|node| node.kind == *kind))
        .map(|(_, glyph, label, color)| {
            h_flex()
                .items_center()
                .gap_1()
                .text_size(rems(0.68))
                .text_color(theme.muted_foreground)
                .child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .font_semibold()
                        .text_color(color)
                        .child(glyph),
                )
                .child(label.into_owned())
                .into_any_element()
        })
        .collect()
}

/// Renders the positioned node+edge canvas at `scale` (1.0 inline; higher or lower inside the expanded modal).
#[allow(clippy::too_many_arguments)]
fn render_canvas(
    scope: &'static str,
    diagram: &Diagram,
    stop_titles: &[String],
    active_stop: Option<usize>,
    rem: Pixels,
    scale: f32,
    surface: Hsla,
    on_stop: OnStop,
    cx: &App,
) -> Option<(Pixels, Pixels, AnyElement)> {
    let theme = cx.theme();
    let hairline = typecase::shell::hairline(theme);
    let layout = diagram.layout();
    if layout.columns.is_empty() {
        return None;
    }

    let has_detail = diagram.nodes.iter().any(|node| node.detail.is_some());
    let has_labels = diagram.edges.iter().any(|edge| edge.label.is_some());
    let has_under_arc = layout.edges.iter().any(|edge| {
        edge.is_back_edge || layout.placements[edge.to].col > layout.placements[edge.from].col + 1
    });

    let (base_label, base_detail, note_scale) = match crate::settings::current(cx).note_size {
        redpen_core::NoteSize::Smaller => (0.75_f32, 0.68_f32, 0.96_f32),
        redpen_core::NoteSize::Same => (0.82_f32, 0.72_f32, 1.0_f32),
        redpen_core::NoteSize::Larger => (0.92_f32, 0.80_f32, 1.10_f32),
    };
    let effective = note_scale * scale;
    let node_label_size = rems(base_label * scale);
    let node_detail_size = rems(base_detail * scale);
    let edge_label_size = rems(0.65 * scale.clamp(0.9, 1.25));
    let node_w = rem * (9.8 * effective);
    let node_h = rem * (if has_detail { 3.35 } else { 2.4 } * effective);
    let col_gap = rem * (if has_labels { 4.2 } else { 2.1 } * scale);
    let row_gap = rem * (0.8 * scale);
    let pad_x = rem * (0.45 * scale);
    let pad_y = rem * (0.5 * scale);

    let max_rows = layout.columns.iter().map(Vec::len).max().unwrap_or(1);
    let content_h = node_h * max_rows as f32 + row_gap * max_rows.saturating_sub(1) as f32;
    let total_w = pad_x * 2.
        + node_w * layout.columns.len() as f32
        + col_gap * layout.columns.len().saturating_sub(1) as f32;
    let extra_bottom = if has_under_arc {
        rem * (2.2 * scale)
    } else {
        px(0.)
    };
    let total_h = pad_y * 2. + content_h + extra_bottom;

    // Position every node, centering shorter columns vertically so fan-out / fan-in shapes stay balanced.
    let mut rects = vec![
        NodeRect {
            x: px(0.),
            y: px(0.),
            w: node_w,
            h: node_h,
        };
        diagram.nodes.len()
    ];
    for (col_idx, col_nodes) in layout.columns.iter().enumerate() {
        let col_h =
            node_h * col_nodes.len() as f32 + row_gap * col_nodes.len().saturating_sub(1) as f32;
        let top_offset = pad_y + (content_h - col_h) * 0.5;
        let x = pad_x + (node_w + col_gap) * col_idx as f32;
        for (row_idx, &node_idx) in col_nodes.iter().enumerate() {
            let y = top_offset + (node_h + row_gap) * row_idx as f32;
            rects[node_idx] = NodeRect {
                x,
                y,
                w: node_w,
                h: node_h,
            };
        }
    }

    // Build Bezier routes for every edge.
    let mut drawn_edges: Vec<DrawnEdge> = Vec::with_capacity(layout.edges.len());
    let arc_y = pad_y + content_h + rem * (1.55 * scale);
    for layout_edge in &layout.edges {
        let edge = &diagram.edges[layout_edge.edge_index];
        let from_rect = rects[layout_edge.from];
        let to_rect = rects[layout_edge.to];
        let from_place = layout.placements[layout_edge.from];
        let to_place = layout.placements[layout_edge.to];
        let highlighted = active_stop.is_some()
            && (diagram.nodes[layout_edge.from].stop == active_stop
                || diagram.nodes[layout_edge.to].stop == active_stop);

        // Route both back-edges AND forward edges that skip intermediate columns underneath the row band so they
        // never slice through middle nodes or collide with their text.
        let skips_column = !layout_edge.is_back_edge && to_place.col > from_place.col + 1;
        let (start, c1, c2, end, dir) = if layout_edge.is_back_edge || skips_column {
            let s = from_rect.bottom_center();
            let e = point(
                to_rect.bottom_center().x,
                to_rect.bottom_center().y + px(2.),
            );
            let c1 = point(s.x, arc_y);
            let c2 = point(e.x, arc_y);
            (s, c1, c2, e, (0., -1.))
        } else if from_place.col < to_place.col {
            let s = from_rect.right_center();
            let e = point(to_rect.left_center().x - px(2.), to_rect.left_center().y);
            let span = (f32::from(e.x) - f32::from(s.x)).max(f32::from(rem * 1.2));
            let dx = px(span * 0.45);
            let c1 = point(s.x + dx, s.y);
            let c2 = point(e.x - dx, e.y);
            (s, c1, c2, e, (1., 0.))
        } else if from_place.row < to_place.row {
            let s = from_rect.bottom_center();
            let e = point(to_rect.top_center().x, to_rect.top_center().y - px(2.));
            let dy = px(((f32::from(e.y) - f32::from(s.y)) * 0.45).max(8.));
            (s, point(s.x, s.y + dy), point(e.x, e.y - dy), e, (0., 1.))
        } else {
            let s = from_rect.top_center();
            let e = point(
                to_rect.bottom_center().x,
                to_rect.bottom_center().y + px(2.),
            );
            let dy = px(((f32::from(s.y) - f32::from(e.y)) * 0.45).max(8.));
            (s, point(s.x, s.y - dy), point(e.x, e.y + dy), e, (0., -1.))
        };
        let mid = bezier_mid(start, c1, c2, end);
        drawn_edges.push(DrawnEdge {
            start,
            c1,
            c2,
            end,
            mid,
            dir,
            dashed: edge.dashed,
            highlighted,
            label: edge.label.clone(),
        });
    }

    let edge_color = theme.muted_foreground;
    let active_color = theme.primary;
    let canvas_edges = drawn_edges.clone();
    let edge_canvas = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let origin = bounds.origin;
            for edge in &canvas_edges {
                let color = if edge.highlighted {
                    active_color.opacity(0.9)
                } else if edge.dashed {
                    edge_color.opacity(0.45)
                } else {
                    edge_color.opacity(0.6)
                };
                let stroke = if edge.highlighted { px(1.75) } else { px(1.25) };
                let mut builder = PathBuilder::stroke(stroke);
                if edge.dashed {
                    builder = builder.dash_array(&[px(4.), px(3.)]);
                }
                let s = origin + edge.start;
                let c1 = origin + edge.c1;
                let c2 = origin + edge.c2;
                let e = origin + edge.end;
                builder.move_to(s);
                builder.cubic_bezier_to(e, c1, c2);
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }

                // Crisp filled arrowhead oriented along `edge.dir`.
                let (dx, dy) = edge.dir;
                let (px_n, py_n) = (-dy, dx);
                let head_len = 6.0_f32;
                let head_half = 3.2_f32;
                let tip = point(e.x + px(dx * 1.5), e.y + px(dy * 1.5));
                let left = point(
                    tip.x - px(dx * head_len - px_n * head_half),
                    tip.y - px(dy * head_len - py_n * head_half),
                );
                let right = point(
                    tip.x - px(dx * head_len + px_n * head_half),
                    tip.y - px(dy * head_len + py_n * head_half),
                );
                let mut arrow = PathBuilder::fill();
                arrow.move_to(tip);
                arrow.line_to(left);
                arrow.line_to(right);
                arrow.close();
                if let Ok(path) = arrow.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();

    // Non-interactive edge label chips painted before nodes so they never intercept clicks on node edges.
    let label_w = rem * (6.5 * scale);
    let label_h = rem * (1.25 * scale.clamp(0.9, 1.25));
    let label_elements: Vec<AnyElement> = drawn_edges
        .iter()
        .filter_map(|edge| {
            let text = edge.label.as_ref()?;
            Some(
                div()
                    .absolute()
                    .left(edge.mid.x - label_w * 0.5)
                    .top(edge.mid.y - label_h * 0.5)
                    .w(label_w)
                    .h(label_h)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_md()
                            .bg(surface)
                            .border_1()
                            .border_color(if edge.highlighted {
                                theme.primary.opacity(0.45)
                            } else {
                                hairline
                            })
                            .text_size(edge_label_size)
                            .text_color(if edge.highlighted {
                                theme.primary
                            } else {
                                theme.muted_foreground
                            })
                            .truncate()
                            .child(text.clone()),
                    )
                    .into_any_element(),
            )
        })
        .collect();

    // Interactive GPUI node cards painted last so every pixel of a stop-linked node receives clicks cleanly.
    let badge_size = rems(1.05 * scale.clamp(0.95, 1.2));
    let badge_text = rems(0.62 * scale.clamp(0.95, 1.2));
    let node_elements: Vec<AnyElement> = diagram
        .nodes
        .iter()
        .enumerate()
        .map(|(idx, node)| {
            let rect = rects[idx];
            let active = active_stop.is_some() && node.stop == active_stop;
            let (bg, border, cue) = match node.kind {
                NodeKind::Added => (
                    theme.success.opacity(if active { 0.16 } else { 0.09 }),
                    theme.success.opacity(0.5),
                    Some(("+", theme.success)),
                ),
                NodeKind::Changed => (
                    theme.primary.opacity(if active { 0.16 } else { 0.09 }),
                    theme.primary.opacity(0.5),
                    Some(("~", theme.primary)),
                ),
                NodeKind::Removed => (
                    theme.danger.opacity(if active { 0.14 } else { 0.08 }),
                    theme.danger.opacity(0.45),
                    Some(("−", theme.danger)),
                ),
                NodeKind::Context => (
                    if active {
                        theme.primary.opacity(0.12)
                    } else {
                        theme.background
                    },
                    hairline,
                    None,
                ),
            };
            let click_stop = node.stop;
            let on_stop = on_stop.clone();
            let stop_tip =
                click_stop.map(
                    |stop_num| match stop_titles.get(stop_num.saturating_sub(1)) {
                        Some(title) if !title.is_empty() => t!(
                            "Jump to stop %{number}: %{title}",
                            number = stop_num,
                            title = title
                        )
                        .into_owned(),
                        _ => t!("Jump to stop %{number}", number = stop_num).into_owned(),
                    },
                );
            v_flex()
                .id((scope, idx))
                .absolute()
                .left(rect.x)
                .top(rect.y)
                .w(rect.w)
                .h(rect.h)
                .px_2p5()
                .py_1p5()
                .justify_center()
                .gap_0p5()
                .rounded_lg()
                .bg(bg)
                .when_else(
                    active,
                    |box_el| box_el.border_2().border_color(theme.primary),
                    |box_el| box_el.border_1().border_color(border),
                )
                .when_some(click_stop, |box_el, stop_num| {
                    let tip = stop_tip.clone().unwrap_or_default();
                    box_el
                        .hover(|el| el.bg(theme.list_hover).border_color(theme.primary))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_click(move |_, window, cx| {
                            on_stop(stop_num.saturating_sub(1), window, cx);
                        })
                })
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .when_some(cue, |row, (glyph, color)| {
                            row.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_semibold()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(color)
                                    .child(glyph),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(node_label_size)
                                .font_semibold()
                                .when_else(
                                    node.kind == NodeKind::Removed,
                                    |label| label.line_through().text_color(theme.muted_foreground),
                                    |label| label.text_color(theme.foreground),
                                )
                                .child(node.label.clone()),
                        )
                        .when_some(node.stop, |row, stop_num| {
                            row.child(
                                div()
                                    .flex_none()
                                    .w(badge_size)
                                    .h(badge_size)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .text_size(badge_text)
                                    .font_semibold()
                                    .when_else(
                                        active,
                                        |b| {
                                            b.bg(theme.primary).text_color(theme.primary_foreground)
                                        },
                                        |b| b.bg(theme.muted).text_color(theme.muted_foreground),
                                    )
                                    .child(stop_num.to_string()),
                            )
                        }),
                )
                .when_some(node.detail.clone(), |box_el, detail| {
                    box_el.child(
                        div()
                            .text_size(node_detail_size)
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(detail),
                    )
                })
                .into_any_element()
        })
        .collect();

    let canvas_el = div()
        .relative()
        .w(total_w)
        .h(total_h)
        .child(edge_canvas)
        .children(label_elements)
        .children(node_elements)
        .into_any_element();
    Some((total_w, total_h, canvas_el))
}

/// Opens a spacious modal dialog showing `diagram` with zoom controls and full X/Y scrolling. Clicking any
/// stop-linked node inside the expanded diagram closes the modal and jumps straight to that stop.
pub fn open_expanded(
    diagram: Diagram,
    stop_titles: Vec<String>,
    active_stop: Option<usize>,
    on_stop: OnStop,
    window: &mut Window,
    cx: &mut App,
) {
    let zoom = Rc::new(Cell::new(1.2_f32));
    let caption = diagram
        .caption
        .clone()
        .unwrap_or_else(|| t!("Flow Diagram").into_owned());
    let has_clickable = diagram.nodes.iter().any(|node| node.stop.is_some());

    window.open_dialog(cx, move |dialog, window, cx| {
        let rem = window.rem_size();
        let viewport = window.viewport_size();
        let dialog_w = (viewport.width - rem * 4.).clamp(rem * 32., rem * 68.);
        let max_canvas_h = (viewport.height - rem * 13.).clamp(rem * 16., rem * 42.);

        let scale = zoom.get();
        let pct = format!("{}%", (scale * 100.).round() as i32);
        let zoom_out = zoom.clone();
        let zoom_reset = zoom.clone();
        let zoom_in = zoom.clone();

        let on_stop_close: OnStop = {
            let on_stop = on_stop.clone();
            Rc::new(move |index, window, cx| {
                window.close_dialog(cx);
                on_stop(index, window, cx);
            })
        };

        let theme = cx.theme();
        let surface = typecase::shell::recessed_colour(theme);
        let hairline = typecase::shell::hairline(theme);
        let legend = render_legend(&diagram, cx);
        let canvas = render_canvas(
            "expanded-diagram-node",
            &diagram,
            &stop_titles,
            active_stop,
            rem,
            scale,
            surface,
            on_stop_close,
            cx,
        );

        let toolbar = h_flex()
            .items_center()
            .gap_2()
            .child(h_flex().items_center().gap_2p5().children(legend))
            .child(div().flex_1())
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("diagram-zoom-out")
                            .outline()
                            .xsmall()
                            .label("−")
                            .disabled(scale <= 0.76)
                            .tooltip(t!("Zoom Out").into_owned())
                            .on_click(move |_, window, _| {
                                zoom_out.set((zoom_out.get() - 0.15).max(0.75));
                                window.refresh();
                            }),
                    )
                    .child(
                        Button::new("diagram-zoom-reset")
                            .ghost()
                            .xsmall()
                            .label(pct)
                            .tooltip(t!("Reset Zoom").into_owned())
                            .on_click(move |_, window, _| {
                                zoom_reset.set(1.0);
                                window.refresh();
                            }),
                    )
                    .child(
                        Button::new("diagram-zoom-in")
                            .outline()
                            .xsmall()
                            .label("+")
                            .disabled(scale >= 1.74)
                            .tooltip(t!("Zoom In").into_owned())
                            .on_click(move |_, window, _| {
                                zoom_in.set((zoom_in.get() + 0.15).min(1.75));
                                window.refresh();
                            }),
                    ),
            );

        dialog
            .w(dialog_w)
            .title(caption.clone())
            .child(
                v_flex()
                    .gap_2p5()
                    .child(toolbar)
                    .child(
                        div()
                            .id("expanded-diagram-scroll")
                            .w_full()
                            .max_h(max_canvas_h)
                            .p_3()
                            .rounded_lg()
                            .bg(surface)
                            .border_1()
                            .border_color(hairline)
                            .overflow_scroll()
                            .when_some(canvas, |box_el, (_, _, el)| box_el.child(el)),
                    )
                    .when(has_clickable, |col| {
                        col.child(
                            div().text_xs().text_color(theme.muted_foreground).child(
                                t!("Click any numbered node to jump to its stop.").into_owned(),
                            ),
                        )
                    }),
            )
            .footer(
                DialogFooter::new().child(
                    DialogClose::new().trigger(|button| button.label(t!("Close").into_owned())),
                ),
            )
    });
}

/// Renders an interactive flow diagram with a header, semantic legend, expand button, vector edges, and clickable
/// stop-linked nodes. `active_stop` is 1-based (matching `DiagramNode::stop`) so the current tour stop lights up live.
/// `surface` is the background colour behind the diagram, used to mask edge strokes behind label chips.
#[allow(clippy::too_many_arguments)]
pub fn render_diagram(
    id: impl Into<ElementId>,
    diagram: &Diagram,
    stop_titles: &[String],
    active_stop: Option<usize>,
    rem: Pixels,
    surface: Hsla,
    header_trailing: Option<AnyElement>,
    on_stop: OnStop,
    cx: &App,
) -> AnyElement {
    let Some((_, _, canvas_el)) = render_canvas(
        "diagram-node",
        diagram,
        stop_titles,
        active_stop,
        rem,
        1.0,
        surface,
        on_stop.clone(),
        cx,
    ) else {
        return Empty.into_any_element();
    };

    let theme = cx.theme();
    let legend_items = render_legend(diagram, cx);
    let caption = diagram
        .caption
        .clone()
        .unwrap_or_else(|| t!("Flow").into_owned());

    let expand_diagram = diagram.clone();
    let expand_titles = stop_titles.to_vec();
    let expand_on_stop = on_stop;
    let expand = Button::new("tour-diagram-expand")
        .ghost()
        .xsmall()
        .icon(IconName::Maximize)
        .accessibility_label(t!("Expand Diagram").into_owned())
        .tooltip(t!("Expand Diagram").into_owned())
        .on_click(move |_, window, cx| {
            open_expanded(
                expand_diagram.clone(),
                expand_titles.clone(),
                active_stop,
                expand_on_stop.clone(),
                window,
                cx,
            );
        });

    v_flex()
        .id(id.into())
        .gap_1p5()
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(theme.muted_foreground)
                        .child(caption),
                )
                .child(div().flex_1())
                .child(h_flex().items_center().gap_2p5().children(legend_items))
                .child(expand)
                .children(header_trailing),
        )
        .child(
            div()
                .id("tour-diagram-scroll")
                .w_full()
                .overflow_x_scroll()
                .child(canvas_el),
        )
        .into_any_element()
}
