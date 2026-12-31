use crate::image_cache::ImageCache;
use crate::ui::theme::{format_duration, ThemePalette};
use egui::{
    pos2, vec2, Align, Color32, CornerRadius, Image, Layout, Rect, RichText, ScrollArea, Sense,
    Slider, Stroke, Ui, Vec2,
};
use tokio::sync::mpsc;
use ytmd_audio::dsp::VISUALIZER_BANDS;
use ytmd_core::{
    AbRepeat, AppConfig, DownloadedTrack, EqualizerConfig, PlayerCommand, PlayerState,
    SponsorSegment, SyncedLyrics, UiStrings, EQ_BAND_LABELS,
};

/// Immersive Editorial Now Playing view: artwork + live 24-band audio visualizer + synced karaoke lyrics.
#[allow(clippy::too_many_arguments)]
pub fn render_now_playing(
    ui: &mut Ui,
    state: &PlayerState,
    synced_lyrics: Option<&SyncedLyrics>,
    plain_lyrics: Option<&str>,
    spectrum: &[f32; VISUALIZER_BANDS],
    sponsor_segments: &[SponsorSegment],
    ab_repeat: &mut AbRepeat,
    sleep_remaining_secs: Option<u64>,
    downloads: &[DownloadedTrack],
    cfg: &mut AppConfig,
    palette: &ThemePalette,
    strings: &UiStrings,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
) {
    let Some(ref v) = state.video_details else {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new(strings.no_active_playback)
                    .color(palette.text_secondary)
                    .size(18.0),
            );
        });
        return;
    };

    let split = ui.available_width() >= 726.;
    let en = super::theme::display(ui.ctx()).english;
    let has_lyrics = synced_lyrics.is_some_and(|l| !l.lines.is_empty() || l.plain.is_some())
        || plain_lyrics.is_some_and(|s| !s.trim().is_empty());
    let key = ui.make_persistent_id(("listening_tab", &v.id, split));
    let mut tab = ui.data(|d| d.get_temp::<u8>(key)).unwrap_or(if split {
        if has_lyrics {
            1
        } else {
            2
        }
    } else {
        0
    });
    let mut tabs = |ui: &mut Ui| {
        ui.horizontal_wrapped(|ui| {
            for (idx, label) in [
                (0, if en { "Track" } else { "Canción" }),
                (1, strings.lyrics_title),
                (2, if en { "Up next" } else { "A continuación" }),
            ] {
                if idx == 0 && split {
                    continue;
                }
                let selected = tab == idx;
                let button = egui::Button::new(RichText::new(label).size(13.).color(if selected {
                    palette.chip_active_fg
                } else {
                    palette.text_primary
                }))
                .min_size(vec2(78., 30.))
                .corner_radius(15.)
                .fill(if selected {
                    palette.chip_active_bg
                } else {
                    palette.bg_pill
                })
                .stroke(Stroke::NONE);
                if ui.add(button).clicked() {
                    tab = idx;
                    ui.data_mut(|d| d.insert_temp(key, idx));
                }
            }
        });
        ui.add_space(10.);
        tab
    };
    if !split {
        match tabs(ui) {
            1 => {
                return render_karaoke_lyrics_panel(
                    ui,
                    state,
                    synced_lyrics,
                    plain_lyrics,
                    cfg,
                    palette,
                    strings,
                    cmd_tx,
                )
            }
            2 => return upcoming(ui, state, palette, images, cmd_tx, en),
            _ => {}
        }
    }
    let avail = ui.available_size();
    let left_w = if split {
        (avail.x * 0.44).clamp(310.0, 480.0)
    } else {
        avail.x
    };

    ui.horizontal_top(|ui| {
        // LEFT COLUMN: Artwork, Editorial Metadata, Controls & Real-time Visualizer
        ui.allocate_ui_with_layout(
            Vec2::new(left_w, avail.y),
            Layout::top_down(Align::Center),
            |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                ui.add_space(12.0);
                let art_size = (left_w - 48.0)
                    .min(avail.y - 292.)
                    .clamp(92.0, if split { 430. } else { 320. });
                let thumb_url = v.best_thumbnail_url().unwrap_or("");

                // Soft editorial halo frame behind artwork
                let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(art_size), Sense::hover());
                ui.painter().rect_filled(
                    art_rect.expand(4.0),
                    CornerRadius::same(18),
                    palette.accent_soft,
                );
                super::discover::cover(ui, images, thumb_url, &v.title, art_rect, true);
                ui.add_space(18.0);
                ui.label(
                    RichText::new(&v.title)
                        .color(palette.text_primary)
                        .size(22.0)
                        .strong(),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(&v.author)
                        .color(palette.text_secondary)
                        .size(14.5),
                );
                if let Some(ref alb) = v.album {
                    ui.label(
                        RichText::new(alb)
                            .color(palette.text_secondary)
                            .size(12.5)
                            .italics(),
                    );
                }

                ui.add_space(14.0);

                // Action pills: Download / Offline, A-B Repeat, Sleep Timer, SponsorBlock badge
                let is_downloaded = downloads.iter().any(|d| d.video_id == v.id);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().button_padding = vec2(10., 7.);
                    ui.visuals_mut().widgets.inactive.corner_radius = CornerRadius::same(15);
                    let dl_label = if is_downloaded {
                        format!("✓ {}", strings.downloaded_badge)
                    } else {
                        format!("↓ {}", strings.download_btn)
                    };
                    let dl_btn = egui::Button::new(
                        RichText::new(dl_label)
                            .color(if is_downloaded {
                                palette.accent
                            } else {
                                palette.text_primary
                            })
                            .size(12.0),
                    )
                    .fill(if is_downloaded {
                        palette.accent_soft
                    } else {
                        palette.bg_pill
                    })
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(16));
                    if ui.add(dl_btn).clicked() && !is_downloaded {
                        let _ = cmd_tx.send(PlayerCommand::DownloadTrack {
                            video_id: v.id.clone(),
                            title: v.title.clone(),
                            author: v.author.clone(),
                            album: v.album.clone(),
                            duration_seconds: v.duration_seconds,
                            thumbnail_url: v.best_thumbnail_url().map(|s| s.to_string()),
                        });
                    }

                    // A-B Repeat toggle pill
                    let ab_label = match (ab_repeat.a_secs, ab_repeat.b_secs) {
                        (None, _) => format!("{} A", strings.ab_repeat),
                        (Some(a), None) => format!("A {} → B?", format_duration(a as u64)),
                        (Some(a), Some(b)) => format!(
                            "A-B {}–{} ✕",
                            format_duration(a as u64),
                            format_duration(b as u64)
                        ),
                    };
                    let ab_active = ab_repeat.a_secs.is_some();
                    let ab_btn = egui::Button::new(
                        RichText::new(ab_label)
                            .color(if ab_active {
                                palette.accent
                            } else {
                                palette.text_primary
                            })
                            .size(12.0),
                    )
                    .fill(if ab_active {
                        palette.accent_soft
                    } else {
                        palette.bg_pill
                    })
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(16));
                    if ui.add(ab_btn).clicked() {
                        match (ab_repeat.a_secs, ab_repeat.b_secs) {
                            (None, _) => {
                                ab_repeat.a_secs = Some(state.video_progress);
                                ab_repeat.b_secs = None;
                            }
                            (Some(a), None) => {
                                if state.video_progress > a + 1.0 {
                                    ab_repeat.b_secs = Some(state.video_progress);
                                } else {
                                    ab_repeat.a_secs = None;
                                }
                            }
                            (Some(_), Some(_)) => {
                                *ab_repeat = AbRepeat::default();
                            }
                        }
                        let _ = cmd_tx.send(PlayerCommand::SetAbRepeat {
                            a_secs: ab_repeat.a_secs,
                            b_secs: ab_repeat.b_secs,
                        });
                    }

                    // Sleep timer quick menu
                    let sleep_label = match sleep_remaining_secs {
                        Some(rem) => format!("⏱ {}", format_duration(rem)),
                        None => format!("⏱ {}", strings.sleep_timer),
                    };
                    ui.menu_button(
                        RichText::new(sleep_label)
                            .color(if sleep_remaining_secs.is_some() {
                                palette.accent
                            } else {
                                palette.text_primary
                            })
                            .size(12.0),
                        |ui| {
                            for mins in [15_u64, 30, 45, 60] {
                                if ui.button(format!("{mins} min")).clicked() {
                                    let _ = cmd_tx.send(PlayerCommand::SetSleepTimer(Some(mins)));
                                    ui.close_menu();
                                }
                            }
                            if sleep_remaining_secs.is_some() && ui.button("Cancelar").clicked() {
                                let _ = cmd_tx.send(PlayerCommand::SetSleepTimer(None));
                                ui.close_menu();
                            }
                        },
                    );

                    if !sponsor_segments.is_empty() {
                        egui::Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(245, 190, 50, 28))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("SB: {}", sponsor_segments.len()))
                                        .color(Color32::from_rgb(245, 195, 66))
                                        .size(11.5),
                                );
                            });
                    }
                });

                // Real-time 24-band Spectrum Visualizer
                if cfg.appearance.show_visualizer
                    && state.track_state == ytmd_core::VideoState::Playing
                    && avail.y > 385.
                {
                    ui.add_space(18.0);
                    render_spectrum_visualizer(ui, spectrum, palette, left_w - 36.0, 58.0);
                }
            },
        );

        if split {
            ui.add_space(20.0);
            // RIGHT COLUMN: Synced Karaoke Lyrics
            let right_w = ui.available_width();
            ui.allocate_ui_with_layout(
                Vec2::new(right_w, avail.y),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.add_space(10.);
                    if tabs(ui) == 2 {
                        return upcoming(ui, state, palette, images, cmd_tx, en);
                    }
                    render_karaoke_lyrics_panel(
                        ui,
                        state,
                        synced_lyrics,
                        plain_lyrics,
                        cfg,
                        palette,
                        strings,
                        cmd_tx,
                    );
                },
            );
        }
    });
}

