use crate::image_cache::ImageCache;
use crate::ui::icons;
use crate::ui::theme::{format_duration, ThemePalette};
use egui::{pos2, vec2, Color32, CornerRadius, Rect, RichText, Sense, Slider, Stroke, Ui, Vec2};
use tokio::sync::mpsc;
use ytmd_core::{
    AbRepeat, LikeStatus, PlayerCommand, PlayerState, RepeatMode, SponsorSegment, VideoState,
};

#[allow(clippy::too_many_arguments)]
pub fn render_player_bar(
    ui: &mut Ui,
    state: &PlayerState,
    wave: &[f32],
    sponsor_segments: &[SponsorSegment],
    ab_repeat: AbRepeat,
    palette: &ThemePalette,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
    miniplayer_open: &mut bool,
    watch_overlay_open: &mut bool,
) {
    let total_secs = state
        .video_details
        .as_ref()
        .map(|v| v.duration_seconds)
        .unwrap_or(0)
        .max(1) as f64;
    let pos_secs = state.video_progress.clamp(0.0, total_secs);
    let frac = (pos_secs / total_secs).clamp(0.0, 1.0) as f32;

    // 1. Full-width YouTube Music red progress bar along the top edge of the bottom bar
    let bar_width = ui.available_width();
    let wide_t = ((bar_width - 1150.0) / 700.0).clamp(0.0, 1.0);
    let bar_min_h = 64.0 + 8.0 * wide_t;
    let thumb_size = 48.0 + 8.0 * wide_t;
    let title_size = 14.5 + 2.0 * wide_t;
    let author_size = 12.5 + 1.5 * wide_t;
    let time_size = 12.5 + 1.0 * wide_t;
    let prev_next_size = 36.0 + 6.0 * wide_t;
    let play_size = 44.0 + 10.0 * wide_t;
    let action_btn_size = 32.0 + 4.0 * wide_t;
    let vol_slider_w = 90.0 + 35.0 * wide_t;

    let (prog_rect, prog_resp) =
        ui.allocate_exact_size(Vec2::new(bar_width, 14.0), Sense::click_and_drag());
    let hovered = prog_resp.hovered() || prog_resp.dragged();
    let track_h = if hovered { 4.0 } else { 2.5 };
    let center_y = prog_rect.center().y;
    let track_y = center_y - track_h * 0.5;

    // Fill bottom half of progress strip with palette.bg_dock so the knob sits cleanly on the seam
    ui.painter().rect_filled(
        Rect::from_min_max(pos2(prog_rect.left(), center_y), prog_rect.max),
        0.0,
        palette.bg_dock,
    );

    // Show live drag preview fraction while dragging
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
        0.0,
        palette.border_subtle,
    );
    for (i, peak) in wave.iter().enumerate() {
        let f = (i as f32 + 0.5) / wave.len() as f32;
        let x = prog_rect.left() + f * bar_width;
        let h = 6.8 * peak.clamp(0., 1.).sqrt();
        if h > 0. {
            ui.painter().line_segment(
                [pos2(x, center_y - h), pos2(x, center_y + h)],
                Stroke::new(
                    (bar_width / wave.len() as f32 * 0.7).max(1.),
                    if f <= display_frac {
                        palette.accent
                    } else {
                        palette.text_secondary
                    },
                ),
            );
        }
    }
    // SponsorBlock segment markers on seek bar
    for seg in sponsor_segments {
        let s_frac = (seg.start_secs / total_secs).clamp(0.0, 1.0) as f32;
        let e_frac = (seg.end_secs / total_secs).clamp(0.0, 1.0) as f32;
        if e_frac > s_frac {
            ui.painter().rect_filled(
                Rect::from_min_size(
                    pos2(prog_rect.left() + bar_width * s_frac, track_y),
                    vec2(bar_width * (e_frac - s_frac), track_h),
                ),
                0.0,
                Color32::from_rgb(245, 195, 66),
            );
        }
    }
    // A-B repeat range highlight
    if let (Some(a), Some(b)) = (ab_repeat.a_secs, ab_repeat.b_secs) {
        let a_f = (a / total_secs).clamp(0.0, 1.0) as f32;
        let b_f = (b / total_secs).clamp(0.0, 1.0) as f32;
        if b_f > a_f {
            ui.painter().rect_filled(
                Rect::from_min_size(
                    pos2(prog_rect.left() + bar_width * a_f, track_y - 1.0),
                    vec2(bar_width * (b_f - a_f), track_h + 2.0),
                ),
                0.0,
                Color32::from_rgba_unmultiplied(110, 210, 255, 190),
            );
        }
    }
    ui.painter().rect_filled(
        Rect::from_min_size(
            pos2(prog_rect.left(), track_y),
            vec2(bar_width * display_frac, track_h),
        ),
        0.0,
        palette.accent,
    );
    if hovered || state.video_details.is_some() {
        let knob_r = if hovered { 6.0 } else { 4.5 };
        ui.painter().circle_filled(
            pos2(prog_rect.left() + bar_width * display_frac, center_y),
            knob_r,
            palette.accent,
        );
    }
    if (prog_resp.clicked() || prog_resp.drag_stopped()) && state.video_details.is_some() {
        if let Some(pointer) = prog_resp.interact_pointer_pos() {
            let click_frac = ((pointer.x - prog_rect.left()) / bar_width).clamp(0.0, 1.0) as f64;
            let _ = cmd_tx.send(PlayerCommand::SeekTo(click_frac * total_secs));
        }
    }

    if bar_width < 930. {
        super::compact::dock(
            ui,
            palette,
            state,
            cmd_tx,
            miniplayer_open,
            watch_overlay_open,
        );
        return;
    }
    // Full controls for desktop windows
    egui::Frame::new()
        .fill(palette.bg_dock)
        .inner_margin(egui::Margin::symmetric(16, 8))
        .show(ui, |ui| {
            let total_w = ui.available_width();
            let (bar_rect, _) =
                ui.allocate_exact_size(Vec2::new(total_w, bar_min_h), Sense::hover());

            let time_text = format!(
                "{} / {}",
                format_duration(pos_secs as u64),
                format_duration(total_secs as u64)
            );
            let left_w = prev_next_size * 2.0 + play_size + 12.0 + 10.0 + 88.0 + 8.0;
            let right_w = action_btn_size * 4.0 + vol_slider_w + 8.0 * 4.0 + 6.0 + 8.0;

            let left_rect = Rect::from_min_max(
                bar_rect.min,
                pos2(
                    (bar_rect.left() + left_w).min(bar_rect.right()),
                    bar_rect.bottom(),
                ),
            );
            let right_rect = Rect::from_min_max(
                pos2(
                    (bar_rect.right() - right_w).max(bar_rect.left()),
                    bar_rect.top(),
                ),
                bar_rect.max,
            );

            // LEFT: Prev, Play/Pause, Next, 0:00 / 3:22
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(left_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if icons::icon_button(
                        ui,
                        prev_next_size,
                        palette.text_primary,
                        Color32::WHITE,
                        "Anterior",
                        icons::draw_prev,
                    )
                    .clicked()
                    {
                        let _ = cmd_tx.send(PlayerCommand::Previous);
                    }

                    let (play_rect, play_resp) =
                        ui.allocate_exact_size(Vec2::splat(play_size), Sense::click());
                    let hover = super::theme::hover(ui, &play_resp);
                    let fill =
                        super::theme::mix_color(palette.accent, palette.text_primary, hover * 0.16);
                    let radius = if play_resp.is_pointer_button_down_on() {
                        0.39
                    } else {
                        0.44 + hover * 0.035
                    };
                    ui.painter().circle_filled(
                        play_rect.center(),
                        play_size * 0.52,
                        palette.accent_soft,
                    );
                    ui.painter()
                        .circle_filled(play_rect.center(), play_size * radius, fill);
                    let play_fg = super::theme::ink(fill);
                    let glyph_r =
                        Rect::from_center_size(play_rect.center(), Vec2::splat(play_size * 0.72));
                    if state.track_state == VideoState::Playing {
                        icons::draw_pause(ui.painter(), glyph_r, play_fg);
                    } else {
                        icons::draw_play(ui.painter(), glyph_r, play_fg);
                    }
                    if play_resp
                        .on_hover_text(if state.track_state == VideoState::Playing {
                            "Pausar"
                        } else {
                            "Reproducir"
                        })
                        .clicked()
                    {
                        let _ = cmd_tx.send(PlayerCommand::PlayPause);
                    }

                    if icons::icon_button(
                        ui,
                        prev_next_size,
                        palette.text_primary,
                        Color32::WHITE,
                        "Siguiente",
                        icons::draw_next,
                    )
                    .clicked()
                    {
                        let _ = cmd_tx.send(PlayerCommand::Next);
                    }

                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(time_text)
                            .color(palette.text_secondary)
                            .size(time_size),
                    );
                },
            );

            // RIGHT: Volume slider + Mute/Volume + Repeat + Shuffle + Miniplayer
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(right_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if icons::icon_button(
                        ui,
                        action_btn_size,
                        if *miniplayer_open {
                            palette.accent
                        } else {
                            palette.text_secondary
                        },
                        Color32::WHITE,
                        "Miniplayer",
                        icons::draw_miniplayer,
                    )
                    .clicked()
                    {
                        *miniplayer_open = !*miniplayer_open;
                    }

                    let shuffle_on = state
                        .queue
                        .as_ref()
                        .map(|q| q.shuffle_enabled)
                        .unwrap_or(false);
                    if icons::icon_button(
                        ui,
                        action_btn_size,
                        if shuffle_on {
                            palette.accent
                        } else {
                            palette.text_secondary
                        },
                        Color32::WHITE,
                        "Aleatorio",
                        icons::draw_shuffle,
                    )
                    .clicked()
                    {
                        let _ = cmd_tx.send(PlayerCommand::ToggleShuffle);
                    }

                    let repeat_mode = state
                        .queue
                        .as_ref()
                        .map(|q| q.repeat_mode)
                        .unwrap_or(RepeatMode::None);
                    let rep_color = match repeat_mode {
                        RepeatMode::All | RepeatMode::One => palette.accent,
                        _ => palette.text_secondary,
                    };
                    let rep_tip = match repeat_mode {
                        RepeatMode::All => "Repetir todo",
                        RepeatMode::One => "Repetir una",
                        _ => "Repetir desactivado",
                    };
                    if icons::icon_button(
                        ui,
                        action_btn_size,
                        rep_color,
                        Color32::WHITE,
                        rep_tip,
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

                    ui.add_space(6.0);
                    ui.spacing_mut().slider_width = vol_slider_w;
                    let mut vol = state.volume as f32;
                    if ui
                        .add(
                            Slider::new(&mut vol, 0.0..=100.0)
                                .show_value(false)
                                .trailing_fill(true),
                        )
                        .changed()
                    {
                        let _ = cmd_tx.send(PlayerCommand::SetVolume(vol.round() as u8));
                    }

                    let is_muted = state.muted || state.volume == 0;
                    let vol_resp = if is_muted {
                        icons::icon_button(
                            ui,
                            action_btn_size,
                            palette.text_secondary,
                            Color32::WHITE,
                            "Activar sonido",
                            icons::draw_mute,
                        )
                    } else {
                        icons::icon_button(
                            ui,
                            action_btn_size,
                            palette.text_secondary,
                            Color32::WHITE,
                            "Silenciar",
                            icons::draw_volume,
                        )
                    };
                    if vol_resp.clicked() {
                        let _ = cmd_tx.send(PlayerCommand::ToggleMute);
                    }
                },
            );

            // CENTER: Thumbnail + Title / Author + ThumbsUp / ThumbsDown
            let side_w = left_w.max(right_w);
            let center_rect = if bar_rect.width() - side_w * 2.0 >= 280.0 {
                Rect::from_min_max(
                    pos2(bar_rect.left() + side_w, bar_rect.top()),
                    pos2(bar_rect.right() - side_w, bar_rect.bottom()),
                )
            } else {
                Rect::from_min_max(
                    pos2(
                        (left_rect.right() + 12.0).min(right_rect.left()),
                        bar_rect.top(),
                    ),
                    pos2(
                        (right_rect.left() - 12.0).max(left_rect.right()),
                        bar_rect.bottom(),
                    ),
                )
            };

            let like_section_w = if state.video_details.is_some() {
                12.0 + action_btn_size * 2.0 + 4.0
            } else {
                0.0
            };
            let max_text_w = (center_rect.width() - thumb_size - 12.0 - like_section_w).max(120.0);
            let measured_text_w = if let Some(ref video) = state.video_details {
                let title_w = ui.fonts(|f| {
                    f.layout_no_wrap(
                        video.title.clone(),
                        egui::FontId::proportional(title_size),
                        palette.text_primary,
                    )
                    .size()
                    .x
                });
                let author_w = ui.fonts(|f| {
                    f.layout_no_wrap(
                        video.author.clone(),
                        egui::FontId::proportional(author_size),
                        palette.text_secondary,
                    )
                    .size()
                    .x
                });
                title_w.max(author_w) + 8.0
            } else {
                260.0
            };
            let text_col_w = measured_text_w.clamp(120.0, max_text_w.min(440.0));
            let block_w =
                (thumb_size + 12.0 + text_col_w + like_section_w).min(center_rect.width());
            let block_rect = Rect::from_center_size(center_rect.center(), vec2(block_w, bar_min_h));

            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(block_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (thumb_rect, thumb_resp) =
                        ui.allocate_exact_size(Vec2::splat(thumb_size), Sense::click());
                    let thumb_url = state
                        .video_details
                        .as_ref()
                        .and_then(|v| v.best_thumbnail_url())
                        .unwrap_or("");
                    if let Some(v) = state.video_details.as_ref() {
                        super::discover::cover(ui, images, thumb_url, &v.title, thumb_rect, false);
                    } else {
                        ui.painter()
                            .rect_filled(thumb_rect, 8., palette.bg_elevated);
                        icons::draw_disc(
                            ui.painter(),
                            thumb_rect.shrink(8.),
                            palette.text_secondary,
                        );
                    }
                    if thumb_resp.hovered() && state.video_details.is_some() {
                        ui.painter().rect_filled(
                            thumb_rect,
                            CornerRadius::same(4),
                            Color32::from_rgba_unmultiplied(0, 0, 0, 110),
                        );
                        let arrow = if *watch_overlay_open { "▼" } else { "▲" };
                        ui.painter().text(
                            thumb_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            arrow,
                            egui::FontId::proportional(14.0),
                            Color32::WHITE,
                        );
                    }
                    let thumb_tip = if *watch_overlay_open {
                        "Cerrar video (solo audio)"
                    } else {
                        "Ver video y lista de reproducción"
                    };
                    if thumb_resp.on_hover_text(thumb_tip).clicked()
                        && state.video_details.is_some()
                    {
                        *watch_overlay_open = !*watch_overlay_open;
                    }

                    ui.add_space(12.0);
                    let text_h = if state.video_details.is_some() {
                        title_size + author_size + 10.0
                    } else {
                        title_size + 6.0
                    };
                    ui.allocate_ui_with_layout(
                        Vec2::new(text_col_w, text_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            if let Some(ref video) = state.video_details {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&video.title)
                                            .color(palette.text_primary)
                                            .size(title_size)
                                            .strong(),
                                    )
                                    .truncate(),
                                );
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&video.author)
                                                .color(palette.text_secondary)
                                                .size(author_size),
                                        )
                                        .truncate(),
                                    );
                                    if let Some(ref quality) = state.audio_quality {
                                        egui::Frame::new()
                                            .fill(palette.bg_elevated)
                                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                            .corner_radius(CornerRadius::same(4))
                                            .inner_margin(egui::Margin::symmetric(5, 1))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(quality)
                                                        .color(palette.text_secondary)
                                                        .size((author_size - 2.5).max(9.5)),
                                                );
                                            });
                                    }
                                });
                            } else {
                                ui.label(
                                    RichText::new("Selecciona una canción para reproducir")
                                        .color(palette.text_secondary)
                                        .size(title_size),
                                );
                            }
                        },
                    );

                    if let Some(ref video) = state.video_details {
                        ui.add_space(12.0);
                        let liked = video.like_status == LikeStatus::Like;
                        let disliked = video.like_status == LikeStatus::Dislike;
                        if icons::icon_button(
                            ui,
                            action_btn_size,
                            if liked {
                                Color32::WHITE
                            } else {
                                palette.text_secondary
                            },
                            Color32::WHITE,
                            if liked { "Quitar Me gusta" } else { "Me gusta" },
                            if liked {
                                icons::draw_thumbs_up_filled
                            } else {
                                icons::draw_thumbs_up
                            },
                        )
                        .clicked()
                        {
                            let _ = cmd_tx.send(PlayerCommand::ToggleLike);
                        }
                        ui.add_space(4.0);
                        if icons::icon_button(
                            ui,
                            action_btn_size,
                            if disliked {
                                Color32::WHITE
                            } else {
                                palette.text_secondary
                            },
                            Color32::WHITE,
                            if disliked {
                                "Quitar No me gusta"
                            } else {
                                "No me gusta"
                            },
                            if disliked {
                                icons::draw_thumbs_down_filled
                            } else {
                                icons::draw_thumbs_down
                            },
                        )
                        .clicked()
                        {
                            let _ = cmd_tx.send(PlayerCommand::ToggleDislike);
                        }
                    }
                },
            );
        });
}
