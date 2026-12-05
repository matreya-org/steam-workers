//! Космический вид окна: цвета (те же, что в теме OpenCode и в приложении на телефоне), звёзды и планета.
use eframe::egui::{self, Color32};

pub const BG: Color32 = Color32::from_rgb(11, 14, 26);
pub const DEEP: Color32 = Color32::from_rgb(6, 8, 18);
pub const CARD: Color32 = Color32::from_rgb(20, 25, 49);
pub const LAYER: Color32 = Color32::from_rgb(27, 33, 64);
pub const LAYER_HI: Color32 = Color32::from_rgb(37, 44, 82);
pub const LINE: Color32 = Color32::from_rgb(58, 66, 114);
pub const ACCENT: Color32 = Color32::from_rgb(91, 69, 224);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(110, 88, 240);
pub const CYAN: Color32 = Color32::from_rgb(143, 216, 255);
pub const TEXT: Color32 = Color32::from_rgb(242, 244, 255);
pub const MUTED: Color32 = Color32::from_rgb(185, 190, 224);
pub const GOOD: Color32 = Color32::from_rgb(140, 232, 176);
pub const WARN: Color32 = Color32::from_rgb(255, 208, 138);
pub const BAD: Color32 = Color32::from_rgb(255, 158, 138);

pub fn apply(v: &mut egui::Visuals) {
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.window_stroke = egui::Stroke::new(1.0, LINE);
    v.extreme_bg_color = DEEP;
    v.faint_bg_color = CARD;
    v.hyperlink_color = CYAN;
    v.warn_fg_color = WARN;
    v.error_fg_color = BAD;
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = egui::Stroke::new(1.0, TEXT);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = CARD;
    w.noninteractive.bg_stroke = egui::Stroke::new(1.0, LINE);
    // обычный текст светлее стандартного: серый по умолчанию читается плохо
    w.noninteractive.fg_stroke.color = MUTED;
    for (state, fill) in [(&mut w.inactive, LAYER), (&mut w.hovered, LAYER_HI), (&mut w.active, LAYER_HI), (&mut w.open, LAYER)] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.fg_stroke.color = TEXT;
    }
    // рамка отделяет галочки, поля и обычные кнопки от тёмного неба
    w.inactive.bg_stroke = egui::Stroke::new(1.0, LINE);
    w.hovered.bg_stroke = egui::Stroke::new(1.0, CYAN);
}

/// Звёзды поверх фона панели, под всем остальным. Положение зависит только от клетки, поэтому при растягивании
/// окна небо не перемешивается. `strength` приглушает звёзды под текстом: яркая точка над буквой читается как ударение.
pub fn starfield(painter: &egui::Painter, area: egui::Rect, strength: f32) {
    const CELL: f32 = 74.0;
    let (cols, rows) = ((area.width() / CELL).ceil() as u32, (area.height() / CELL).ceil() as u32);
    for y in 0..rows {
        for x in 0..cols {
            let (dx, dy, size) = star(x, y);
            let at = area.min + egui::vec2((x as f32 + dx) * CELL, (y as f32 + dy) * CELL);
            if area.contains(at) {
                let colour = if size > 0.85 { CYAN } else { TEXT };
                painter.circle_filled(at, 0.5 + size * 0.9 * strength, colour.gamma_multiply((0.15 + size * 0.45) * strength));
            }
        }
    }
}

/// Три числа от 0 до 1 для клетки: сдвиг внутри неё и яркость.
fn star(x: u32, y: u32) -> (f32, f32, f32) {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77) ^ 0x5F35_6495;
    let mut next = || {
        h ^= h << 13;
        h ^= h >> 17;
        h ^= h << 5;
        (h >> 8) as f32 / (1u32 << 24) as f32
    };
    (next(), next(), next())
}

/// Планета с кольцом рядом с названием.
pub fn planet(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(34.0, 30.0), egui::Sense::hover());
    let (c, painter) = (rect.center(), ui.painter());
    let ring = |from: f32, to: f32| {
        let (sin, cos) = (-0.35f32).sin_cos();
        let points: Vec<egui::Pos2> = (0..=24)
            .map(|i| {
                let a = from + (to - from) * i as f32 / 24.0;
                let (x, y) = (16.0 * a.cos(), 5.0 * a.sin());
                c + egui::vec2(x * cos - y * sin, x * sin + y * cos)
            })
            .collect();
        painter.add(egui::Shape::line(points, egui::Stroke::new(1.8, CYAN)));
    };
    use std::f32::consts::PI;
    ring(PI, 2.0 * PI); // дальняя половина кольца прячется за планетой
    painter.circle_filled(c, 9.0, ACCENT);
    painter.circle_filled(c + egui::vec2(-3.0, -3.0), 3.0, ACCENT_HOVER);
    ring(0.0, PI);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_stay_inside_their_cells_and_differ() {
        let all: Vec<_> = (0..12).flat_map(|x| (0..8).map(move |y| star(x, y))).collect();
        assert!(all.iter().all(|(a, b, c)| [a, b, c].iter().all(|v| (0.0..1.0).contains(*v))));
        let mut places: Vec<(u32, u32)> = all.iter().map(|(a, b, _)| ((a * 1000.0) as u32, (b * 1000.0) as u32)).collect();
        places.sort();
        places.dedup();
        assert!(places.len() > 90, "звёзды не должны выстраиваться в сетку: {}", places.len());
    }

    // слабые места палитры проверяются числом, а не на глаз
    #[test]
    fn text_is_readable_on_every_surface() {
        let lum = |c: Color32| {
            let f = |v: u8| {
                let s = v as f64 / 255.0;
                if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
        };
        let ratio = |a: Color32, b: Color32| (lum(a).max(lum(b)) + 0.05) / (lum(a).min(lum(b)) + 0.05);
        for back in [BG, DEEP, CARD, LAYER] {
            for fore in [TEXT, MUTED, CYAN, GOOD, WARN, BAD] {
                assert!(ratio(fore, back) >= 4.5, "{fore:?} на {back:?}: {}", ratio(fore, back));
            }
        }
        assert!(ratio(Color32::WHITE, ACCENT) >= 4.5 && ratio(Color32::WHITE, ACCENT_HOVER) >= 4.5, "подпись на главной кнопке");
    }
}
