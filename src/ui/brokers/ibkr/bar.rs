//! The marks the option cards share: a dial for each greek, a vertical level bar for the account's
//! cash a sold put's assignment would take, a thin linear bar for the same need summed over the
//! group's puts, and a small ring for how far through its life a contract is. Flat like the rest of
//! the page: a faint track, a thin fill, no gradient, shadow or blue.

use crate::ui::theme;
use eframe::egui::{self, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use std::f64::consts::TAU;

/// The bar's height. Thin enough to sit under a caption without becoming a second row of figures.
const HEIGHT: f32 = 5.0;

/// The ring's diameter and stroke: small enough to stand beside its label, thin enough to read as
/// a gauge rather than a badge.
pub(super) const RING_DIAMETER: f32 = 24.0;
const RING_STROKE: f32 = 2.0;
/// The segments an arc is drawn with: enough for a smooth small circle at any display scale.
const RING_SEGMENTS: usize = 32;

/// The dial's radius, and the strokes of its track, its reading and its knob.
pub(super) const DIAL_RADIUS: f32 = 24.0;
const DIAL_TRACK: f32 = 2.0;
const DIAL_STROKE: f32 = 2.5;
const DIAL_KNOB: f32 = 3.0;
const DIAL_SEGMENTS: usize = 24;

/// The width of the vertical level bar a sold put's card draws at its right edge.
pub(super) const LEVEL_WIDTH: f32 = 5.0;

/// Draws a bar filled to `fraction` of its width, in `colour`.
pub(super) fn progress(ui: &mut Ui, fraction: f64, colour: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let painter = ui.painter();
    let radius = HEIGHT / 2.0;
    painter.rect_filled(rect, radius, track());
    let filled = rect.width() * fraction.clamp(0.0, 1.0) as f32;
    if filled > 0.5 {
        let fill = egui::Rect::from_min_size(rect.min, vec2(filled, rect.height()));
        painter.rect_filled(fill, radius, colour);
    }
}

/// The track behind the level bar: a touch more present than a fill's, so the gauge reads as a
/// column the reading rises in.
fn level_track() -> egui::Color32 {
    theme::with_alpha(theme::text_secondary(), 0.2)
}

/// Draws a vertical bar filled from its foot up to `fraction` of its height, in `colour`: the level
/// a sold put's assignment reaches against the account's cash.
pub(super) fn level(
    painter: &egui::Painter,
    rail: egui::Rect,
    fraction: f64,
    colour: egui::Color32,
) {
    let radius = rail.width() / 2.0;
    painter.rect_filled(rail, radius, level_track());
    let filled = rail.height() * fraction.clamp(0.0, 1.0) as f32;
    if filled > 0.5 {
        let fill = egui::Rect::from_min_max(pos2(rail.left(), rail.bottom() - filled), rail.max);
        painter.rect_filled(fill, radius, colour);
    }
}

/// Paints a centre-zero dial whose arc runs from −1 at the left, over zero at the top, to +1 at the
/// right, with the reading filled in from zero and a knob at its end. A reading past either end
/// pegs the knob there; no reading draws the bare track and the notch at zero.
pub(super) fn dial(painter: &egui::Painter, center: egui::Pos2, reading: Option<f64>) {
    let half = std::f32::consts::FRAC_PI_2;
    let point = |angle: f32| {
        pos2(
            center.x + DIAL_RADIUS * angle.sin(),
            center.y - DIAL_RADIUS * angle.cos(),
        )
    };
    let track_points: Vec<egui::Pos2> = (0..=DIAL_SEGMENTS)
        .map(|step| point(-half + 2.0 * half * step as f32 / DIAL_SEGMENTS as f32))
        .collect();
    painter.add(Shape::line(track_points, Stroke::new(DIAL_TRACK, track())));
    // The notch at zero, where a reading starts.
    painter.vline(
        center.x,
        (center.y - DIAL_RADIUS - 3.0)..=(center.y - DIAL_RADIUS + 3.0),
        Stroke::new(1.0, track()),
    );
    let Some(reading) = reading else {
        return;
    };
    let reading = reading.clamp(-1.0, 1.0) as f32;
    if reading.abs() > 1e-4 {
        let steps = ((DIAL_SEGMENTS as f32 * reading.abs()).ceil() as usize).max(2);
        let arc: Vec<egui::Pos2> = (0..=steps)
            .map(|step| point(reading * half * step as f32 / steps as f32))
            .collect();
        painter.add(Shape::line(arc, Stroke::new(DIAL_STROKE, ink())));
    }
    painter.circle_filled(point(reading * half), DIAL_KNOB, ink());
}

/// Draws a small circular gauge whose arc is `fraction` of a turn, clockwise from twelve o'clock.
/// A fraction of one, or more, is a complete circle.
pub(super) fn ring(ui: &mut Ui, fraction: f64, colour: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(RING_DIAMETER), Sense::hover());
    let painter = ui.painter();
    let center = rect.center();
    let radius = RING_DIAMETER / 2.0 - RING_STROKE / 2.0;
    painter.circle_stroke(center, radius, Stroke::new(RING_STROKE, track()));
    let sweep = ring_sweep(fraction);
    if sweep <= 0.0 {
        return;
    }
    if sweep >= TAU as f32 {
        painter.circle_stroke(center, radius, Stroke::new(RING_STROKE, colour));
        return;
    }
    let point = |angle: f32| {
        pos2(
            center.x + radius * angle.sin(),
            center.y - radius * angle.cos(),
        )
    };
    let arc: Vec<egui::Pos2> = (0..=RING_SEGMENTS)
        .map(|step| point(sweep * step as f32 / RING_SEGMENTS as f32))
        .collect();
    painter.add(Shape::line(arc, Stroke::new(RING_STROKE, colour)));
}

/// The angle a ring filled to `fraction` sweeps, clockwise from twelve o'clock: kept to a full
/// turn, so an expired contract is a complete circle and a negative fraction draws nothing.
fn ring_sweep(fraction: f64) -> f32 {
    (fraction.clamp(0.0, 1.0) * TAU) as f32
}

/// The faint track behind a fill: the secondary text colour at a low alpha.
fn track() -> egui::Color32 {
    theme::with_alpha(theme::text_secondary(), 0.14)
}

/// The ink a dial's reading is drawn in: the page's primary text colour, kept neutral.
fn ink() -> egui::Color32 {
    theme::text_primary()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ring's arc follows the elapsed share of the contract's life, from nothing to a whole
    /// turn, and never runs past either end.
    #[test]
    fn the_ring_sweeps_the_elapsed_fraction_and_clamps() {
        assert_eq!(ring_sweep(0.0), 0.0);
        assert!((ring_sweep(0.25) - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!((ring_sweep(0.5) - std::f32::consts::PI).abs() < 1e-6);
        assert!((ring_sweep(1.0) - TAU as f32).abs() < 1e-6);
        assert_eq!(ring_sweep(1.5), TAU as f32);
        assert_eq!(ring_sweep(-0.5), 0.0);
    }
}
