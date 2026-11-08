use std::time::Duration;

use gpui_kit::*;

/// Draws every window, since hidden ones don't draw on their own.
fn redraw(cx: &mut AsyncApp) {
    cx.update(|cx| {
        for handle in cx.windows() {
            let _ = handle.update(cx, |_, window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
    });
}

/// Clicks at window coordinates, holding `modifiers`, by way of the same input path as a real mouse.
/// Scrolls what's at `x`, `y` by `dy` points, down when it's positive, as a trackpad would.
fn scroll(window: &mut Window, cx: &mut App, x: f32, y: f32, dy: f32) {
    let position = point(px(x), px(y));
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    // So what's under the pointer has been laid out, and takes the scroll.
    let _ = window.draw(cx);
    window.dispatch_event(
        PlatformInput::Scroll(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-dy))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::default(),
        }),
        cx,
    );
}

/// Presses at `from`, moves to `to` in steps with the button down, and lets go, as dragging does.
fn drag(window: &mut Window, cx: &mut App, from: (f32, f32), to: (f32, f32)) {
    let at = |x: f32, y: f32| point(px(x), px(y));
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: at(from.0, from.1),
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    let _ = window.draw(cx);
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: at(from.0, from.1),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    const STEPS: u32 = 8;
    for step in 1..=STEPS {
        let t = step as f32 / STEPS as f32;
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            }),
            cx,
        );
        let _ = window.draw(cx);
    }
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: at(to.0, to.1),
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
        cx,
    );
}

/// Moves the pointer to `x`, `y` and rests it there, as a hover does, for what shows on one such as a tooltip.
fn hover(window: &mut Window, cx: &mut App, x: f32, y: f32) {
    let position = point(px(x), px(y));
    for _ in 0..2 {
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
        let _ = window.draw(cx);
    }
}

fn click(window: &mut Window, cx: &mut App, x: f32, y: f32, modifiers: Modifiers) {
    let position = point(px(x), px(y));
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers,
        }),
        cx,
    );
    let _ = window.draw(cx);
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
        }),
        cx,
    );
}

/// Performs `REDPEN_KEYS` in the first window, saves a settled frame of the newest one (Settings, after
/// `cmd-,`) to `REDPEN_SHOT` and quits, so the UI can be driven
/// and checked without a screen or screen recording permission. Steps are separated by spaces: a key such as `j` or
/// `enter`, `click:X,Y` in window points (half the frame's pixels, which are 2x), with modifiers like `cmd-click:X,Y`,
/// `scroll:X,Y,DY` to scroll what's at that point by DY points (down, positive), as to reach the foot of Settings,
/// `hover:X,Y` to rest the pointer there, followed by `wait`s for a tooltip to show,
/// `wait` for half a second, or `window:last` (and `window:first`) to send what follows to the newest window, such as
/// Welcome or Settings, rather than the first.
pub fn capture(cx: &mut App) {
    let path = std::env::var("REDPEN_SHOT").expect("REDPEN_SHOT is not set");
    cx.spawn(async move |cx| {
        let frame = Duration::from_millis(100);
        for _ in 0..10 {
            redraw(cx);
            cx.background_executor().timer(frame).await;
        }
        // The keystroke parser wants a static string, and this process exits shortly.
        let keys = std::env::var("REDPEN_KEYS").unwrap_or_default().leak();
        let mut newest = false;
        for step in keys.split_whitespace() {
            if let Some(which) = step.strip_prefix("window:") {
                newest = which == "last";
                continue;
            }
            if step == "wait" {
                for _ in 0..5 {
                    redraw(cx);
                    cx.background_executor().timer(frame).await;
                }
                continue;
            }
            cx.update(|cx| {
                let windows = cx.windows();
                let target = if newest {
                    *windows.last().expect("no window")
                } else {
                    windows[0]
                };
                target
                    .update(cx, |_, window, cx| {
                        if let Some(place) = step.strip_prefix("scroll:") {
                            let mut parts = place
                                .split(',')
                                .map(|part| part.parse::<f32>().expect("scroll:X,Y,DY"));
                            let (x, y, dy) = (
                                parts.next().expect("X"),
                                parts.next().expect("Y"),
                                parts.next().expect("DY"),
                            );
                            scroll(window, cx, x, y, dy);
                            window.refresh();
                            let _ = window.draw(cx);
                            return;
                        }
                        if let Some(place) = step.strip_prefix("drag:") {
                            let n: Vec<f32> = place
                                .split(',')
                                .map(|part| part.parse().expect("drag:X1,Y1,X2,Y2"))
                                .collect();
                            drag(window, cx, (n[0], n[1]), (n[2], n[3]));
                            window.refresh();
                            let _ = window.draw(cx);
                            return;
                        }
                        if let Some(place) = step.strip_prefix("hover:") {
                            let (x, y) = place.split_once(',').expect("hover:X,Y");
                            hover(window, cx, x.parse().expect("X"), y.parse().expect("Y"));
                            window.refresh();
                            let _ = window.draw(cx);
                            return;
                        }
                        match step.split_once("click:") {
                            Some((held, place)) => {
                                let (x, y) = place.split_once(',').expect("click:X,Y");
                                let (x, y) = (x.parse().expect("X"), y.parse().expect("Y"));
                                // `cmd-` and the like, read as the modifiers of a keystroke, which wants a
                                // static string, like the keys above.
                                let modifiers = Keystroke::parse(format!("{held}a").leak())
                                    .expect("bad modifiers before click:")
                                    .modifiers;
                                click(window, cx, x, y, modifiers);
                            }
                            None => {
                                window.dispatch_keystroke(
                                    Keystroke::parse(step).expect("bad key"),
                                    cx,
                                );
                            }
                        }
                        window.refresh();
                        let _ = window.draw(cx);
                    })
                    .expect("window closed");
            });
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
        }
        // A hidden window isn't drawing, so keep it going for what takes frames to load.
        for _ in 0..10 {
            redraw(cx);
            cx.background_executor().timer(frame).await;
        }
        cx.update(|cx| {
            let window = *cx.windows().last().expect("no window");
            window
                .update(cx, |_, window, cx| {
                    window.refresh();
                    let _ = window.draw(cx);
                    window.render_to_image()
                })
                .expect("window closed")
                .expect("frame capture failed")
                .save(&path)
                .expect("failed to save screenshot");
            cx.quit();
        })
    })
    .detach();
}
