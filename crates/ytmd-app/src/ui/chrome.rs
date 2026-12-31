use super::theme::{self, ThemePalette};
use egui::{pos2, vec2, Color32, Rect, Sense, Stroke, Ui, ViewportCommand as Cmd};

pub fn controls(ui: &mut Ui, p: &ThemePalette) -> (f32, bool) {
    let en = theme::display(ui.ctx()).english;
    let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
    let width = ui.available_width();
    let step = if width < 500. { 29. } else { 42. };
    let height = if width - 3. * step - 8. < 985. {
        30.
    } else {
        38.
    };
    let origin = ui.cursor().min;
    let left = (origin.x - 4.).max(4.);
    let controls_right = left + 3. * step;
    let drag = Rect::from_min_max(
        pos2(controls_right + 1., 4.),
        pos2(origin.x + width + 12., origin.y + height + 7.),
    );
    let response = ui.interact(drag, ui.id().with("window-drag"), Sense::click_and_drag());
    if response.double_clicked() {
        ui.ctx().send_viewport_cmd(Cmd::Maximized(!max));
    } else if response.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(Cmd::StartDrag);
    }
    let mut close = false;
    for i in 0..3 {
        let r = Rect::from_min_size(pos2(left + step * i as f32, origin.y), vec2(step, height));
        let hit = ui.interact(r, ui.id().with(("caption", i)), Sense::click());
        let c = r.center();
        let painter = ui.painter();
        let hot = hit.hovered() || hit.has_focus();
        if hot {
            painter.rect_filled(
                r.shrink(1.),
                6.,
                if i == 0 {
                    Color32::from_rgb(205, 34, 54)
                } else {
                    p.bg_hover
                },
            );
        }
        let stroke = Stroke::new(
            1.2_f32,
            if hot && i == 0 {
                Color32::WHITE
            } else {
                p.text_primary
            },
        );
        match i {
            0 => {
                for dy in [-5., 5.] {
                    painter.line_segment([c - vec2(5., dy), c + vec2(5., dy)], stroke);
                }
            }
            1 => {
                let size = if max { 8. } else { 10. };
                if max {
                    painter.line_segment([c + vec2(-3., -5.), c + vec2(5., -5.)], stroke);
                    painter.line_segment([c + vec2(5., -5.), c + vec2(5., 3.)], stroke);
                }
                painter.rect_stroke(
                    Rect::from_center_size(
                        if max { c + vec2(-1., 1.) } else { c },
                        vec2(size, size),
                    ),
                    1.,
                    stroke,
                    egui::StrokeKind::Middle,
                );
            }
            _ => {
                painter.line_segment([c - vec2(5., 0.), c + vec2(5., 0.)], stroke);
            }
        }
        let label = match (i, en, max) {
            (0, true, _) => "Close",
            (0, false, _) => "Cerrar",
            (1, true, true) => "Restore",
            (1, false, true) => "Restaurar",
            (1, true, false) => "Maximize",
            (1, false, false) => "Maximizar",
            (_, true, _) => "Minimize",
            _ => "Minimizar",
        };
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        if hit.on_hover_text(label).clicked() {
            match i {
                0 => close = true,
                1 => ui.ctx().send_viewport_cmd(Cmd::Maximized(!max)),
                _ => ui.ctx().send_viewport_cmd(Cmd::Minimized(true)),
            }
        }
    }
    ((controls_right - origin.x + 8.).max(0.), close)
}

pub fn resize(ctx: &egui::Context) {
    use egui::{CursorIcon as C, ResizeDirection as D};
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(pos) = ctx.pointer_hover_pos() else {
        return;
    };
    let r = ctx.screen_rect();
    let (d, c) = match (
        pos.x < 4.,
        pos.x > r.right() - 4.,
        pos.y < 4.,
        pos.y > r.bottom() - 4.,
    ) {
        (true, _, true, _) => (D::NorthWest, C::ResizeNwSe),
        (_, true, true, _) => (D::NorthEast, C::ResizeNeSw),
        (true, _, _, true) => (D::SouthWest, C::ResizeNeSw),
        (_, true, _, true) => (D::SouthEast, C::ResizeNwSe),
        (true, _, _, _) => (D::West, C::ResizeHorizontal),
        (_, true, _, _) => (D::East, C::ResizeHorizontal),
        (_, _, true, _) => (D::North, C::ResizeVertical),
        (_, _, _, true) => (D::South, C::ResizeVertical),
        _ => return,
    };
    ctx.set_cursor_icon(c);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(Cmd::BeginResize(d));
    }
}
