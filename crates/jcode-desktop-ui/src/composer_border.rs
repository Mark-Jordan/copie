//! Flowing light edge painted around the composer in glass themes.
//!
//! Glass palettes leave the composer's flat border almost invisible against
//! the translucent surface, so the box loses its boundary. This leaf view
//! paints the edge instead: a top-lit accent ring, a soft halo, and a
//! highlight band that glides across the ring. It ticks on the shared
//! animation grid and notifies only itself, so the composer around it is
//! drawn from the last frame while the highlight moves.
//!
//! Colours and band geometry come from [`crate::glass_edge`].

use std::time::{Duration, Instant};

use gpui::{
    Bounds, ContentMask, Context, Entity, Path, PathBuilder, Pixels, Render, Task, WeakEntity,
    Window, canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, size,
};

use crate::glass_edge::{
    FLOW_PERIOD_SECONDS, band_ramps, flow_center, flow_half_width, glass_edge_colors,
};
use crate::input::PromptInput;
use crate::theme::Theme;

/// 30 Hz on the shared animation grid: a slow sweep reads smoothly at this
/// rate and costs half the frames of 60 Hz.
const TICK: Duration = Duration::from_millis(33);
/// Corner radius of the composer box (`input.rs` rounds it to 18 px).
const CORNER_RADIUS: f32 = 18.0;
/// How far the trailing band lags behind the highlight, in periods.
const TRAIL_LAG: f32 = 0.09;

/// Seconds since a process-wide epoch, so every composer's highlight shares
/// one phase.
fn clock() -> f32 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f32()
}

pub(crate) struct ComposerBorder {
    input: WeakEntity<PromptInput>,
    tick: Option<Task<()>>,
}

impl ComposerBorder {
    pub(crate) fn new(input: Entity<PromptInput>, cx: &mut Context<Self>) -> Self {
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        Self {
            input: input.downgrade(),
            tick: None,
        }
    }

    /// Keep one pending tick while the edge animates. A view that stops being
    /// drawn (hidden panel, theme switched) stops ticking on its own because
    /// the tick is only armed from paint.
    fn arm(&mut self, animate: bool, cx: &mut Context<Self>) {
        if !animate {
            self.tick = None;
            return;
        }
        if self.tick.is_some() {
            return;
        }
        self.tick = Some(cx.spawn(async move |this, cx| {
            crate::animation_clock::next_tick(cx.background_executor(), TICK).await;
            let _ = this.update(cx, |border, cx| {
                border.tick = None;
                cx.notify();
            });
        }));
    }
}

/// Stroke path of the rounded box, `stroke` px wide, centred `stroke / 2` px
/// inside `left/top/width/height`. With `open_top` the top edge is left out
/// (the input is attached below a prompt queue that draws it), so the path is
/// an open U with square top ends.
fn ring_path(
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    radius: f32,
    stroke: f32,
    open_top: bool,
) -> Option<Path<Pixels>> {
    let half = stroke / 2.0;
    let l = left + half;
    let t = top + half;
    let r = left + width - half;
    let b = top + height - half;
    if r <= l || b <= t {
        return None;
    }
    let rad = radius.min((r - l) / 2.0).min((b - t) / 2.0).max(0.0);
    let round = rad > 0.01;
    // Circle approximation constant for a quarter arc.
    let k = rad * 0.5523;

    let mut path = PathBuilder::stroke(px(stroke));
    if open_top {
        // Start at the top-right square end so the stroke travels down the
        // right side, around the bottom, and back up the left side.
        path.move_to(point(px(r), px(t)));
        if round {
            path.line_to(point(px(r), px(b - rad)));
            path.cubic_bezier_to(
                point(px(r - rad), px(b)),
                point(px(r), px(b - rad + k)),
                point(px(r - rad + k), px(b)),
            );
            path.line_to(point(px(l + rad), px(b)));
            path.cubic_bezier_to(
                point(px(l), px(b - rad)),
                point(px(l + rad - k), px(b)),
                point(px(l), px(b - rad + k)),
            );
            path.line_to(point(px(l), px(t)));
        } else {
            path.line_to(point(px(r), px(b)));
            path.line_to(point(px(l), px(b)));
            path.line_to(point(px(l), px(t)));
        }
        return path.build().ok();
    }
    if round {
        path.move_to(point(px(l + rad), px(t)));
        path.line_to(point(px(r - rad), px(t)));
        path.cubic_bezier_to(
            point(px(r), px(t + rad)),
            point(px(r - rad + k), px(t)),
            point(px(r), px(t + rad - k)),
        );
        path.line_to(point(px(r), px(b - rad)));
        path.cubic_bezier_to(
            point(px(r - rad), px(b)),
            point(px(r), px(b - rad + k)),
            point(px(r - rad + k), px(b)),
        );
        path.line_to(point(px(l + rad), px(b)));
        path.cubic_bezier_to(
            point(px(l), px(b - rad)),
            point(px(l + rad - k), px(b)),
            point(px(l), px(b - rad + k)),
        );
        path.line_to(point(px(l), px(t + rad)));
        path.cubic_bezier_to(
            point(px(l + rad), px(t)),
            point(px(l), px(t + rad - k)),
            point(px(l + rad - k), px(t)),
        );
    } else {
        path.move_to(point(px(l), px(t)));
        path.line_to(point(px(r), px(t)));
        path.line_to(point(px(r), px(b)));
        path.line_to(point(px(l), px(b)));
    }
    path.close();
    path.build().ok()
}

