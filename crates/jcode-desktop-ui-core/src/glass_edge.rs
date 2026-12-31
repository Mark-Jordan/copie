//! Flowing light edge for the glass-theme composer.
//!
//! A translucent palette paints one glass wash for the whole window, and the
//! composer's flat one-pixel border (`INPUT_BORDER`, a faint tint of the
//! accent) reads as a barely-there line, so the box stops looking like its own
//! region. Glass themes therefore paint their own edge: a top-lit accent ring
//! (a glass edge catches the light from above), a soft halo, and a highlight
//! band that glides across the ring and rests before it starts over.
//!
//! The colours and the band geometry live here so they can be tested without
//! a window; the UI crate only paints what these functions return.

use gpui::Rgba;

use crate::theme::Theme;

/// Seconds for one sweep of the highlight across the edge, rest included.
pub const FLOW_PERIOD_SECONDS: f32 = 4.4;
/// Share of the period the highlight spends gliding; it rests for the rest.
const TRAVEL_SHARE: f32 = 0.80;

struct EdgeAlphas {
    top: f32,
    bottom: f32,
    halo: f32,
    highlight: f32,
    trail: f32,
}

/// Alphas over the glass while the composer is idle: still a clear boundary,
/// quieter than the focused edge.
const UNFOCUSED: EdgeAlphas = EdgeAlphas {
    top: 0.46,
    bottom: 0.28,
    halo: 0.07,
    highlight: 0.80,
    trail: 0.38,
};

/// Alphas while the composer owns the keyboard.
const FOCUSED: EdgeAlphas = EdgeAlphas {
    top: 0.62,
    bottom: 0.40,
    halo: 0.10,
    highlight: 0.95,
    trail: 0.50,
};

/// How far the highlight moves from the accent toward white. The accent
/// itself would blend into the base ring wherever that ring is already
/// strong, so the travelling light is a lighter tint of it instead.
const HIGHLIGHT_LIGHTNESS: f32 = 0.55;

/// `color` mixed toward white by `amount` (0 = unchanged, 1 = white).
fn lighten(color: Rgba, amount: f32) -> Rgba {
    Rgba {
        r: color.r + (1.0 - color.r) * amount,
        g: color.g + (1.0 - color.g) * amount,
        b: color.b + (1.0 - color.b) * amount,
        a: color.a,
    }
}

/// Colours of the composer's glass edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassEdgeColors {
    /// Ring colour at the top edge, lit from above.
    pub top: Rgba,
    /// Ring colour at the bottom edge.
    pub bottom: Rgba,
    /// Faint halo painted around the ring.
    pub halo: Rgba,
    /// Peak of the gliding highlight.
    pub highlight: Rgba,
    /// Peak of the faint band that trails the highlight.
    pub trail: Rgba,
}

/// Colours for `theme`; `focused` strengthens every layer.
pub fn glass_edge_colors(theme: &Theme, focused: bool) -> GlassEdgeColors {
    let alphas = if focused { FOCUSED } else { UNFOCUSED };
    let accent = theme.ACCENT;
    let light = lighten(accent, HIGHLIGHT_LIGHTNESS);
    GlassEdgeColors {
        top: accent.alpha(alphas.top),
        bottom: accent.alpha(alphas.bottom),
        halo: accent.alpha(alphas.halo),
        highlight: light.alpha(alphas.highlight),
        trail: light.alpha(alphas.trail),
    }
}

/// Half-width of the highlight band in pixels for a box `width` px wide: a
/// share of the box, bounded so a narrow composer still shows a sweep and a
/// very wide one does not turn the whole edge bright.
pub fn flow_half_width(width: f32) -> f32 {
    (width * 0.14).clamp(56.0, 180.0)
}

/// Eased travel position in `0..=1` for `phase` in `0..1`. Smoothstep, so the
/// band eases out of the left edge, crosses the middle at speed and settles
/// at the right edge instead of snapping back.
fn travel(phase: f32) -> f32 {
    let p = (phase.rem_euclid(1.0) / TRAVEL_SHARE).min(1.0);
    p * p * (3.0 - 2.0 * p)
}

