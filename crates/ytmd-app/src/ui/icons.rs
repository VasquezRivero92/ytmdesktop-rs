use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

#[allow(dead_code)]
pub fn draw_ytm_logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let c = rect.center();
    let r = size * 0.48;
    let p = ui.painter();
    p.circle_filled(c, r, Color32::from_rgb(255, 0, 0));
    p.circle_stroke(
        c,
        r * 0.68,
        Stroke::new((size * 0.06).max(1.2), Color32::WHITE),
    );
    let tri_r = r * 0.42;
    p.add(egui::Shape::convex_polygon(
        vec![
            pos2(c.x - tri_r * 0.45, c.y - tri_r * 0.8),
            pos2(c.x - tri_r * 0.45, c.y + tri_r * 0.8),
            pos2(c.x + tri_r * 0.95, c.y),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
}

pub fn icon_button(
    ui: &mut Ui,
    size: f32,
    color: Color32,
    hover_color: Color32,
    tooltip: &str,
    draw_fn: impl FnOnce(&Painter, Rect, Color32),
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let t = super::theme::hover(ui, &resp);
    if t > 0. {
        ui.painter().circle_filled(
            rect.center(),
            size * 0.48,
            ui.visuals().text_color().gamma_multiply(t * 0.09),
        );
    }
    let fg = if ui.visuals().dark_mode {
        hover_color
    } else {
        ui.visuals().text_color()
    };
    let col = super::theme::mix_color(color, fg, t);
    let zoom = if resp.is_pointer_button_down_on() {
        -1.
    } else {
        0.9 * t
    };
    draw_fn(ui.painter(), rect.expand(zoom), col);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip)
    } else {
        resp
    }
}

// Shared 24-unit grid keeps strokes consistent in the sidebar and toolbar.
struct Glyph<'a> {
    painter: &'a Painter,
    rect: Rect,
    stroke: Stroke,
}

impl<'a> Glyph<'a> {
    fn new(painter: &'a Painter, rect: Rect, color: Color32) -> Self {
        Self {
            painter,
            rect,
            stroke: Stroke::new((rect.width() * 0.078).clamp(1.4, 2.2), color),
        }
    }

    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.rect.min + vec2(x, y) * (self.rect.width() / 24.)
    }

    fn path(&self, points: &[(u8, u8)]) {
        let points = points
            .iter()
            .map(|&(x, y)| self.at(x as f32, y as f32))
            .collect();
        self.painter.add(egui::Shape::line(points, self.stroke));
    }
}

pub fn draw_home(p: &Painter, rect: Rect, color: Color32) {
    let g = Glyph::new(p, rect, color);
    g.path(&[
        (12, 3),
        (20, 9),
        (20, 19),
        (18, 21),
        (6, 21),
        (4, 19),
        (4, 9),
        (12, 3),
    ]);
    g.path(&[(9, 16), (15, 16)]);
}

pub fn draw_explore(p: &Painter, rect: Rect, color: Color32) {
    let g = Glyph::new(p, rect, color);
    p.circle_stroke(rect.center(), rect.width() * 0.4, g.stroke);
    p.add(egui::Shape::convex_polygon(
        vec![g.at(17., 7.), g.at(14., 14.), g.at(7., 17.), g.at(10., 10.)],
        color,
        Stroke::NONE,
    ));
}

pub fn draw_library(p: &Painter, rect: Rect, color: Color32) {
    let g = Glyph::new(p, rect, color);
    g.path(&[(4, 4), (4, 20)]);
    g.path(&[(9, 4), (9, 20)]);
    g.path(&[(14, 5), (18, 4), (21, 19), (17, 20), (14, 5)]);
}

pub fn draw_queue(p: &Painter, rect: Rect, color: Color32) {
    let g = Glyph::new(p, rect, color);
    g.path(&[(3, 5), (21, 5)]);
    g.path(&[(3, 11), (12, 11)]);
    g.path(&[(3, 17), (10, 17)]);
    p.add(egui::Shape::convex_polygon(
        vec![g.at(15., 11.), g.at(22., 16.), g.at(15., 21.)],
        color,
        Stroke::NONE,
    ));
}

pub fn draw_lyrics(p: &Painter, rect: Rect, color: Color32) {
    let g = Glyph::new(p, rect, color);
    g.path(&[
        (6, 4),
        (18, 4),
        (21, 7),
        (21, 15),
        (19, 17),
        (11, 17),
        (6, 21),
        (6, 17),
        (3, 15),
        (3, 7),
        (6, 4),
    ]);
    g.path(&[(8, 9), (16, 9)]);
    g.path(&[(8, 13), (13, 13)]);
}