/// Paint the edge on the border box of an input whose padding box is
/// `bounds`.
fn paint_edge(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    theme: &Theme,
    focused: bool,
    open_top: bool,
    phase: f32,
) {
    // Absolute children fill the padding box. The ring sits on the border
    // box, one pixel out wherever the root still carries its one-pixel
    // border; an input attached to a queue above drops its top border, so
    // there the padding box already starts at the box's top edge.
    let left = f32::from(bounds.origin.x) - 1.0;
    let (top, height) = if open_top {
        (f32::from(bounds.origin.y), f32::from(bounds.size.height) + 1.0)
    } else {
        (
            f32::from(bounds.origin.y) - 1.0,
            f32::from(bounds.size.height) + 2.0,
        )
    };
    let width = f32::from(bounds.size.width) + 2.0;
    if width <= 2.0 || height <= 2.0 {
        return;
    }
    let radius = CORNER_RADIUS.min(width / 2.0).min(height / 2.0);
    let colors = glass_edge_colors(theme, focused);

    // Halo first: a wider, faint stroke that sits under the ring and reads as
    // a soft glow around the edge.
    if let Some(halo) = ring_path(left, top, width, height, radius, 3.0, open_top) {
        window.paint_path(halo, colors.halo);
    }

    let Some(ring) = ring_path(left, top, width, height, radius, 1.0, open_top) else {
        return;
    };
    // Lit from above: a 0° gradient runs from its first stop at the bottom to
    // its second stop at the top.
    window.paint_path(
        ring.clone(),
        linear_gradient(
            0.,
            linear_color_stop(colors.bottom, 0.0),
            linear_color_stop(colors.top, 1.0),
        ),
    );

    // The highlight glides across the ring with a fainter band trailing it.
    let half = flow_half_width(width);
    for (color, lag) in [(colors.trail, TRAIL_LAG), (colors.highlight, 0.0)] {
        let center = flow_center(phase - lag, width, half);
        for ramp in band_ramps(center, half, width, color)
            .into_iter()
            .flatten()
        {
            let slice = Bounds::new(
                point(px(left + ramp.left), px(top)),
                size(px(ramp.width), px(height)),
            );
            let clip = slice.intersect(&window.content_mask().bounds);
            if clip.size.width <= px(0.) || clip.size.height <= px(0.) {
                continue;
            }
            window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                // gpui maps path gradient stops onto the path's clipped bounds,
                // which here is exactly the slice, so the ramp spans 0 → 1.
                window.paint_path(
                    ring.clone(),
                    linear_gradient(
                        90.,
                        linear_color_stop(ramp.from, 0.0),
                        linear_color_stop(ramp.to, 1.0),
                    ),
                );
            });
        }
    }
}

impl Render for ComposerBorder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _render_scope = crate::render_stats::scope("ComposerBorder");
        let Some(input) = self.input.upgrade() else {
            return div().into_any_element();
        };
        let (focused, attached_above) = input.read(cx).glass_edge_state(window);
        let reduce_motion = cx.reduce_motion() || crate::config::get().appearance.reduce_motion;
        let border = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                if !bounds.intersects(&window.content_mask().bounds) {
                    return;
                }
                let theme = Theme::global();
                if !theme.is_translucent() {
                    return;
                }
                let animate = !reduce_motion;
                let _ = border.update(cx, |border, cx| border.arm(animate, cx));
                // A still frame (reduced motion) shows the edge without the
                // highlight: phase 0 leaves the band outside the box.
                let phase = if animate {
                    clock() / FLOW_PERIOD_SECONDS
                } else {
                    0.0
                };
                window.paint_layer(bounds, |window| {
                    paint_edge(window, bounds, theme, focused, attached_above, phase);
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both the closed box and the open-top U attached to a prompt queue may
    /// only put ink on the sides, never a chord across the middle.
    #[test]
    fn ring_path_stays_on_the_box_border() {
        for open_top in [false, true] {
            let path = ring_path(0., 0., 400., 40., 18., 1., open_top).expect("ring path");
            for vertex in &path.vertices {
                let x = f32::from(vertex.xy_position.x);
                let y = f32::from(vertex.xy_position.y);
                if x > 20.0 && x < 380.0 {
                    assert!(
                        y <= 2.0 || y >= 38.0,
                        "open_top={open_top}: vertex ({x}, {y}) lies inside the box"
                    );
                }
            }
        }
    }
}