/// Centre of the highlight band in pixels from the box's left edge. It enters
/// just outside the left edge and leaves just outside the right one, then
/// rests off the box until the next sweep.
pub fn flow_center(phase: f32, width: f32, half: f32) -> f32 {
    let start = -half;
    let end = width + half;
    start + (end - start) * travel(phase)
}

/// One half of a soft band: a linear ramp of `color` clipped to the visible
/// part of the box, ready to be painted as a gradient on the ring path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandRamp {
    /// Left edge of the slice to paint, in pixels from the box's left edge.
    pub left: f32,
    /// Width of the slice to paint, in pixels.
    pub width: f32,
    /// Gradient stop positions as fractions of the full box width.
    pub u0: f32,
    pub u1: f32,
    /// Colour at `u0` and at `u1`.
    pub from: Rgba,
    pub to: Rgba,
}

/// The rising and falling halves of a band centred at `center` px with
/// half-width `half` px and peak colour `peak`, clipped to the box
/// `[0, width]`. Halves that fall outside the box are dropped; a band that is
/// entirely outside yields `[None, None]`.
pub fn band_ramps(center: f32, half: f32, width: f32, peak: Rgba) -> [Option<BandRamp>; 2] {
    let clear = peak.alpha(0.0);
    let ramp = |x0: f32, x1: f32, from: Rgba, to: Rgba| -> Option<BandRamp> {
        if width <= 0.0 || half <= 0.0 || x1 <= x0 {
            return None;
        }
        let visible_left = x0.max(0.0);
        let visible_right = x1.min(width);
        if visible_right <= visible_left {
            return None;
        }
        let t0 = (visible_left - x0) / (x1 - x0);
        let t1 = (visible_right - x0) / (x1 - x0);
        let mix = |t: f32| Rgba {
            r: from.r + (to.r - from.r) * t,
            g: from.g + (to.g - from.g) * t,
            b: from.b + (to.b - from.b) * t,
            a: from.a + (to.a - from.a) * t,
        };
        Some(BandRamp {
            left: visible_left,
            width: visible_right - visible_left,
            u0: visible_left / width,
            u1: visible_right / width,
            from: mix(t0),
            to: mix(t1),
        })
    };
    [
        ramp(center - half, center, clear, peak),
        ramp(center, center + half, peak, clear),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemePreset;

    fn glass_themes() -> Vec<(&'static str, &'static Theme)> {
        vec![
            ("glass", Theme::preview(ThemePreset::Glass)),
            ("liquid-glass", Theme::preview(ThemePreset::LiquidGlass)),
            ("light-glass", Theme::preview(ThemePreset::LightGlass)),
        ]
    }

    #[test]
    fn glass_edges_are_stronger_than_the_flat_border_they_replace() {
        for (name, theme) in glass_themes() {
            for focused in [false, true] {
                let edge = glass_edge_colors(theme, focused);
                let flat = if focused {
                    theme.PANEL_BORDER_FOCUS
                } else {
                    theme.INPUT_BORDER
                };
                assert!(
                    edge.top.a > flat.a,
                    "{name} focused={focused}: edge top {:?} must out-read flat border {:?}",
                    edge.top,
                    flat
                );
                assert!(edge.top.a > edge.bottom.a, "{name}: lit from above");
                assert!(edge.highlight.a > edge.top.a, "{name}: highlight brighter");
                assert!(edge.halo.a < edge.bottom.a, "{name}: halo stays subtle");
                // Same hue as the accent: the edge belongs to the palette.
                assert_eq!(
                    (edge.top.r, edge.top.g, edge.top.b),
                    (theme.ACCENT.r, theme.ACCENT.g, theme.ACCENT.b),
                    "{name}"
                );
                // The gliding highlight is a lighter tint than the ring, so
                // it still reads where the ring is already strong.
                assert!(
                    edge.highlight.r > theme.ACCENT.r
                        && edge.highlight.g > theme.ACCENT.g
                        && edge.highlight.b > theme.ACCENT.b,
                    "{name}: highlight {:?} must be lighter than accent {:?}",
                    edge.highlight,
                    theme.ACCENT
                );
                assert_eq!(
                    (edge.trail.r, edge.trail.g, edge.trail.b),
                    (edge.highlight.r, edge.highlight.g, edge.highlight.b),
                    "{name}"
                );
            }
            let idle = glass_edge_colors(theme, false);
            let focused = glass_edge_colors(theme, true);
            assert!(focused.top.a > idle.top.a);
            assert!(focused.highlight.a > idle.highlight.a);
        }
    }

    #[test]
    fn flow_sweeps_once_then_rests_off_the_box() {
        let (width, half) = (800.0, flow_half_width(800.0));
        assert_eq!(flow_half_width(100.0), 56.0);
        assert_eq!(flow_half_width(5000.0), 180.0);
        // At phase 0 the band sits fully outside the left edge.
        assert_eq!(flow_center(0.0, width, half), -half);
        // The band is fully past the right edge once travel ends, and rests there.
        let rested = flow_center(TRAVEL_SHARE, width, half);
        assert!((rested - (width + half)).abs() < 1e-3, "rested at {rested}");
        assert!((flow_center(0.95, width, half) - (width + half)).abs() < 1e-3);
        // Monotonic across the sweep, and the middle sits at the box centre.
        let mut previous = -half;
        for step in 1..=40 {
            let phase = TRAVEL_SHARE * step as f32 / 40.0;
            let center = flow_center(phase, width, half);
            assert!(center >= previous, "phase {phase}");
            previous = center;
        }
        let middle = flow_center(TRAVEL_SHARE / 2.0, width, half);
        assert!((middle - width / 2.0).abs() < 1e-3, "middle at centre: {middle}");
        // Phase wraps: one period later is the same frame.
        assert!((flow_center(0.3, width, half) - flow_center(1.3, width, half)).abs() < 1e-3);
    }

    #[test]
    fn band_ramps_fade_in_and_out_and_clip_at_the_edges() {
        let peak = Rgba {
            r: 0.5,
            g: 0.4,
            b: 0.3,
            a: 0.9,
        };
        // Band in the middle: two ramps, transparent at the outer ends.
        let [left, right] = band_ramps(400.0, 100.0, 800.0, peak);
        let left = left.expect("left ramp");
        let right = right.expect("right ramp");
        assert_eq!(left.left, 300.0);
        assert_eq!(left.width, 100.0);
        assert!((left.u0 - 300.0 / 800.0).abs() < 1e-5);
        assert!((left.u1 - 0.5).abs() < 1e-5);
        assert_eq!(left.from.a, 0.0);
        assert!((left.to.a - peak.a).abs() < 1e-5);
        assert_eq!(right.left, 400.0);
        assert_eq!(right.width, 100.0);
        assert!((right.from.a - peak.a).abs() < 1e-5);
        assert_eq!(right.to.a, 0.0);

        // Entering: only the right half is on the box, clipped, still ramping
        // from the peak down to clear.
        let [left, right] = band_ramps(-40.0, 100.0, 800.0, peak);
        assert!(left.is_none());
        let right = right.expect("entering ramp");
        assert_eq!(right.left, 0.0);
        assert_eq!(right.width, 60.0);
        assert!((right.u1 - 60.0 / 800.0).abs() < 1e-5);
        assert!(right.from.a > 0.0 && right.from.a < peak.a);
        assert_eq!(right.to.a, 0.0);

        // Leaving: only the left half remains, rising toward the peak.
        let [left, right] = band_ramps(820.0, 100.0, 800.0, peak);
        let left = left.expect("leaving ramp");
        assert!(right.is_none());
        assert_eq!(left.width, 80.0);
        assert!(left.to.a > 0.0 && left.to.a < peak.a);
        assert_eq!(left.from.a, 0.0);

        // Resting outside: nothing to paint.
        let [left, right] = band_ramps(-150.0, 100.0, 800.0, peak);
        assert!(left.is_none() && right.is_none());
        let [left, right] = band_ramps(1000.0, 100.0, 800.0, peak);
        assert!(left.is_none() && right.is_none());
    }

    #[test]
    fn resting_phase_paints_no_highlight() {
        let width = 800.0;
        let half = flow_half_width(width);
        let phase = TRAVEL_SHARE + (1.0 - TRAVEL_SHARE) / 2.0;
        let center = flow_center(phase, width, half);
        let peak = Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        assert!(band_ramps(center, half, width, peak).iter().all(Option::is_none));
    }
}