fn upcoming(
    ui: &mut Ui,
    state: &PlayerState,
    p: &ThemePalette,
    images: &mut ImageCache,
    tx: &mpsc::UnboundedSender<PlayerCommand>,
    en: bool,
) {
    let Some(queue) = &state.queue else {
        return;
    };
    let start = (queue.selected_item_index + 1).min(queue.items.len());
    let remaining = &queue.items[start..];
    if remaining.is_empty() {
        ui.add_space(24.);
        ui.label(
            RichText::new(if en {
                "No more songs in the queue"
            } else {
                "No hay más canciones en la cola"
            })
            .size(17.)
            .color(p.text_secondary),
        );
        return;
    }
    ScrollArea::vertical().id_salt("next_tracks").show_rows(
        ui,
        60.,
        remaining.len(),
        |ui, rows| {
            for idx in rows {
                let item = &remaining[idx];
                let (rect, hit) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 60.), Sense::click());
                let t = super::theme::hover(ui, &hit);
                if t > 0. {
                    ui.painter()
                        .rect_filled(rect, 12., p.bg_hover.gamma_multiply(t));
                }
                let art = Rect::from_min_size(rect.min + vec2(6., 6.), Vec2::splat(48.));
                super::discover::cover(
                    ui,
                    images,
                    item.thumbnails
                        .first()
                        .map_or("", |thumb| thumb.url.as_str()),
                    &item.title,
                    art,
                    false,
                );
                if t > 0. {
                    ui.painter()
                        .circle_filled(art.center(), 16., Color32::from_black_alpha(170));
                    super::icons::draw_play(ui.painter(), art.shrink(10.), Color32::WHITE);
                }
                let line = |y| {
                    Rect::from_min_size(
                        rect.min + vec2(68., y),
                        vec2((rect.width() - 134.).max(32.), 0.),
                    )
                };
                super::discover::text(ui, line(21.), &item.title, 14., p.text_primary);
                super::discover::text(ui, line(40.), &item.author, 12.5, p.text_secondary);
                ui.painter().text(
                    rect.right_center() - vec2(10., 0.),
                    egui::Align2::RIGHT_CENTER,
                    &item.duration,
                    egui::FontId::proportional(12.),
                    p.text_secondary,
                );
                if hit
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(&item.title)
                    .clicked()
                {
                    let _ = tx.send(PlayerCommand::PlayQueueIndex(start + idx));
                }
            }
        },
    );
}

