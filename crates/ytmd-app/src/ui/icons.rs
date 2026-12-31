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

pub fn draw_home(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.34;
    let roof = vec![
        pos2(c.x, c.y - s),
        pos2(c.x + s, c.y - s * 0.1),
        pos2(c.x + s * 0.72, c.y - s * 0.1),
        pos2(c.x + s * 0.72, c.y + s * 0.88),
        pos2(c.x + s * 0.22, c.y + s * 0.88),
        pos2(c.x + s * 0.22, c.y + s * 0.28),
        pos2(c.x - s * 0.22, c.y + s * 0.28),
        pos2(c.x - s * 0.22, c.y + s * 0.88),
        pos2(c.x - s * 0.72, c.y + s * 0.88),
        pos2(c.x - s * 0.72, c.y - s * 0.1),
        pos2(c.x - s, c.y - s * 0.1),
    ];
    p.add(egui::Shape::closed_line(roof, Stroke::new(1.6_f32, color)));
}

pub fn draw_explore(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.34;
    p.circle_stroke(c, r, Stroke::new(1.6_f32, color));
    let needle = vec![
        pos2(c.x + r * 0.45, c.y - r * 0.45),
        pos2(c.x + r * 0.15, c.y + r * 0.15),
        pos2(c.x - r * 0.45, c.y + r * 0.45),
        pos2(c.x - r * 0.15, c.y - r * 0.15),
    ];
    p.add(egui::Shape::closed_line(
        needle,
        Stroke::new(1.4_f32, color),
    ));
}

pub fn draw_library(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.30;
    let r = Rect::from_center_size(pos2(c.x + s * 0.15, c.y - s * 0.15), vec2(s * 1.4, s * 1.4));
    p.rect_stroke(
        r,
        2.0,
        Stroke::new(1.5_f32, color),
        egui::StrokeKind::Inside,
    );
    p.line_segment(
        [
            pos2(c.x - s * 0.85, c.y - s * 0.3),
            pos2(c.x - s * 0.85, c.y + s * 0.85),
        ],
        Stroke::new(1.5_f32, color),
    );
    p.line_segment(
        [
            pos2(c.x - s * 0.85, c.y + s * 0.85),
            pos2(c.x + s * 0.4, c.y + s * 0.85),
        ],
        Stroke::new(1.5_f32, color),
    );
}

pub fn draw_queue(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.30;
    for dy in [-0.55_f32, 0.0, 0.55] {
        p.line_segment(
            [pos2(c.x - s, c.y + s * dy), pos2(c.x + s, c.y + s * dy)],
            Stroke::new(1.6_f32, color),
        );
    }
}

pub fn draw_lyrics(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.32;
    let note_head = pos2(c.x - s * 0.3, c.y + s * 0.45);
    p.circle_stroke(note_head, s * 0.28, Stroke::new(1.5_f32, color));
    p.line_segment(
        [
            pos2(note_head.x + s * 0.25, note_head.y),
            pos2(note_head.x + s * 0.25, c.y - s * 0.75),
        ],
        Stroke::new(1.5_f32, color),
    );
    p.line_segment(
        [
            pos2(note_head.x + s * 0.25, c.y - s * 0.75),
            pos2(c.x + s * 0.65, c.y - s * 0.45),
        ],
        Stroke::new(1.8_f32, color),
    );
}

