//! The container drawings of the "Container Yard" design: a bottle is a
//! flat, orthographic shipping container in its own paint, with corner
//! castings, a stencilled name and, at the door end, what is stowed inside.

use super::*;

/// The paint of one container.
#[derive(Clone, Copy)]
pub struct Paint {
    pub base: Color32,
    pub rib: Color32,
    pub hi: Color32,
    pub rail: Color32,
    /// Text on the paint: white, or ink on the lighter paints.
    pub text: Color32,
}

const INK: Color32 = Color32::from_rgb(28, 31, 34);

/// Oxide red, teal, mustard, shipping blue, green, plum.
const BASES: [Color32; 6] = [
    Color32::from_rgb(164, 62, 42),
    Color32::from_rgb(59, 107, 115),
    Color32::from_rgb(199, 154, 36),
    Color32::from_rgb(40, 93, 143),
    Color32::from_rgb(62, 107, 69),
    Color32::from_rgb(107, 74, 115),
];

fn shade(c: Color32, k: f32) -> Color32 {
    Color32::from_rgb(
        (c.r() as f32 * k) as u8,
        (c.g() as f32 * k) as u8,
        (c.b() as f32 * k) as u8,
    )
}

fn lighten(c: Color32, k: f32) -> Color32 {
    let l = |v: u8| (v as f32 + (255.0 - v as f32) * k) as u8;
    Color32::from_rgb(l(c.r()), l(c.g()), l(c.b()))
}

pub fn paint_of(base: Color32) -> Paint {
    let lum = 0.2126 * base.r() as f32 + 0.7152 * base.g() as f32 + 0.0722 * base.b() as f32;
    Paint {
        base,
        rib: shade(base, 0.88),
        hi: lighten(base, 0.08),
        rail: shade(base, 0.72),
        text: if lum > 120.0 { INK } else { Color32::WHITE },
    }
}

/// Each bottle keeps its paint: chosen by name, so it never changes.
pub fn bottle_paint(name: &str) -> Paint {
    let h = format!("{name}###")
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    paint_of(BASES[h as usize % BASES.len()])
}

/// The container body: ribbed wall, rails, posts, fork pockets and corner
/// castings, plus the door end. Returns the door's inner rectangle (the
/// white manifest panel when the doors stand open).
pub fn paint_body(
    painter: &egui::Painter,
    r: egui::Rect,
    k: Paint,
    door_w: f32,
    open: bool,
) -> egui::Rect {
    let (rail, post) = (12.0, 20.0);
    painter.rect_filled(r, CornerRadius::same(4), k.base);
    // Corrugation: a highlight line and a darker groove every 12 px.
    let mut x = r.left() + post;
    while x + 12.0 < r.right() - post {
        let y = r.y_range();
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x, y.min + rail),
                egui::pos2(x + 1.0, y.max - rail),
            ),
            CornerRadius::ZERO,
            k.hi,
        );
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x + 8.0, y.min + rail),
                egui::pos2(x + 12.0, y.max - rail),
            ),
            CornerRadius::ZERO,
            k.rib,
        );
        x += 12.0;
    }
    // One repainted patch on the wall.
    let zone_w = r.width() - door_w;
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(r.left() + zone_w * 0.46, r.top() + r.height() * 0.30),
            Vec2::new(zone_w * 0.2, r.height() * 0.46),
        ),
        CornerRadius::ZERO,
        Color32::from_white_alpha(11),
    );
    // Rails and posts.
    let top = CornerRadius {
        nw: 4,
        ne: 4,
        sw: 0,
        se: 0,
    };
    let bottom = CornerRadius {
        nw: 0,
        ne: 0,
        sw: 4,
        se: 4,
    };
    painter.rect_filled(
        egui::Rect::from_min_size(r.min, Vec2::new(r.width(), rail)),
        top,
        k.rail,
    );
    painter.rect_filled(
        egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - rail), r.max),
        bottom,
        k.rail,
    );
    painter.rect_filled(
        egui::Rect::from_min_size(r.min, Vec2::new(post, r.height())),
        CornerRadius::same(4),
        k.rail,
    );
    painter.rect_filled(
        egui::Rect::from_min_max(egui::pos2(r.right() - post, r.top()), r.max),
        CornerRadius::same(4),
        k.rail,
    );
    // Fork pockets in the bottom rail.
    for off in [0.30, 0.30 + 84.0 / zone_w.max(100.0)] {
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(r.left() + zone_w * off, r.bottom() - rail + 3.0),
                Vec2::new(64.0, 6.0),
            ),
            CornerRadius::same(1),
            Color32::from_black_alpha(115),
        );
    }
    // The door end.
    let dx = r.right() - door_w;
    let inner = egui::Rect::from_min_max(
        egui::pos2(dx, r.top() + rail),
        egui::pos2(r.right() - post, r.bottom() - rail),
    );
    if open {
        painter.rect_filled(inner, CornerRadius::ZERO, Color32::WHITE);
        painter.rect_filled(
            egui::Rect::from_min_size(inner.min, Vec2::new(12.0, inner.height())),
            CornerRadius::ZERO,
            k.rail,
        );
        painter.rect_filled(
            egui::Rect::from_min_size(
                inner.min + Vec2::new(12.0, 0.0),
                Vec2::new(10.0, inner.height()),
            ),
            CornerRadius::ZERO,
            Color32::from_rgb(233, 232, 228),
        );
        for y in [14.0, inner.height() / 2.0 - 7.0, inner.height() - 28.0] {
            painter.rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(dx + 2.0, inner.top() + y),
                    Vec2::new(8.0, 14.0),
                ),
                CornerRadius::same(2),
                INK,
            );
        }
    } else {
        // Closed double doors: seam and locking bars.
        painter.rect_stroke(
            inner,
            CornerRadius::ZERO,
            Stroke::new(3.0, k.rail),
            egui::StrokeKind::Inside,
        );
        painter.vline(inner.center().x, inner.y_range(), Stroke::new(3.0, k.rail));
        let leaf = inner.width() / 2.0;
        for lx in [inner.left(), inner.left() + leaf] {
            for off in [16.0, leaf - 22.0] {
                let bx = lx + off;
                painter.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(bx, inner.top() + 6.0),
                        Vec2::new(6.0, inner.height() - 12.0),
                    ),
                    CornerRadius::same(1),
                    k.rail,
                );
                for y in [inner.top() + 6.0, inner.bottom() - 16.0] {
                    painter.rect_filled(
                        egui::Rect::from_min_size(egui::pos2(bx - 4.0, y), Vec2::new(14.0, 10.0)),
                        CornerRadius::same(2),
                        INK,
                    );
                }
                painter.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(bx - 3.0, inner.top() + inner.height() * 0.55),
                        Vec2::new(12.0, 22.0),
                    ),
                    CornerRadius::same(3),
                    INK,
                );
            }
        }
    }
    // Corner castings.
    for c in [
        r.left_top(),
        egui::pos2(r.right() - 28.0, r.top()),
        egui::pos2(r.left(), r.bottom() - 28.0),
        egui::pos2(r.right() - 28.0, r.bottom() - 28.0),
    ] {
        let cast = egui::Rect::from_min_size(c, Vec2::splat(28.0));
        painter.rect_filled(cast, CornerRadius::same(5), INK);
        painter.rect_filled(
            egui::Rect::from_min_size(c + Vec2::new(7.0, 11.0), Vec2::new(14.0, 6.0)),
            CornerRadius::same(3),
            Color32::from_rgb(85, 91, 98),
        );
    }
    inner
}