pub fn render_spectrum_visualizer(
    ui: &mut Ui,
    spectrum: &[f32; VISUALIZER_BANDS],
    palette: &ThemePalette,
    width: f32,
    height: f32,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width.max(120.0), height), Sense::hover());
    let n = spectrum.len() as f32;
    let gap = 4.0_f32;
    let bar_w = ((rect.width() - gap * (n - 1.0)) / n).max(3.0);

    for (i, &val) in spectrum.iter().enumerate() {
        let clamped = val.clamp(0.04, 1.0);
        let h = (clamped * rect.height()).max(4.0);
        let x = rect.left() + i as f32 * (bar_w + gap);
        let y = rect.bottom() - h;
        let bar_rect = Rect::from_min_size(pos2(x, y), vec2(bar_w, h));
        let alpha = (95.0 + clamped * 160.0) as u8;
        let col = Color32::from_rgba_unmultiplied(
            palette.accent.r(),
            palette.accent.g(),
            palette.accent.b(),
            alpha,
        );
        ui.painter()
            .rect_filled(bar_rect, CornerRadius::same((bar_w * 0.45) as u8), col);
    }
}

#[derive(Clone, Copy)]
struct LyricsSmoothClock {
    video_id_hash: u64,
    anchor_progress: f64,
    anchor_ui_time: f64,
}