pub fn draw_settings(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.28;
    p.circle_stroke(c, r, Stroke::new(1.6_f32, color));
    p.circle_filled(c, r * 0.35, color);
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

pub fn draw_play(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.30;
    p.add(egui::Shape::convex_polygon(
        vec![
            pos2(c.x - r * 0.55, c.y - r * 0.85),
            pos2(c.x - r * 0.55, c.y + r * 0.85),
            pos2(c.x + r * 0.90, c.y),
        ],
        color,
        Stroke::NONE,
    ));
}

pub fn draw_pause(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let w = rect.width() * 0.12;
    let h = rect.height() * 0.46;
    let gap = rect.width() * 0.11;
    p.rect_filled(
        Rect::from_center_size(pos2(c.x - gap, c.y), vec2(w, h)),
        1.0,
        color,
    );
    p.rect_filled(
        Rect::from_center_size(pos2(c.x + gap, c.y), vec2(w, h)),
        1.0,
        color,
    );
}

pub fn draw_prev(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.26;
    p.rect_filled(
        Rect::from_center_size(pos2(c.x - r * 0.85, c.y), vec2(2.2, r * 1.5)),
        0.5,
        color,
    );
    p.add(egui::Shape::convex_polygon(
        vec![
            pos2(c.x + r * 0.8, c.y - r * 0.75),
            pos2(c.x + r * 0.8, c.y + r * 0.75),
            pos2(c.x - r * 0.5, c.y),
        ],
        color,
        Stroke::NONE,
    ));
}

pub fn draw_next(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.width() * 0.26;
    p.rect_filled(
        Rect::from_center_size(pos2(c.x + r * 0.85, c.y), vec2(2.2, r * 1.5)),
        0.5,
        color,
    );
    p.add(egui::Shape::convex_polygon(
        vec![
            pos2(c.x - r * 0.8, c.y - r * 0.75),
            pos2(c.x - r * 0.8, c.y + r * 0.75),
            pos2(c.x + r * 0.5, c.y),
        ],
        color,
        Stroke::NONE,
    ));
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

pub fn draw_volume(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    let body = vec![
        pos2(c.x - s * 0.85, c.y - s * 0.35),
        pos2(c.x - s * 0.35, c.y - s * 0.35),
        pos2(c.x + s * 0.2, c.y - s * 0.85),
        pos2(c.x + s * 0.2, c.y + s * 0.85),
        pos2(c.x - s * 0.35, c.y + s * 0.35),
        pos2(c.x - s * 0.85, c.y + s * 0.35),
    ];
    p.add(egui::Shape::closed_line(body, Stroke::new(1.5_f32, color)));
    p.line_segment(
        [
            pos2(c.x + s * 0.55, c.y - s * 0.4),
            pos2(c.x + s * 0.55, c.y + s * 0.4),
        ],
        Stroke::new(1.5_f32, color),
    );
    p.line_segment(
        [
            pos2(c.x + s * 0.88, c.y - s * 0.68),
            pos2(c.x + s * 0.88, c.y + s * 0.68),
        ],
        Stroke::new(1.5_f32, color),
    );
}

pub fn draw_mute(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    let body = vec![
        pos2(c.x - s * 0.85, c.y - s * 0.35),
        pos2(c.x - s * 0.35, c.y - s * 0.35),
        pos2(c.x + s * 0.2, c.y - s * 0.85),
        pos2(c.x + s * 0.2, c.y + s * 0.85),
        pos2(c.x - s * 0.35, c.y + s * 0.35),
        pos2(c.x - s * 0.85, c.y + s * 0.35),
    ];
    p.add(egui::Shape::closed_line(body, Stroke::new(1.5_f32, color)));
    p.line_segment(
        [
            pos2(c.x + s * 0.48, c.y - s * 0.35),
            pos2(c.x + s * 0.95, c.y + s * 0.35),
        ],
        Stroke::new(1.6_f32, color),
    );
    p.line_segment(
        [
            pos2(c.x + s * 0.95, c.y - s * 0.35),
            pos2(c.x + s * 0.48, c.y + s * 0.35),
        ],
        Stroke::new(1.6_f32, color),
    );
}

pub fn draw_repeat(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    p.line_segment(
        [
            pos2(c.x - s * 0.75, c.y - s * 0.45),
            pos2(c.x + s * 0.75, c.y - s * 0.45),
        ],
        Stroke::new(1.6_f32, color),
    );
    p.line_segment(
        [
            pos2(c.x + s * 0.75, c.y + s * 0.45),
            pos2(c.x - s * 0.75, c.y + s * 0.45),
        ],
        Stroke::new(1.6_f32, color),
    );
    p.line_segment(
        [
            pos2(c.x + s * 0.45, c.y - s * 0.75),
            pos2(c.x + s * 0.82, c.y - s * 0.45),
        ],
        Stroke::new(1.6_f32, color),
    );
    p.line_segment(
        [
            pos2(c.x - s * 0.45, c.y + s * 0.75),
            pos2(c.x - s * 0.82, c.y + s * 0.45),
        ],
        Stroke::new(1.6_f32, color),
    );
}

pub fn draw_shuffle(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.28;
    p.line_segment(
        [
            pos2(c.x - s * 0.8, c.y - s * 0.5),
            pos2(c.x + s * 0.8, c.y + s * 0.5),
        ],
        Stroke::new(1.6_f32, color),
    );
    p.line_segment(
        [
            pos2(c.x - s * 0.8, c.y + s * 0.5),
            pos2(c.x + s * 0.8, c.y - s * 0.5),
        ],
        Stroke::new(1.6_f32, color),
    );
}

pub fn draw_miniplayer(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = rect.width() * 0.30;
    p.rect_stroke(
        Rect::from_center_size(c, vec2(s * 2.0, s * 1.45)),
        2.0,
        Stroke::new(1.5_f32, color),
        egui::StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_min_size(
            pos2(c.x + s * 0.1, c.y + s * 0.05),
            vec2(s * 0.72, s * 0.52),
        ),
        1.0,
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