pub fn draw_waves(p: &Painter, rect: Rect, color: Color32) {
    let g = Glyph::new(p, rect, color);
    for y in [7, 12, 17] {
        g.path(&[(3, y), (7, y - 2), (16, y + 2), (21, y)]);
    }
}

pub fn draw_settings(p: &Painter, rect: Rect, color: Color32) {
    let g = Glyph::new(p, rect, color);
    let teeth = (0..32)
        .map(|i| {
            let radius = if i % 4 < 2 { 10. } else { 7.6 };
            rect.center()
                + Vec2::angled((i as f32 - 0.5) * std::f32::consts::TAU / 32.)
                    * (radius * rect.width() / 24.)
        })
        .collect();
    p.add(egui::Shape::closed_line(teeth, g.stroke));
    p.circle_stroke(rect.center(), rect.width() * 0.14, g.stroke);
}

pub fn draw_search(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.25;
    let lens = pos2(c.x - r * 0.25, c.y - r * 0.25);
    p.circle_stroke(lens, r, Stroke::new(1.6_f32, color));
    p.line_segment(
        [
            pos2(lens.x + r * 0.72, lens.y + r * 0.72),
            pos2(c.x + r * 1.15, c.y + r * 1.15),
        ],
        Stroke::new(1.8_f32, color),
    );
}

// Mirror the same rounded silhouette for both skip directions.
fn transport(p: &Painter, rect: Rect, color: Color32, skip: bool, reverse: bool) {
    let unit = rect.width() / 24.;
    let point = |x: f32, y: f32| rect.center() + vec2(if reverse { -x } else { x }, y) * unit;
    let scale = if skip { 0.86 } else { 1. };
    let offset = if skip { -2. } else { 0. };
    let outline = [
        (-5., -5.6),
        (-4.7, -6.5),
        (-4., -6.9),
        (-3.1, -6.7),
        (6.8, -1.2),
        (7.4, -0.6),
        (7.5, 0.),
        (7.4, 0.6),
        (6.8, 1.2),
        (-3.1, 6.7),
        (-4., 6.9),
        (-4.7, 6.5),
        (-5., 5.6),
    ];
    let mut points: Vec<_> = outline
        .into_iter()
        .map(|(x, y)| point(x * scale + offset, y * scale))
        .collect();
    if reverse {
        points.reverse();
    }
    p.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    if skip {
        p.rect_filled(
            Rect::from_center_size(point(5.8, 0.), vec2(2.4, 12.) * unit),
            2.,
            color,
        );
    }
}

pub fn draw_play(p: &Painter, rect: Rect, color: Color32) {
    transport(p, rect, color, false, false);
}

pub fn draw_pause(p: &Painter, rect: Rect, color: Color32) {
    let unit = rect.width() / 24.;
    for x in [-3.5, 3.5] {
        let center = rect.center() + vec2(x * unit, 0.);
        p.rect_filled(
            Rect::from_center_size(center, vec2(4.4, 13.) * unit),
            2.,
            color,
        );
    }
}

pub fn draw_prev(p: &Painter, rect: Rect, color: Color32) {
    transport(p, rect, color, true, true);
}

pub fn draw_next(p: &Painter, rect: Rect, color: Color32) {
    transport(p, rect, color, true, false);
}

pub fn draw_thumbs_up(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    let pts = vec![
        pos2(c.x - s * 0.35, c.y - s * 0.15),
        pos2(c.x - s * 0.05, c.y - s * 0.95),
        pos2(c.x + s * 0.25, c.y - s * 0.85),
        pos2(c.x + s * 0.20, c.y - s * 0.25),
        pos2(c.x + s * 0.90, c.y - s * 0.25),
        pos2(c.x + s * 0.75, c.y + s * 0.75),
        pos2(c.x - s * 0.35, c.y + s * 0.75),
    ];
    p.add(egui::Shape::closed_line(pts, Stroke::new(1.5_f32, color)));
    p.rect_stroke(
        Rect::from_center_size(pos2(c.x - s * 0.68, c.y + s * 0.3), vec2(s * 0.42, s * 0.9)),
        1.0,
        Stroke::new(1.5_f32, color),
        egui::StrokeKind::Inside,
    );
}