fn hash_str_simple(s: &str) -> u64 {
    let mut h: u64 = 14695981039346656037;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}

/// Renders a single karaoke lyric line with smooth left-to-right progressive color fill
/// across all wrapped rows (true karaoke sweep effect).
#[allow(clippy::too_many_arguments)]
fn draw_karaoke_line(
    ui: &mut Ui,
    text: &str,
    font_size: f32,
    fill_fraction: f32,
    is_active: bool,
    base_color: Color32,
    lit_color: Color32,
    palette: &ThemePalette,
) -> egui::Response {
    let avail_w = ui.available_width().max(120.0);
    let pad_x = 14.0;
    let pad_y = if is_active { 10.0 } else { 6.0 };
    let wrap_w = (avail_w - pad_x * 2.0).max(80.0);
    let font_id = egui::FontId::proportional(font_size);

    let galley_base = ui.fonts(|f| f.layout(text.to_string(), font_id.clone(), base_color, wrap_w));
    let text_size = galley_base.size();
    let box_h = text_size.y + pad_y * 2.0 + if is_active { 5.0 } else { 0.0 };

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail_w, box_h), Sense::click());

    if is_active {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), palette.accent_soft);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), palette.bg_hover);
    }

    let text_pos = pos2(rect.left() + pad_x, rect.top() + pad_y);

    if !is_active || fill_fraction <= 0.001 {
        ui.painter().galley(text_pos, galley_base, base_color);
        return resp;
    }

    let galley_lit = ui.fonts(|f| f.layout(text.to_string(), font_id, lit_color, wrap_w));

    if fill_fraction >= 0.999 {
        ui.painter().galley(text_pos, galley_lit, lit_color);
    } else {
        let row_rects: Vec<Rect> = galley_base.rows.iter().map(|r| r.rect).collect();
        let total_w: f32 = row_rects.iter().map(|r| r.width()).sum();
        ui.painter().galley(text_pos, galley_base, base_color);

        let mut budget = total_w * fill_fraction.clamp(0.0, 1.0);
        for row_r in row_rects {
            if budget <= 0.0 {
                break;
            }
            let rw = row_r.width();
            let fill_w = budget.min(rw);
            let clip = Rect::from_min_max(
                pos2(
                    text_pos.x + row_r.min.x - 1.0,
                    text_pos.y + row_r.min.y - 2.0,
                ),
                pos2(
                    text_pos.x + row_r.min.x + fill_w + 0.5,
                    text_pos.y + row_r.max.y + 2.0,
                ),
            );
            ui.painter()
                .with_clip_rect(clip)
                .galley(text_pos, galley_lit.clone(), lit_color);
            budget -= rw;
        }
    }

    // Subtle karaoke sweep bar beneath the active line
    let bar_w = (rect.width() - pad_x * 2.0).max(1.0);
    let bar_y = rect.bottom() - 4.0;
    ui.painter().rect_filled(
        Rect::from_min_size(pos2(rect.left() + pad_x, bar_y), vec2(bar_w, 2.5)),
        CornerRadius::same(2),
        Color32::from_rgba_unmultiplied(
            palette.accent.r(),
            palette.accent.g(),
            palette.accent.b(),
            55,
        ),
    );
    ui.painter().rect_filled(
        Rect::from_min_size(
            pos2(rect.left() + pad_x, bar_y),
            vec2(bar_w * fill_fraction.clamp(0.0, 1.0), 2.5),
        ),
        CornerRadius::same(2),
        palette.accent,
    );

    resp
}

