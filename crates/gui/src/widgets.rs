//! Custom-painted widgets: status badges, envelope, colors.

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use icq_client::protocol::Status;

pub const ACCENT: Color32 = Color32::from_rgb(38, 94, 160);
pub const INCOMING: Color32 = Color32::from_rgb(178, 34, 34);
pub const OUTGOING: Color32 = Color32::from_rgb(30, 80, 170);
pub const SYSTEM: Color32 = Color32::from_rgb(110, 110, 110);
pub const AUTOREPLY: Color32 = Color32::from_rgb(150, 110, 0);
pub const ERROR: Color32 = Color32::from_rgb(190, 30, 30);

pub fn status_color(status: Status) -> Color32 {
    match status {
        Status::Online => Color32::from_rgb(46, 160, 67),
        Status::FreeForChat => Color32::from_rgb(90, 220, 60),
        Status::Away => Color32::from_rgb(230, 190, 20),
        Status::NotAvailable => Color32::from_rgb(235, 130, 20),
        Status::Occupied => Color32::from_rgb(200, 60, 60),
        Status::DoNotDisturb => Color32::from_rgb(170, 20, 20),
        Status::Invisible => Color32::from_rgb(150, 150, 150),
        Status::Offline => Color32::from_rgb(170, 120, 120),
    }
}

/// Paints the status badge: a glossy bubble with a small glyph per status.
pub fn paint_status(painter: &egui::Painter, center: Pos2, size: f32, status: Status) {
    let r = size / 2.0;
    let color = status_color(status);
    let white = Stroke::new((size / 9.0).max(1.2), Color32::WHITE);
    if status == Status::Invisible {
        painter.circle_stroke(center, r - 1.0, Stroke::new(1.5, color));
        painter.circle_stroke(center, r * 0.35, Stroke::new(1.0, color));
        return;
    }
    painter.circle_filled(center, r, color.gamma_multiply(0.75));
    painter.circle_filled(center, r * 0.86, color);
    // gloss
    painter.circle_filled(
        center + Vec2::new(-r * 0.3, -r * 0.35),
        r * 0.28,
        Color32::from_white_alpha(110),
    );
    match status {
        Status::Online => {}
        Status::FreeForChat => {
            // little "+" sparkle
            painter.line_segment([center - Vec2::X * r * 0.45, center + Vec2::X * r * 0.45], white);
            painter.line_segment([center - Vec2::Y * r * 0.45, center + Vec2::Y * r * 0.45], white);
        }
        Status::Away => {
            // clock hands
            painter.line_segment([center, center - Vec2::Y * r * 0.55], white);
            painter.line_segment([center, center + Vec2::X * r * 0.45], white);
        }
        Status::NotAvailable => {
            painter.line_segment([center, center - Vec2::Y * r * 0.55], white);
            painter.line_segment([center, center - Vec2::X * r * 0.45], white);
            painter.circle_filled(center + Vec2::Y * r * 0.45, r * 0.1, Color32::WHITE);
        }
        Status::Occupied => {
            painter.circle_filled(center, r * 0.3, Color32::WHITE);
        }
        Status::DoNotDisturb => {
            painter.line_segment(
                [center - Vec2::X * r * 0.55, center + Vec2::X * r * 0.55],
                Stroke::new(size / 6.0, Color32::WHITE),
            );
        }
        Status::Offline => {
            let d = r * 0.38;
            painter.line_segment([center + Vec2::new(-d, -d), center + Vec2::new(d, d)], white);
            painter.line_segment([center + Vec2::new(-d, d), center + Vec2::new(d, -d)], white);
        }
        Status::Invisible => unreachable!(),
    }
}

/// Paints a small envelope (used for unread messages).
pub fn paint_envelope(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let rect = Rect::from_center_size(center, Vec2::new(size, size * 0.7));
    painter.rect_filled(rect, 1.0, Color32::from_rgb(255, 252, 230));
    let stroke = Stroke::new(1.3, color);
    painter.rect_stroke(rect, 1.0, stroke, StrokeKind::Inside);
    painter.line_segment([rect.left_top(), rect.center()], stroke);
    painter.line_segment([rect.right_top(), rect.center()], stroke);
}

pub fn status_icon(ui: &mut egui::Ui, status: Status, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_status(ui.painter(), rect.center(), size - 2.0, status);
    resp.on_hover_text(status.label())
}

/// Application logo: an original "speech bubble" mark.
pub fn paint_logo(painter: &egui::Painter, center: Pos2, size: f32) {
    let r = size / 2.0;
    let bubble = Rect::from_center_size(center - Vec2::Y * r * 0.1, Vec2::new(size, size * 0.72));
    painter.rect_filled(bubble, size * 0.2, ACCENT);
    let tail = vec![
        Pos2::new(bubble.left() + size * 0.22, bubble.bottom() - 1.0),
        Pos2::new(bubble.left() + size * 0.18, bubble.bottom() + size * 0.25),
        Pos2::new(bubble.left() + size * 0.45, bubble.bottom() - 1.0),
    ];
    painter.add(egui::Shape::convex_polygon(tail, ACCENT, Stroke::NONE));
    let dot = size * 0.075;
    for (i, s) in [Status::Online, Status::Away, Status::Occupied].into_iter().enumerate() {
        let x = bubble.center().x + (i as f32 - 1.0) * size * 0.25;
        painter.circle_filled(Pos2::new(x, bubble.center().y), dot * 1.6, status_color(s));
    }
}

pub fn logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_logo(ui.painter(), rect.center(), size);
}