pub fn draw_thumbs_up_filled(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    let pts = vec![
        pos2(c.x - s * 0.35, c.y - s * 0.15),
        pos2(c.x - s * 0.05, c.y - s * 0.95),
        pos2(c.x + s * 0.25, c.y - s * 0.85),
        pos2(c.x + s * 0.20, c.y - s * 0.25),
        pos2(c.x + s * 0.90, c.y - s * 0.25),
        pos2(c.x + s * 0.75, c.y + s * 0.75),
        pos2(c.x - s * 0.35, c.y + s * 0.75),
    ];
    p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    p.rect_filled(
        Rect::from_center_size(pos2(c.x - s * 0.68, c.y + s * 0.3), vec2(s * 0.42, s * 0.9)),
        1.0,
        color,
    );
}

pub fn draw_thumbs_down(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    let pts = vec![
        pos2(c.x - s * 0.35, c.y + s * 0.15),
        pos2(c.x - s * 0.05, c.y + s * 0.95),
        pos2(c.x + s * 0.25, c.y + s * 0.85),
        pos2(c.x + s * 0.20, c.y + s * 0.25),
        pos2(c.x + s * 0.90, c.y + s * 0.25),
        pos2(c.x + s * 0.75, c.y - s * 0.75),
        pos2(c.x - s * 0.35, c.y - s * 0.75),
    ];
    p.add(egui::Shape::closed_line(pts, Stroke::new(1.5_f32, color)));
    p.rect_stroke(
        Rect::from_center_size(pos2(c.x - s * 0.68, c.y - s * 0.3), vec2(s * 0.42, s * 0.9)),
        1.0,
        Stroke::new(1.5_f32, color),
        egui::StrokeKind::Inside,
    );
}

pub fn draw_thumbs_down_filled(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    let pts = vec![
        pos2(c.x - s * 0.35, c.y + s * 0.15),
        pos2(c.x - s * 0.05, c.y + s * 0.95),
        pos2(c.x + s * 0.25, c.y + s * 0.85),
        pos2(c.x + s * 0.20, c.y + s * 0.25),
        pos2(c.x + s * 0.90, c.y + s * 0.25),
        pos2(c.x + s * 0.75, c.y - s * 0.75),
        pos2(c.x - s * 0.35, c.y - s * 0.75),
    ];
    p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    p.rect_filled(
        Rect::from_center_size(pos2(c.x - s * 0.68, c.y - s * 0.3), vec2(s * 0.42, s * 0.9)),
        1.0,
        color,
    );
}

fn media_glyph(p: &Painter, rect: Rect, color: Color32) -> Glyph<'_> {
    let mut glyph = Glyph::new(p, rect.shrink(rect.width() * 0.1), color);
    glyph.stroke.width = (rect.width() * 0.056).clamp(1.3, 2.);
    glyph
}

fn speaker(g: &Glyph<'_>) {
    g.path(&[(11, 4), (6, 9), (3, 9), (3, 15), (6, 15), (11, 20), (11, 4)]);
}

pub fn draw_volume(p: &Painter, rect: Rect, color: Color32) {
    let g = media_glyph(p, rect, color);
    speaker(&g);
    for radius in [5., 9.] {
        let arc = (-5..=5)
            .map(|i| {
                let angle = i as f32 * 0.145;
                g.at(12. + radius * angle.cos(), 12. + radius * angle.sin())
            })
            .collect();
        p.add(egui::Shape::line(arc, g.stroke));
    }
}

pub fn draw_mute(p: &Painter, rect: Rect, color: Color32) {
    let g = media_glyph(p, rect, color);
    speaker(&g);
    g.path(&[(15, 9), (21, 15)]);
    g.path(&[(15, 15), (21, 9)]);
}

pub fn draw_repeat(p: &Painter, rect: Rect, color: Color32) {
    let g = media_glyph(p, rect, color);
    g.path(&[(3, 13), (3, 10), (4, 8), (6, 7), (20, 7)]);
    g.path(&[(17, 4), (20, 7), (17, 10)]);
    g.path(&[(21, 11), (21, 14), (20, 16), (18, 17), (4, 17)]);
    g.path(&[(7, 14), (4, 17), (7, 20)]);
}

pub fn draw_repeat_one(p: &Painter, rect: Rect, color: Color32) {
    draw_repeat(p, rect, color);
    let g = media_glyph(p, rect, color);
    g.path(&[(10, 11), (12, 10), (12, 14)]);
}