#[allow(clippy::too_many_arguments)]
pub fn render_karaoke_lyrics_panel(
    ui: &mut Ui,
    state: &PlayerState,
    synced_lyrics: Option<&SyncedLyrics>,
    plain_lyrics: Option<&str>,
    cfg: &mut AppConfig,
    palette: &ThemePalette,
    strings: &UiStrings,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
) {
    let video_id = state
        .video_details
        .as_ref()
        .map(|v| v.id.as_str())
        .unwrap_or("");
    let total_duration = state
        .video_details
        .as_ref()
        .map(|v| v.duration_seconds as f64)
        .unwrap_or(0.0);
    let current_offset = cfg
        .lyrics
        .per_song_offsets_ms
        .get(video_id)
        .copied()
        .unwrap_or(0);

    // Smooth 60 FPS progress interpolation between 250ms store ticks
    let now_ui = ui.input(|i| i.time);
    let vid_hash = hash_str_simple(video_id);
    let clock_id = ui.make_persistent_id("karaoke_smooth_clock");
    let mut clock = ui
        .data_mut(|d| d.get_temp::<LyricsSmoothClock>(clock_id))
        .unwrap_or(LyricsSmoothClock {
            video_id_hash: vid_hash,
            anchor_progress: state.video_progress,
            anchor_ui_time: now_ui,
        });
    if clock.video_id_hash != vid_hash
        || (state.video_progress - clock.anchor_progress).abs() > 0.001
    {
        clock = LyricsSmoothClock {
            video_id_hash: vid_hash,
            anchor_progress: state.video_progress,
            anchor_ui_time: now_ui,
        };
    }
    ui.data_mut(|d| d.insert_temp(clock_id, clock));

    let smooth_progress = if state.track_state == ytmd_core::VideoState::Playing {
        let elapsed = (now_ui - clock.anchor_ui_time).clamp(0.0, 0.45);
        clock.anchor_progress + elapsed * (cfg.playback.speed as f64).max(0.25)
    } else {
        state.video_progress
    };

    let has_synced = synced_lyrics.is_some_and(|sl| sl.synced && !sl.lines.is_empty());

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(strings.lyrics_title)
                .color(palette.text_primary)
                .size(20.0)
                .strong(),
        );
        if let Some(sl) = synced_lyrics {
            let badge = if sl.synced {
                format!("Karaoke sincronizado · {}", sl.source)
            } else {
                format!("Letra plana · {}", sl.source)
            };
            egui::Frame::new()
                .fill(palette.accent_soft)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(badge)
                            .color(palette.accent)
                            .size(11.0)
                            .strong(),
                    );
                });

            if sl.synced && !video_id.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("+200ms").clicked() {
                        let next = current_offset + 200;
                        cfg.lyrics
                            .per_song_offsets_ms
                            .insert(video_id.to_string(), next);
                        let _ = cmd_tx.send(PlayerCommand::SetLyricsOffset {
                            video_id: video_id.to_string(),
                            offset_ms: next,
                        });
                    }
                    if ui.small_button("-200ms").clicked() {
                        let next = current_offset - 200;
                        cfg.lyrics
                            .per_song_offsets_ms
                            .insert(video_id.to_string(), next);
                        let _ = cmd_tx.send(PlayerCommand::SetLyricsOffset {
                            video_id: video_id.to_string(),
                            offset_ms: next,
                        });
                    }
                    ui.label(
                        RichText::new(format!("Offset: {current_offset:+}ms"))
                            .color(palette.text_secondary)
                            .size(11.5),
                    );
                });
            }
        }
    });
    ui.add_space(10.0);

    let last_line_id = ui.make_persistent_id("karaoke_last_active_line");
    let prev_active_idx: Option<usize> = ui.data_mut(|d| d.get_temp(last_line_id));

    ScrollArea::vertical()
        .id_salt("karaoke_lyrics_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if has_synced {
                let sl = synced_lyrics.unwrap();
                let active_idx = sl.active_line_index(smooth_progress, current_offset);
                let line_changed = active_idx != prev_active_idx;
                ui.data_mut(|d| d.insert_temp(last_line_id, active_idx));

                let effective_time = smooth_progress + (current_offset as f64 / 1000.0);
                let unsung_active_col = Color32::from_rgba_unmultiplied(
                    palette.text_primary.r(),
                    palette.text_primary.g(),
                    palette.text_primary.b(),
                    105,
                );
                let past_col = Color32::from_rgba_unmultiplied(
                    palette.text_secondary.r(),
                    palette.text_secondary.g(),
                    palette.text_secondary.b(),
                    145,
                );

                for (idx, line) in sl.lines.iter().enumerate() {
                    let is_active = active_idx == Some(idx);
                    let is_past = active_idx.map(|a| idx < a).unwrap_or(false);
                    let display = if line.text.trim().is_empty() {
                        "♪  ♪  ♪"
                    } else {
                        line.text.as_str()
                    };

                    let fill_frac = if is_active {
                        let start = line.time_secs;
                        let end = sl
                            .lines
                            .get(idx + 1)
                            .map(|n| n.time_secs)
                            .filter(|&e| e > start + 0.2)
                            .unwrap_or_else(|| total_duration.max(start + 4.0));
                        // Cap long instrumental gaps so the phrase sweeps at real vocal cadence
                        let natural_vocal_cap =
                            (display.chars().count() as f64 * 0.11).clamp(2.2, 7.5);
                        let dur = (end - start).min(natural_vocal_cap).max(0.45);
                        ((effective_time - start) / dur).clamp(0.0, 1.0) as f32
                    } else if is_past {
                        1.0
                    } else {
                        0.0
                    };

                    let (size, base_col) = if is_active {
                        (24.0, unsung_active_col)
                    } else if is_past {
                        (16.5, past_col)
                    } else {
                        (17.0, palette.text_secondary)
                    };

                    let resp = draw_karaoke_line(
                        ui,
                        display,
                        size,
                        fill_frac,
                        is_active,
                        base_col,
                        palette.accent,
                        palette,
                    );
                    if is_active && line_changed {
                        resp.scroll_to_me(Some(Align::Center));
                    }
                    if resp.clicked() {
                        let _ = cmd_tx.send(PlayerCommand::SeekTo(line.time_secs));
                    }
                    ui.add_space(4.0);
                }
                return;
            }

            // If only plain (unsynced) lyrics exist, render them cleanly without fake out-of-sync sweeping
            let fallback_plain = synced_lyrics
                .and_then(|sl| sl.plain.as_deref())
                .or(plain_lyrics);
            if let Some(plain) = fallback_plain {
                ui.label(
                    RichText::new("Esta canción no tiene timestamps sincronizados en LRCLib; mostrando letra completa.")
                        .color(palette.text_tertiary)
                        .size(11.5),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(plain)
                        .color(palette.text_primary)
                        .size(16.0),
                );
            } else {
                ui.label(
                    RichText::new(strings.lyrics_empty)
                        .color(palette.text_secondary)
                        .size(14.5),
                );
            }
        });
}

