use crate::image_cache::ImageCache;
use crate::ui::theme::{
    ACCENT_RED, BG_ELEVATED, BG_PRIMARY, BORDER_SUBTLE, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::video_player::VideoPlayer;
use egui::{
    pos2, Align, Color32, Context, CornerRadius, Id, Image, Layout, Order, Rect, RichText, Sense,
    Stroke, Vec2,
};
use tokio::sync::mpsc;
use ytmd_core::{PlayerCommand, PlayerState};

pub fn render_watch_overlay(
    ctx: &Context,
    open: &mut bool,
    state: &PlayerState,
    video_player: &VideoPlayer,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
    bottom_bar_height: f32,
) {
    let t = ctx.animate_bool_with_time(Id::new("watch_overlay_anim"), *open, 0.24);
    if t <= 0.001 {
        return;
    }

    let eased = 1.0 - (1.0 - t).powi(3);
    let screen = ctx.screen_rect();
    let area_h = (screen.height() - bottom_bar_height).max(200.0);
    let y_offset = (1.0 - eased) * area_h;
    let overlay_rect = Rect::from_min_size(
        pos2(screen.left(), screen.top() + y_offset),
        Vec2::new(screen.width(), area_h),
    );

    egui::Area::new(Id::new("watch_overlay_area"))
        .order(Order::Foreground)
        .fixed_pos(overlay_rect.min)
        .show(ctx, |ui| {
            ui.set_clip_rect(Rect::from_min_size(
                screen.min,
                Vec2::new(screen.width(), area_h),
            ));

            egui::Frame::new()
                .fill(BG_PRIMARY)
                .inner_margin(egui::Margin::symmetric(24, 16))
                .show(ui, |ui| {
                    ui.set_min_size(overlay_rect.size() - Vec2::new(48.0, 32.0));
                    ui.set_max_size(overlay_rect.size() - Vec2::new(48.0, 32.0));

                    // Top bar with status badge and close button
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width(), 32.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let badge_text = if video_player.is_loading() {
                                "Cargando video..."
                            } else if video_player.texture().is_some() {
                                "Video activo"
                            } else {
                                "Reproduciendo"
                            };
                            egui::Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 16))
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(egui::Margin::symmetric(10, 4))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(badge_text).color(TEXT_SECONDARY).size(11.5),
                                    );
                                });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("▼  Cerrar video (solo audio)")
                                                .color(Color32::WHITE)
                                                .size(12.5),
                                        )
                                        .fill(BG_ELEVATED)
                                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                        .corner_radius(CornerRadius::same(16))
                                        .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    *open = false;
                                }
                            });
                        },
                    );

                    ui.add_space(14.0);

                    let queue_items: &[ytmd_core::PlayerQueueItem] = state
                        .queue
                        .as_ref()
                        .map(|q| q.items.as_slice())
                        .unwrap_or(&[]);
                    let has_queue = !queue_items.is_empty();

                    let body_w = ui.available_width();
                    let body_h = ui.available_height();
                    let queue_w = if has_queue {
                        (body_w * 0.30).clamp(310.0, 420.0)
                    } else {
                        0.0
                    };
                    let gap = if has_queue { 24.0 } else { 0.0 };
                    let video_col_w = (body_w - queue_w - gap).max(280.0);

                    ui.horizontal_top(|ui| {
                        // LEFT: Video stage + Title/Artist
                        ui.allocate_ui_with_layout(
                            Vec2::new(video_col_w, body_h),
                            Layout::top_down(Align::Center),
                            |ui| {
                                let max_stage_h = (body_h - 84.0).max(160.0);
                                let stage_w = video_col_w.min(max_stage_h * (16.0 / 9.0));
                                let stage_h = stage_w * (9.0 / 16.0);
                                let top_pad = ((max_stage_h - stage_h) * 0.35).max(4.0);
                                ui.add_space(top_pad);

                                if let Some(tex) = video_player.texture() {
                                    ui.add(
                                        Image::new(tex)
                                            .fit_to_exact_size(Vec2::new(stage_w, stage_h))
                                            .corner_radius(CornerRadius::same(10)),
                                    );
                                } else {
                                    // Fallback album artwork while video loads or if audio-only
                                    let thumb_url = state
                                        .video_details
                                        .as_ref()
                                        .and_then(|v| v.best_thumbnail_url())
                                        .unwrap_or("");
                                    if let Some(tex) = images.get_or_request(thumb_url) {
                                        let art_s = stage_h.min(340.0);
                                        ui.add(
                                            Image::new(tex)
                                                .fit_to_exact_size(Vec2::splat(art_s))
                                                .corner_radius(CornerRadius::same(10)),
                                        );
                                    } else {
                                        let (r, _) = ui.allocate_exact_size(
                                            Vec2::new(stage_w, stage_h),
                                            Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            r,
                                            CornerRadius::same(10),
                                            BG_ELEVATED,
                                        );
                                    }
                                    if let Some(err) = video_player.error() {
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(err).color(TEXT_SECONDARY).size(12.0),
                                        );
                                    }
                                }

                                ui.add_space(14.0);
                                if let Some(ref v) = state.video_details {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&v.title)
                                                .color(TEXT_PRIMARY)
                                                .size(18.0)
                                                .strong(),
                                        )
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&v.author)
                                                .color(TEXT_SECONDARY)
                                                .size(14.0),
                                        )
                                        .truncate(),
                                    );
                                }
                            },
                        );

                        // RIGHT: Playlist / Queue panel
                        if has_queue {
                            ui.add_space(gap);
                            egui::Frame::new()
                                .fill(Color32::from_rgb(16, 16, 16))
                                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(12.0)
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_min_size(Vec2::new(queue_w - 24.0, body_h - 24.0));
                                        ui.set_max_size(Vec2::new(queue_w - 24.0, body_h - 24.0));

                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("A continuación")
                                                    .color(TEXT_PRIMARY)
                                                    .size(14.0)
                                                    .strong(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} canciones",
                                                            queue_items.len()
                                                        ))
                                                        .color(TEXT_SECONDARY)
                                                        .size(12.0),
                                                    );
                                                },
                                            );
                                        });
                                        ui.add_space(8.0);
                                        ui.separator();
                                        ui.add_space(6.0);

                                        let current_vid =
                                            state.video_details.as_ref().map(|v| v.id.as_str());
                                        let row_h = 52.0;
                                        egui::ScrollArea::vertical()
                                            .id_salt("watch_overlay_queue_scroll")
                                            .auto_shrink([false, false])
                                            .show_rows(
                                                ui,
                                                row_h,
                                                queue_items.len(),
                                                |ui, row_range| {
                                                    for idx in row_range {
                                                        let item = &queue_items[idx];
                                                        let is_current = item.selected
                                                            || current_vid
                                                                == Some(item.video_id.as_str());
                                                        let (row_rect, row_resp) = ui
                                                            .allocate_exact_size(
                                                                Vec2::new(
                                                                    ui.available_width(),
                                                                    row_h,
                                                                ),
                                                                Sense::click(),
                                                            );

                                                        let bg = if is_current {
                                                            Color32::from_rgba_unmultiplied(
                                                                255, 255, 255, 22,
                                                            )
                                                        } else if row_resp.hovered() {
                                                            Color32::from_rgba_unmultiplied(
                                                                255, 255, 255, 10,
                                                            )
                                                        } else {
                                                            Color32::TRANSPARENT
                                                        };
                                                        if bg != Color32::TRANSPARENT {
                                                            ui.painter().rect_filled(
                                                                row_rect,
                                                                CornerRadius::same(6),
                                                                bg,
                                                            );
                                                        }

                                                        let thumb_rect = Rect::from_min_size(
                                                            pos2(
                                                                row_rect.left() + 6.0,
                                                                row_rect.center().y - 21.0,
                                                            ),
                                                            Vec2::splat(42.0),
                                                        );
                                                        let item_thumb = item
                                                            .thumbnails
                                                            .last()
                                                            .map(|t| t.url.as_str())
                                                            .unwrap_or("");
                                                        if let Some(tex) =
                                                            images.get_or_request(item_thumb)
                                                        {
                                                            ui.put(
                                                                thumb_rect,
                                                                Image::new(tex)
                                                                    .fit_to_exact_size(Vec2::splat(
                                                                        42.0,
                                                                    ))
                                                                    .corner_radius(
                                                                        CornerRadius::same(4),
                                                                    ),
                                                            );
                                                        } else {
                                                            ui.painter().rect_filled(
                                                                thumb_rect,
                                                                CornerRadius::same(4),
                                                                BG_ELEVATED,
                                                            );
                                                        }

                                                        let text_left = thumb_rect.right() + 10.0;
                                                        let dur_reserve = 48.0;
                                                        let text_rect = Rect::from_min_max(
                                                            pos2(text_left, row_rect.top() + 7.0),
                                                            pos2(
                                                                (row_rect.right() - dur_reserve)
                                                                    .max(text_left + 40.0),
                                                                row_rect.bottom() - 7.0,
                                                            ),
                                                        );
                                                        ui.scope_builder(
                                                            egui::UiBuilder::new()
                                                                .max_rect(text_rect),
                                                            |ui| {
                                                                ui.vertical(|ui| {
                                                                    ui.spacing_mut()
                                                                        .item_spacing
                                                                        .y = 2.0;
                                                                    ui.add(
                                                                        egui::Label::new(
                                                                            RichText::new(
                                                                                &item.title,
                                                                            )
                                                                            .color(if is_current {
                                                                                ACCENT_RED
                                                                            } else {
                                                                                TEXT_PRIMARY
                                                                            })
                                                                            .size(13.0)
                                                                            .strong(),
                                                                        )
                                                                        .truncate(),
                                                                    );
                                                                    ui.add(
                                                                        egui::Label::new(
                                                                            RichText::new(
                                                                                &item.author,
                                                                            )
                                                                            .color(TEXT_SECONDARY)
                                                                            .size(11.5),
                                                                        )
                                                                        .truncate(),
                                                                    );
                                                                });
                                                            },
                                                        );

                                                        let dur_rect = Rect::from_min_max(
                                                            pos2(
                                                                row_rect.right() - dur_reserve,
                                                                row_rect.top(),
                                                            ),
                                                            pos2(
                                                                row_rect.right() - 6.0,
                                                                row_rect.bottom(),
                                                            ),
                                                        );
                                                        ui.scope_builder(
                                                            egui::UiBuilder::new()
                                                                .max_rect(dur_rect),
                                                            |ui| {
                                                                ui.with_layout(
                                                                    Layout::right_to_left(
                                                                        Align::Center,
                                                                    ),
                                                                    |ui| {
                                                                        ui.label(
                                                                            RichText::new(
                                                                                &item.duration,
                                                                            )
                                                                            .color(TEXT_SECONDARY)
                                                                            .size(11.5),
                                                                        );
                                                                    },
                                                                );
                                                            },
                                                        );

                                                        if row_resp.clicked() {
                                                            let _ = cmd_tx.send(
                                                                PlayerCommand::PlayQueueIndex(idx),
                                                            );
                                                        }
                                                    }
                                                },
                                            );
                                    });
                                });
                        }
                    });
                });
        });
}