pub fn draw_shuffle(p: &Painter, rect: Rect, color: Color32) {
    let g = media_glyph(p, rect, color);
    g.path(&[(3, 17), (6, 17), (8, 16), (15, 8), (17, 7), (21, 7)]);
    g.path(&[(3, 7), (6, 7), (8, 8), (9, 9)]);
    g.path(&[(14, 15), (15, 16), (17, 17), (21, 17)]);
    for y in [7, 17] {
        g.path(&[(18, y - 3), (21, y), (18, y + 3)]);
    }
}

pub fn draw_miniplayer(p: &Painter, rect: Rect, color: Color32) {
    let g = media_glyph(p, rect, color);
    p.rect_stroke(
        Rect::from_min_max(g.at(2., 4.), g.at(22., 20.)),
        3.,
        g.stroke,
        egui::StrokeKind::Middle,
    );
    p.rect_filled(
        Rect::from_min_max(g.at(11., 11.), g.at(19., 17.)),
        1.5,
        color,
    );
}

pub fn draw_download(p: &Painter, rect: Rect, color: Color32) {
    let c: Pos2 = rect.center();
    let s = rect.width() * 0.28;
    let stroke = Stroke::new(1.6_f32, color);
    p.line_segment([pos2(c.x, c.y - s), pos2(c.x, c.y + s * 0.55)], stroke);
    p.line_segment(
        [
            pos2(c.x - s * 0.55, c.y + s * 0.05),
            pos2(c.x, c.y + s * 0.6),
        ],
        stroke,
    );
    p.line_segment(
        [
            pos2(c.x + s * 0.55, c.y + s * 0.05),
            pos2(c.x, c.y + s * 0.6),
        ],
        stroke,
    );
    p.line_segment([pos2(c.x - s, c.y + s), pos2(c.x + s, c.y + s)], stroke);
}

pub fn draw_menu(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let hw = rect.width() * 0.32;
    let dy = rect.height() * 0.22;
    let stroke = Stroke::new(1.7_f32, color);
    p.line_segment([pos2(c.x - hw, c.y - dy), pos2(c.x + hw, c.y - dy)], stroke);
    p.line_segment([pos2(c.x - hw, c.y), pos2(c.x + hw, c.y)], stroke);
    p.line_segment([pos2(c.x - hw, c.y + dy), pos2(c.x + hw, c.y + dy)], stroke);
}

pub fn draw_back(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    let stroke = Stroke::new(1.7_f32, color);
    p.line_segment([pos2(c.x - s, c.y), pos2(c.x + s, c.y)], stroke);
    p.line_segment(
        [pos2(c.x - s, c.y), pos2(c.x - s * 0.2, c.y - s * 0.72)],
        stroke,
    );
    p.line_segment(
        [pos2(c.x - s, c.y), pos2(c.x - s * 0.2, c.y + s * 0.72)],
        stroke,
    );
}

pub fn draw_refresh(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.29;
    let stroke = Stroke::new(1.6_f32, color);
    let mut pts = Vec::with_capacity(14);
    for i in 0..=12 {
        let a = -0.3 + (i as f32 / 12.0) * std::f32::consts::TAU * 0.78;
        pts.push(pos2(c.x + r * a.cos(), c.y + r * a.sin()));
    }
    p.add(egui::Shape::line(pts, stroke));
    let tip = pos2(c.x + r * (-0.3_f32).cos(), c.y + r * (-0.3_f32).sin());
    p.line_segment([tip, pos2(tip.x - r * 0.48, tip.y - r * 0.15)], stroke);
    p.line_segment([tip, pos2(tip.x - r * 0.05, tip.y - r * 0.55)], stroke);
}

pub fn draw_user(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.34;
    let stroke = Stroke::new(1.5_f32, color);
    p.circle_stroke(c, r, stroke);
    p.circle_stroke(pos2(c.x, c.y - r * 0.22), r * 0.30, stroke);
    let mut arc = Vec::with_capacity(9);
    for i in 0..=8 {
        let t = i as f32 / 8.0;
        let a = std::f32::consts::PI * (1.15 + t * 0.70);
        arc.push(pos2(
            c.x + r * 0.62 * a.cos(),
            c.y + r * 0.82 + r * 0.52 * a.sin(),
        ));
    }
    p.add(egui::Shape::line(arc, stroke));
}

