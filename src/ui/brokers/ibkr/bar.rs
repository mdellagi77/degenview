//! The thin linear bar the option group shares: the account's cash a group of sold puts' assignment
//! would take against the cash it has. Flat like the rest of the page: a faint track, a thin fill,
//! no gradient, shadow or blue.

use crate::ui::theme;
use eframe::egui::{self, Sense, Ui, vec2};

/// The bar's height. Thin enough to sit under a caption without becoming a second row of figures.
const HEIGHT: f32 = 5.0;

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

/// The faint track behind a fill: the secondary text colour at a low alpha.
fn track() -> egui::Color32 {
    theme::with_alpha(theme::text_secondary(), 0.14)
}