/// Interactive 10-band Equalizer & Audio DSP Studio view.
pub fn render_equalizer_view(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    output_devices: &[String],
    palette: &ThemePalette,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
) {
    ScrollArea::vertical().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Ecualizador y DSP de Estudio")
                    .color(palette.text_primary)
                    .size(24.0)
                    .strong(),
            );
            ui.add_space(14.0);
            if ui
                .checkbox(
                    &mut cfg.equalizer.enabled,
                    "Activar ecualizador de 10 bandas",
                )
                .changed()
            {
                let _ = cmd_tx.send(PlayerCommand::SetEqualizer {
                    enabled: cfg.equalizer.enabled,
                    bands_db: cfg.equalizer.bands_db,
                });
            }
        });

        ui.add_space(12.0);

        // Presets strip
        ui.horizontal_wrapped(|ui| {
            for (name, bands) in EqualizerConfig::presets() {
                let selected = cfg.equalizer.preset_name == *name;
                let btn = egui::Button::new(
                    RichText::new(*name)
                        .color(if selected {
                            Color32::WHITE
                        } else {
                            palette.text_primary
                        })
                        .size(12.5),
                )
                .fill(if selected {
                    palette.accent
                } else {
                    palette.bg_pill
                })
                .corner_radius(CornerRadius::same(14));
                if ui.add(btn).clicked() {
                    cfg.equalizer.preset_name = (*name).to_string();
                    cfg.equalizer.bands_db = *bands;
                    cfg.equalizer.enabled = *name != "Flat";
                    let _ = cmd_tx.send(PlayerCommand::SetEqualizer {
                        enabled: cfg.equalizer.enabled,
                        bands_db: cfg.equalizer.bands_db,
                    });
                }
            }
        });

        ui.add_space(16.0);

        // Curve preview
        egui::Frame::new()
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(16.0)
            .show(ui, |ui| {
                let curve_w = ui.available_width().min(720.0);
                let (curve_rect, _) =
                    ui.allocate_exact_size(Vec2::new(curve_w, 84.0), Sense::hover());
                let mid_y = curve_rect.center().y;
                ui.painter().line_segment(
                    [
                        pos2(curve_rect.left(), mid_y),
                        pos2(curve_rect.right(), mid_y),
                    ],
                    Stroke::new(1.0_f32, palette.border_subtle),
                );
                let mut pts = Vec::with_capacity(10);
                for (i, &db) in cfg.equalizer.bands_db.iter().enumerate() {
                    let x = curve_rect.left() + (i as f32 / 9.0) * curve_rect.width();
                    let y = mid_y - (db / 12.0) * (curve_rect.height() * 0.44);
                    pts.push(pos2(x, y));
                }
                ui.painter().add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(
                        2.5_f32,
                        if cfg.equalizer.enabled {
                            palette.accent
                        } else {
                            palette.text_secondary
                        },
                    ),
                ));
                for pt in pts {
                    ui.painter().circle_filled(pt, 4.0, palette.accent);
                }

                ui.add_space(12.0);

                // 10 vertical sliders
                let mut eq_changed = false;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    #[allow(clippy::needless_range_loop)]
                    for i in 0..10 {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(format!("{:+.1}", cfg.equalizer.bands_db[i]))
                                    .color(palette.text_secondary)
                                    .size(11.0),
                            );
                            if ui
                                .add(
                                    Slider::new(&mut cfg.equalizer.bands_db[i], -12.0..=12.0)
                                        .vertical()
                                        .show_value(false),
                                )
                                .changed()
                            {
                                cfg.equalizer.preset_name = "Custom".to_string();
                                cfg.equalizer.enabled = true;
                                eq_changed = true;
                            }
                            ui.label(
                                RichText::new(EQ_BAND_LABELS[i])
                                    .color(palette.text_primary)
                                    .size(11.5),
                            );
                        });
                    }
                });

                if eq_changed {
                    let _ = cmd_tx.send(PlayerCommand::SetEqualizer {
                        enabled: cfg.equalizer.enabled,
                        bands_db: cfg.equalizer.bands_db,
                    });
                }
            });

        ui.add_space(16.0);

        // Speed, Normalization & Output device card
        egui::Frame::new()
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(16.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Dinámica y Salida de Audio")
                        .color(palette.text_primary)
                        .size(16.0)
                        .strong(),
                );
                ui.add_space(10.0);

                if ui
                    .checkbox(
                        &mut cfg.playback.normalize_volume,
                        "Normalización de volumen (nivelador RMS inteligente)",
                    )
                    .changed()
                {
                    let _ = cmd_tx.send(PlayerCommand::SetNormalizeVolume(
                        cfg.playback.normalize_volume,
                    ));
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Velocidad: {:.2}x", cfg.playback.speed))
                            .color(palette.text_primary),
                    );
                    if ui
                        .add(Slider::new(&mut cfg.playback.speed, 0.5..=2.0).step_by(0.05))
                        .changed()
                    {
                        let _ = cmd_tx.send(PlayerCommand::SetPlaybackSpeed(cfg.playback.speed));
                    }
                    for preset_spd in [0.75_f32, 1.0, 1.25, 1.5] {
                        if ui.small_button(format!("{preset_spd}x")).clicked() {
                            cfg.playback.speed = preset_spd;
                            let _ = cmd_tx.send(PlayerCommand::SetPlaybackSpeed(preset_spd));
                        }
                    }
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Dispositivo de salida:").color(palette.text_primary));
                    let selected_label = cfg
                        .playback
                        .output_device
                        .as_deref()
                        .unwrap_or("Predeterminado del sistema");
                    egui::ComboBox::from_id_salt("eq_output_device_combo")
                        .selected_text(selected_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(
                                    cfg.playback.output_device.is_none(),
                                    "Predeterminado del sistema",
                                )
                                .clicked()
                            {
                                cfg.switch_device(None);
                                let _ = cmd_tx.send(PlayerCommand::SetOutputDevice(None));
                            }
                            for dev in output_devices {
                                let is_sel =
                                    cfg.playback.output_device.as_deref() == Some(dev.as_str());
                                if ui.selectable_label(is_sel, dev).clicked() {
                                    cfg.switch_device(Some(dev.clone()));
                                    let _ = cmd_tx
                                        .send(PlayerCommand::SetOutputDevice(Some(dev.clone())));
                                }
                            }
                        });
                });
            });
    });
}

