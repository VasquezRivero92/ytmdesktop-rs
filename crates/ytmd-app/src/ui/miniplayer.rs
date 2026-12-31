use crate::image_cache::ImageCache;
use crate::ui::icons;
use crate::ui::theme::{
    format_duration, ACCENT_RED, BG_ELEVATED, BG_PRIMARY, BORDER_SUBTLE, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use egui::{
    pos2, vec2, Color32, Context, CornerRadius, Image, Rect, RichText, Sense, Stroke, Vec2,
};
use tokio::sync::mpsc;
use ytmd_core::{LikeStatus, PlayerCommand, PlayerState, RepeatMode, VideoState};

pub fn render_miniplayer(
    ctx: &Context,
    exit_miniplayer: &mut bool,
    show_queue: &mut bool,
    state: &PlayerState,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
) {
    let queue_items: &[ytmd_core::PlayerQueueItem] = state
        .queue
        .as_ref()
        .map(|q| q.items.as_slice())
        .unwrap_or(&[]);
    let has_queue = !queue_items.is_empty();
    let expanded = has_queue && *show_queue;

    let active =
        state.track_state == VideoState::Playing || state.track_state == VideoState::Buffering;
    ctx.request_repaint_after(std::time::Duration::from_millis(if active {
        250
    } else {
        1000
    }));

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(BG_PRIMARY).inner_margin(14.0))
        .show(ctx, |ui| {
            // 1. Track header: Artwork + Title/Artist + Quick Actions
            ui.horizontal(|ui| {
                let thumb_url = state
                    .video_details
                    .as_ref()
                    .and_then(|v| v.best_thumbnail_url())
                    .unwrap_or("");
                if let Some(tex) = images.get_or_request(thumb_url) {
                    ui.add(
                        Image::new(tex)
                            .fit_to_exact_size(Vec2::splat(64.0))
                            .corner_radius(CornerRadius::same(8)),
                    );
                } else {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                    ui.painter().rect_filled(
                        rect,
                        CornerRadius::same(8),
                        Color32::from_rgb(36, 36, 36),
                    );
                }

                ui.add_space(12.0);
                ui.vertical(|ui| {
                    if let Some(ref v) = state.video_details {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&v.title)
                                    .color(TEXT_PRIMARY)
                                    .size(15.0)
                                    .strong(),
                            )
                            .truncate(),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(&v.author).color(TEXT_SECONDARY).size(12.5),
                            )
                            .truncate(),
                        );
                    } else {
                        ui.label(
                            RichText::new("Sin reproducción activa")
                                .color(TEXT_SECONDARY)
                                .size(13.5),
                        );
                    }

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let like_status = state
                            .video_details
                            .as_ref()
                            .map(|v| v.like_status)
                            .unwrap_or(LikeStatus::Unknown);
                        let like_col = if like_status == LikeStatus::Like {
                            Color32::WHITE
                        } else {
                            TEXT_SECONDARY
                        };
                        if icons::icon_button(
                            ui,
                            28.0,
                            like_col,
                            Color32::WHITE,
                            if like_status == LikeStatus::Like {
                                "Quitar Me gusta"
                            } else {
                                "Me gusta"
                            },
                            if like_status == LikeStatus::Like {
                                icons::draw_thumbs_up_filled
                            } else {
                                icons::draw_thumbs_up
                            },
                        )
                        .clicked()
                        {
                            let _ = cmd_tx.send(PlayerCommand::ToggleLike);
                        }

                        let dislike_col = if like_status == LikeStatus::Dislike {
                            Color32::WHITE
                        } else {
                            TEXT_SECONDARY
                        };
                        if icons::icon_button(
                            ui,
                            28.0,
                            dislike_col,
                            Color32::WHITE,
                            if like_status == LikeStatus::Dislike {
                                "Quitar No me gusta"
                            } else {
                                "No me gusta"
                            },
                            if like_status == LikeStatus::Dislike {
                                icons::draw_thumbs_down_filled
                            } else {
                                icons::draw_thumbs_down
                            },
                        )
                        .clicked()
                        {
                            let _ = cmd_tx.send(PlayerCommand::ToggleDislike);
                        }

                        if has_queue {
                            ui.add_space(6.0);
                            let pill_fill = if *show_queue {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 28)
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 12)
                            };
                            let pill_text = format!("Cola ({})", queue_items.len());
                            let resp = ui.add(
                                egui::Button::new(
                                    RichText::new(pill_text)
                                        .color(if *show_queue {
                                            Color32::WHITE
                                        } else {
                                            TEXT_SECONDARY
                                        })
                                        .size(11.5),
                                )
                                .fill(pill_fill)
                                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .corner_radius(CornerRadius::same(12))
                                .min_size(Vec2::new(0.0, 24.0)),
                            );
                            if resp.clicked() {
                                *show_queue = !*show_queue;
                                #[cfg(not(windows))]
                                {
                                    let new_h = if *show_queue { 460.0 } else { 215.0 };
                                    let cur_w = ctx.screen_rect().width().max(350.0);
                                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                                        Vec2::new(cur_w, new_h),
                                    ));
                                }
                            }
                        }

                        ui.add_space(6.0);
                        let full_resp = ui.add(
                            egui::Button::new(
                                RichText::new("↗ Completo").color(TEXT_SECONDARY).size(11.5),
                            )
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(12))
                            .min_size(Vec2::new(0.0, 24.0)),
                        );
                        if full_resp.clicked() {
                            *exit_miniplayer = true;
                        }
                    });
                });
            });

            ui.add_space(10.0);

            // 2. Full-width YouTube Music red seek bar
            let total = state
                .video_details
                .as_ref()
                .map(|v| v.duration_seconds)
                .unwrap_or(0)
                .max(1) as f64;
            let pos = state.video_progress.clamp(0.0, total);
            let frac = (pos / total).clamp(0.0, 1.0) as f32;

            let bar_width = ui.available_width();
            let (prog_rect, prog_resp) =
                ui.allocate_exact_size(Vec2::new(bar_width, 14.0), Sense::click_and_drag());
            let hovered = prog_resp.hovered() || prog_resp.dragged();
            let track_h = if hovered { 4.5 } else { 3.0 };
            let center_y = prog_rect.center().y;
            let track_y = center_y - track_h * 0.5;

            let display_frac = if prog_resp.dragged() {
                prog_resp
                    .interact_pointer_pos()
                    .map(|p| ((p.x - prog_rect.left()) / bar_width).clamp(0.0, 1.0))
                    .unwrap_or(frac)
            } else {
                frac
            };

            ui.painter().rect_filled(
                Rect::from_min_size(pos2(prog_rect.left(), track_y), vec2(bar_width, track_h)),
                1.5,
                Color32::from_rgb(60, 60, 60),
            );
            ui.painter().rect_filled(
                Rect::from_min_size(
                    pos2(prog_rect.left(), track_y),
                    vec2(bar_width * display_frac, track_h),
                ),
                1.5,
                ACCENT_RED,
            );
            if hovered || state.video_details.is_some() {
                let knob_r = if hovered { 6.5 } else { 5.0 };
                ui.painter().circle_filled(
                    pos2(prog_rect.left() + bar_width * display_frac, center_y),
                    knob_r,
                    ACCENT_RED,
                );
            }
            if (prog_resp.clicked() || prog_resp.drag_stopped()) && state.video_details.is_some() {
                if let Some(pointer) = prog_resp.interact_pointer_pos() {
                    let click_frac =
                        ((pointer.x - prog_rect.left()) / bar_width).clamp(0.0, 1.0) as f64;
                    let _ = cmd_tx.send(PlayerCommand::SeekTo(click_frac * total));
                }
            }

            // Timestamps row
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format_duration(pos as u64))
                        .color(TEXT_SECONDARY)
                        .size(11.0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format_duration(total as u64))
                            .color(TEXT_SECONDARY)
                            .size(11.0),
                    );
                });
            });

            ui.add_space(4.0);

            // 3. Centered large playback controls (YouTube Music style)
            let controls_w: f32 = 34.0 + 12.0 + 44.0 + 12.0 + 50.0 + 12.0 + 44.0 + 12.0 + 34.0;
            let (row_rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 54.0), Sense::hover());
            let controls_rect = Rect::from_center_size(
                row_rect.center(),
                Vec2::new(controls_w.min(row_rect.width()), 54.0),
            );
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(controls_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;

                    let shuffle_enabled = state
                        .queue
                        .as_ref()
                        .map(|q| q.shuffle_enabled)
                        .unwrap_or(false);
                    let shuffle_col = if shuffle_enabled {
                        ACCENT_RED
                    } else {
                        TEXT_SECONDARY
                    };
                    if icons::icon_button(
                        ui,
                        34.0,
                        shuffle_col,
                        Color32::WHITE,
                        "Aleatorio",
                        icons::draw_shuffle,
                    )
                    .clicked()
                    {
                        let _ = cmd_tx.send(PlayerCommand::ToggleShuffle);
                    }

                    if icons::icon_button(
                        ui,
                        44.0,
                        TEXT_PRIMARY,
                        Color32::WHITE,
                        "Anterior",
                        icons::draw_prev,
                    )
                    .clicked()
                    {
                        let _ = cmd_tx.send(PlayerCommand::Previous);
                    }

                    // Large circular white Play/Pause button (50x50)
                    let (pp_rect, pp_resp) =
                        ui.allocate_exact_size(Vec2::splat(50.0), Sense::click());
                    let pp_fill = if pp_resp.hovered() {
                        Color32::from_rgb(235, 235, 235)
                    } else {
                        Color32::WHITE
                    };
                    ui.painter().circle_filled(pp_rect.center(), 24.0, pp_fill);
                    let icon_rect = pp_rect.shrink(6.0);
                    let icon_col = Color32::from_rgb(15, 15, 15);
                    if state.track_state == VideoState::Playing {
                        icons::draw_pause(ui.painter(), icon_rect, icon_col);
                    } else {
                        icons::draw_play(ui.painter(), icon_rect, icon_col);
                    }
                    let pp_tip = if state.track_state == VideoState::Playing {
                        "Pausar"
                    } else {
                        "Reproducir"
                    };
                    if pp_resp.on_hover_text(pp_tip).clicked() {
                        let _ = cmd_tx.send(PlayerCommand::PlayPause);
                    }

                    if icons::icon_button(
                        ui,
                        44.0,
                        TEXT_PRIMARY,
                        Color32::WHITE,
                        "Siguiente",
                        icons::draw_next,
                    )
                    .clicked()
                    {
                        let _ = cmd_tx.send(PlayerCommand::Next);
                    }

                    let repeat_mode = state
                        .queue
                        .as_ref()
                        .map(|q| q.repeat_mode)
                        .unwrap_or(RepeatMode::None);
                    let rep_col = if repeat_mode != RepeatMode::None {
                        ACCENT_RED
                    } else {
                        TEXT_SECONDARY
                    };
                    if icons::icon_button(
                        ui,
                        34.0,
                        rep_col,
                        Color32::WHITE,
                        "Repetir",
                        if repeat_mode == RepeatMode::One {
                            icons::draw_repeat_one
                        } else {
                            icons::draw_repeat
                        },
                    )
                    .clicked()
                    {
                        let _ = cmd_tx.send(PlayerCommand::CycleRepeat);
                    }
                },
            );

            // 4. Floating Playlist / Queue drawer
            if expanded {
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("A continuación")
                            .color(TEXT_PRIMARY)
                            .size(12.5)
                            .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} canciones", queue_items.len()))
                                .color(TEXT_SECONDARY)
                                .size(11.5),
                        );
                    });
                });
                ui.add_space(4.0);

                let current_vid = state.video_details.as_ref().map(|v| v.id.as_str());
                let row_h = 46.0;
                egui::ScrollArea::vertical()
                    .id_salt("miniplayer_queue_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, queue_items.len(), |ui, row_range| {
                        for idx in row_range {
                            let item = &queue_items[idx];
                            let is_current =
                                item.selected || current_vid == Some(item.video_id.as_str());
                            let (row_rect, row_resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), row_h),
                                Sense::click(),
                            );

                            let bg = if is_current {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 20)
                            } else if row_resp.hovered() {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 10)
                            } else {
                                Color32::TRANSPARENT
                            };
                            if bg != Color32::TRANSPARENT {
                                ui.painter()
                                    .rect_filled(row_rect, CornerRadius::same(6), bg);
                            }

                            // Thumbnail
                            let thumb_rect = Rect::from_min_size(
                                pos2(row_rect.left() + 6.0, row_rect.center().y - 18.0),
                                Vec2::splat(36.0),
                            );
                            let item_thumb =
                                item.thumbnails.last().map(|t| t.url.as_str()).unwrap_or("");
                            if let Some(tex) = images.get_or_request(item_thumb) {
                                ui.put(
                                    thumb_rect,
                                    Image::new(tex)
                                        .fit_to_exact_size(Vec2::splat(36.0))
                                        .corner_radius(CornerRadius::same(4)),
                                );
                            } else {
                                ui.painter().rect_filled(
                                    thumb_rect,
                                    CornerRadius::same(4),
                                    BG_ELEVATED,
                                );
                            }

                            // Title + Author
                            let text_left = thumb_rect.right() + 8.0;
                            let dur_reserve = 46.0;
                            let text_rect = Rect::from_min_max(
                                pos2(text_left, row_rect.top() + 5.0),
                                pos2(
                                    (row_rect.right() - dur_reserve).max(text_left + 40.0),
                                    row_rect.bottom() - 5.0,
                                ),
                            );
                            ui.scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&item.title)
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
                                            RichText::new(&item.author)
                                                .color(TEXT_SECONDARY)
                                                .size(11.5),
                                        )
                                        .truncate(),
                                    );
                                });
                            });

                            // Duration on right
                            let dur_rect = Rect::from_min_max(
                                pos2(row_rect.right() - dur_reserve, row_rect.top()),
                                pos2(row_rect.right() - 6.0, row_rect.bottom()),
                            );
                            ui.scope_builder(egui::UiBuilder::new().max_rect(dur_rect), |ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(&item.duration)
                                                .color(TEXT_SECONDARY)
                                                .size(11.5),
                                        );
                                    },
                                );
                            });

                            if row_resp.clicked() {
                                let _ = cmd_tx.send(PlayerCommand::PlayQueueIndex(idx));
                            }
                        }
                    });
            }
        });
}