/// A riveted white data plate with label/value rows. Returns its size.
pub fn plate_size(ui: &Ui, rows: &[(&str, &str)]) -> Vec2 {
    let w = rows
        .iter()
        .map(|(_, v)| theme::galley(ui, v, 14.0, 500.0).size().x)
        .fold(0.0, f32::max);
    Vec2::new(
        18.0 * 2.0 + 56.0 + 10.0 + w,
        16.0 + 20.0 * rows.len() as f32,
    )
}

pub fn paint_plate(ui: &Ui, pos: egui::Pos2, rows: &[(&str, &str)]) {
    let p = Palette::of(ui);
    let size = plate_size(ui, rows);
    let r = egui::Rect::from_min_size(pos, size);
    let painter = ui.painter();
    painter.rect_filled(r, CornerRadius::same(3), Color32::WHITE);
    for c in [
        r.left_top() + Vec2::new(5.0, 5.0),
        r.right_top() + Vec2::new(-5.0, 5.0),
        r.left_bottom() + Vec2::new(5.0, -5.0),
        r.right_bottom() + Vec2::new(-5.0, -5.0),
    ] {
        painter.circle_filled(c, 1.5, Color32::from_rgb(142, 145, 148));
    }
    for (i, (label, value)) in rows.iter().enumerate() {
        let y = r.top() + 8.0 + 20.0 * i as f32;
        let l = theme::galley(ui, label, 12.0, 400.0);
        let v = theme::galley(ui, value, 14.0, 500.0);
        painter.galley(
            egui::pos2(r.left() + 18.0, y + 10.0 - l.size().y / 2.0),
            l,
            Color32::from_rgb(74, 77, 80),
        );
        painter.galley(
            egui::pos2(r.left() + 18.0 + 66.0, y + 10.0 - v.size().y / 2.0),
            v,
            INK,
        );
    }
    let _ = p;
}

/// The yellow "Default" plate.
pub fn paint_default_plate(ui: &Ui, pos: egui::Pos2, text: &str) -> egui::Rect {
    let g = theme::galley(ui, text, 14.0, 700.0);
    let r = egui::Rect::from_min_size(pos, Vec2::new(g.size().x + 32.0, 28.0));
    let painter = ui.painter();
    painter.rect_filled(r, CornerRadius::same(3), Color32::from_rgb(242, 197, 0));
    for c in [
        r.left_top() + Vec2::new(5.0, 5.0),
        r.right_top() + Vec2::new(-5.0, 5.0),
        r.left_bottom() + Vec2::new(5.0, -5.0),
        r.right_bottom() + Vec2::new(-5.0, -5.0),
    ] {
        painter.circle_filled(c, 1.5, Color32::from_rgba_unmultiplied(28, 31, 34, 90));
    }
    painter.galley(r.center() - g.size() / 2.0, g, INK);
    r
}