pub fn draw_sliders(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.32;
    let stroke = Stroke::new(1.5_f32, color);
    for (dy, knob_x) in [(-0.55_f32, -0.25_f32), (0.0, 0.30), (0.55, -0.10)] {
        let y = c.y + s * dy;
        p.line_segment([pos2(c.x - s, y), pos2(c.x + s, y)], stroke);
        p.circle_filled(pos2(c.x + s * knob_x, y), 2.5, color);
    }
}

pub fn draw_disc(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.33;
    p.circle_stroke(c, r, Stroke::new(1.6_f32, color));
    p.circle_stroke(c, r * 0.32, Stroke::new(1.4_f32, color));
}

pub fn draw_history(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.32;
    let stroke = Stroke::new(1.5_f32, color);
    p.circle_stroke(c, r, stroke);
    p.line_segment([c, pos2(c.x, c.y - r * 0.55)], stroke);
    p.line_segment([c, pos2(c.x + r * 0.45, c.y + r * 0.22)], stroke);
}

pub fn draw_palette(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.32;
    p.circle_stroke(c, r, Stroke::new(1.5_f32, color));
    p.circle_filled(pos2(c.x - r * 0.38, c.y - r * 0.18), 1.6, color);
    p.circle_filled(pos2(c.x, c.y - r * 0.42), 1.6, color);
    p.circle_filled(pos2(c.x + r * 0.38, c.y - r * 0.18), 1.6, color);
    p.circle_filled(pos2(c.x + r * 0.22, c.y + r * 0.32), 2.0, color);
}

pub fn draw_keyboard(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.32;
    p.rect_stroke(
        Rect::from_center_size(c, vec2(s * 2.1, s * 1.35)),
        2.5,
        Stroke::new(1.5_f32, color),
        egui::StrokeKind::Inside,
    );
    p.line_segment(
        [
            pos2(c.x - s * 0.55, c.y + s * 0.32),
            pos2(c.x + s * 0.55, c.y + s * 0.32),
        ],
        Stroke::new(1.5_f32, color),
    );
    for dx in [-0.55_f32, -0.18, 0.18, 0.55] {
        p.circle_filled(pos2(c.x + s * dx, c.y - s * 0.18), 1.3, color);
    }
}

pub fn draw_globe(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.32;
    let stroke = Stroke::new(1.5_f32, color);
    p.circle_stroke(c, r, stroke);
    p.line_segment([pos2(c.x - r, c.y), pos2(c.x + r, c.y)], stroke);
    p.line_segment([pos2(c.x, c.y - r), pos2(c.x, c.y + r)], stroke);
}

pub fn draw_plug(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.30;
    let stroke = Stroke::new(1.6_f32, color);
    p.line_segment(
        [
            pos2(c.x - s * 0.4, c.y - s * 0.85),
            pos2(c.x - s * 0.4, c.y - s * 0.25),
        ],
        stroke,
    );
    p.line_segment(
        [
            pos2(c.x + s * 0.4, c.y - s * 0.85),
            pos2(c.x + s * 0.4, c.y - s * 0.25),
        ],
        stroke,
    );
    p.rect_stroke(
        Rect::from_center_size(pos2(c.x, c.y + s * 0.08), vec2(s * 1.3, s * 0.72)),
        2.0,
        stroke,
        egui::StrokeKind::Inside,
    );
    p.line_segment(
        [pos2(c.x, c.y + s * 0.44), pos2(c.x, c.y + s * 0.95)],
        stroke,
    );
}

pub fn draw_info(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.32;
    let stroke = Stroke::new(1.5_f32, color);
    p.circle_stroke(c, r, stroke);
    p.circle_filled(pos2(c.x, c.y - r * 0.42), 1.4, color);
    p.line_segment(
        [pos2(c.x, c.y - r * 0.08), pos2(c.x, c.y + r * 0.52)],
        Stroke::new(1.7_f32, color),
    );
}

pub fn draw_stream_music_logo(ui: &mut Ui, accent: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 20.0), Sense::click());
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius::same(6), accent);
    let c = rect.center();
    let r = 4.6;
    p.add(egui::Shape::convex_polygon(
        vec![
            pos2(c.x - r * 0.55, c.y - r * 0.92),
            pos2(c.x - r * 0.55, c.y + r * 0.92),
            pos2(c.x + r * 1.05, c.y),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
    resp
}