/// Offline Downloads library view.
pub fn render_downloads_view(
    ui: &mut Ui,
    downloads: &[DownloadedTrack],
    downloads_dir: &std::path::Path,
    palette: &ThemePalette,
    strings: &UiStrings,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(strings.downloads_title)
                .color(palette.text_primary)
                .size(24.0)
                .strong(),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("Carpeta: {}", downloads_dir.display()))
                    .color(palette.text_secondary)
                    .size(11.5),
            );
        });
    });
    ui.add_space(12.0);

    if downloads.is_empty() {
        ui.label(
            RichText::new(strings.downloads_empty)
                .color(palette.text_secondary)
                .size(14.5),
        );
        return;
    }

    ScrollArea::vertical().show(ui, |ui| {
        for (idx, track) in downloads.iter().enumerate() {
            egui::Frame::new()
                .fill(palette.bg_surface)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let url = track.thumbnail_url.as_deref().unwrap_or("");
                        if let Some(tex) = images.get_or_request(url) {
                            ui.add(
                                Image::new(tex)
                                    .fit_to_exact_size(Vec2::splat(44.0))
                                    .corner_radius(CornerRadius::same(6)),
                            );
                        }
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(&track.title)
                                    .color(palette.text_primary)
                                    .size(14.0)
                                    .strong(),
                            );
                            let mb = track.file_size_bytes as f64 / (1024.0 * 1024.0);
                            ui.label(
                                RichText::new(format!(
                                    "{} · {} · {:.1} MB",
                                    track.author,
                                    format_duration(track.duration_seconds),
                                    mb
                                ))
                                .color(palette.text_secondary)
                                .size(12.0),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("🗑").on_hover_text("Eliminar").clicked() {
                                let _ = cmd_tx
                                    .send(PlayerCommand::DeleteDownload(track.video_id.clone()));
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("▶ Reproducir")
                                            .color(Color32::WHITE)
                                            .size(12.0),
                                    )
                                    .fill(palette.accent)
                                    .corner_radius(CornerRadius::same(14)),
                                )
                                .clicked()
                            {
                                let items: Vec<ytmd_core::PlayerQueueItem> = downloads
                                    .iter()
                                    .enumerate()
                                    .map(|(i, d)| ytmd_core::PlayerQueueItem {
                                        thumbnails: d
                                            .thumbnail_url
                                            .clone()
                                            .map(|url| {
                                                vec![ytmd_core::Thumbnail {
                                                    url,
                                                    width: 544,
                                                    height: 544,
                                                }]
                                            })
                                            .unwrap_or_default(),
                                        title: d.title.clone(),
                                        author: d.author.clone(),
                                        duration: format_duration(d.duration_seconds),
                                        duration_seconds: d.duration_seconds,
                                        selected: i == idx,
                                        video_id: d.video_id.clone(),
                                        album: d.album.clone(),
                                        album_id: None,
                                        channel_id: None,
                                        counterparts: None,
                                    })
                                    .collect();
                                let _ = cmd_tx.send(PlayerCommand::PlayTrackList {
                                    items,
                                    start_index: idx,
                                    playlist_id: None,
                                });
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }
    });
}
