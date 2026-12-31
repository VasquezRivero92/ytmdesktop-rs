use super::{
    icons,
    sidebar::NavPage,
    theme::{self, mix_color, ThemePalette},
    views,
};
use crate::image_cache::ImageCache;
use egui::{
    pos2, vec2, Align2, Color32 as C, FontId, Rect, RichText, ScrollArea, Sense, Stroke, Ui, Vec2,
};
use tokio::sync::mpsc::UnboundedSender;
use ytmd_core::{
    PlayerCommand as Cmd, PlayerQueueItem, PlayerState, ShelfItem, ShelfSection, VideoState,
};

pub(super) fn text(ui: &Ui, rect: Rect, s: &str, size: f32, col: C) {
    let mut job =
        egui::text::LayoutJob::simple_singleline(s.to_owned(), FontId::proportional(size), col);
    job.wrap.max_width = rect.width().max(2.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        rect.left_center() - vec2(0., galley.size().y * 0.5),
        galley,
        col,
    );
}
fn seed(s: &str) -> usize {
    s.bytes()
        .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize))
}

// Original abstract sleeves for entries without artwork.
pub(super) fn sleeve(ui: &Ui, rect: Rect, title: &str) {
    let id = seed(title);
    let (base, light) = match id % 6 {
        0 => ([32, 35, 88], [140, 202, 255]),
        1 => ([53, 20, 54], [255, 118, 95]),
        2 => ([36, 30, 62], [210, 157, 255]),
        3 => ([5, 52, 61], [114, 233, 184]),
        4 => ([76, 32, 21], [255, 194, 105]),
        _ => ([22, 28, 56], [247, 103, 162]),
    };
    let [r, g, b] = base;
    let dark = C::from_rgb(r, g, b);
    let [r, g, b] = light;
    let light = C::from_rgb(r, g, b);
    let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    let w = rect.width();
    p.rect_filled(rect, 12., dark);
    let center = rect.min + vec2(w * (0.32 + 0.09 * (id % 5) as f32), w * 0.39);
    for i in 0..22 {
        let k = i as f32 / 22.;
        p.circle_filled(
            center,
            w * (0.29 - 0.012 * k * 20.),
            mix_color(light, dark, 0.56 * (1. - k)),
        );
    }
    let phase = (id % 17) as f32;
    for j in 0..24 {
        let f = j as f32 / 24.;
        let points = (0..=48)
            .map(|x| {
                let t = x as f32 / 48.;
                let h = 0.48
                    + f * 0.34
                    + 0.07 * (t * 6. + phase + f * 2.).sin()
                    + 0.034 * (t * 12. - phase - f * 4.).cos();
                rect.min + vec2(t * w, h * w)
            })
            .collect();
        p.add(egui::Shape::line(
            points,
            Stroke::new(
                (w * 0.013).max(0.7),
                mix_color(dark, light, 0.18 + f * 0.67),
            ),
        ));
    }
}
pub(super) fn cover(
    ui: &Ui,
    images: &mut ImageCache,
    url: &str,
    title: &str,
    rect: Rect,
    big: bool,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let tex = if big {
        images.artwork(url)
    } else {
        images.get_or_request(url)
    };
    if let Some(t) = tex {
        let [w, h] = t.size();
        let ratio = w.max(1) as f32 / h.max(1) as f32;
        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2((1. / ratio).min(1.), ratio.min(1.)));
        egui::Image::new(t)
            .uv(uv)
            .corner_radius(12.)
            .paint_at(ui, rect);
    } else {
        sleeve(ui, rect, title);
    }
}
fn active(item: &ShelfItem, state: &PlayerState) -> bool {
    item.video_id
        .as_ref()
        .is_some_and(|id| state.video_details.as_ref().is_some_and(|v| v.id == *id))
}
fn open(
    item: &ShelfItem,
    state: &PlayerState,
    tx: &UnboundedSender<Cmd>,
    nav: &mut NavPage,
    browse: &mut Option<String>,
) {
    if active(item, state) {
        let _ = tx.send(Cmd::PlayPause);
    } else if let Some(id) = &item.video_id {
        let _ = tx.send(Cmd::PlayVideo {
            video_id: id.clone(),
            playlist_id: item.playlist_id.clone(),
        });
    } else if let Some(id) = item
        .browse_id
        .clone()
        .or_else(|| item.playlist_id.as_ref().map(|id| format!("VL{id}")))
    {
        *nav = NavPage::Browse(id.clone());
        *browse = Some(id);
    }
}
fn uri(item: &ShelfItem) -> &str {
    item.thumbnails
        .iter()
        .max_by_key(|t| t.width)
        .map_or("", |t| &t.url)
}
fn disc(ui: &Ui, center: egui::Pos2, r: f32, tint: C) {
    let p = ui.painter();
    p.circle_filled(center, r, C::from_rgb(12, 12, 18));
    for j in 0..23 {
        let x = j as f32 / 23.;
        p.circle_stroke(
            center,
            r * (0.34 + x * 0.65),
            Stroke::new(
                0.9_f32,
                mix_color(C::from_gray(26), tint, 0.06 + 0.08 * (x * 10.).cos()),
            ),
        );
    }
    p.circle_filled(center, r * 0.32, tint);
    p.circle_filled(center, r * 0.05, C::from_gray(18));
}
#[allow(clippy::too_many_arguments)]
fn featured(
    ui: &mut Ui,
    items: &[&ShelfItem],
    home: bool,
    state: &PlayerState,
    p: &ThemePalette,
    images: &mut ImageCache,
    tx: &UnboundedSender<Cmd>,
    nav: &mut NavPage,
    browse: &mut Option<String>,
) {
    if items.is_empty() {
        return;
    }
    let options = theme::display(ui.ctx());
    let key = ui.make_persistent_id(("featured", home));
    let mut index = ui.data(|d| d.get_temp::<usize>(key)).unwrap_or(0) % items.len();
    let item = items[index];
    let w = ui.available_width();
    let landscape = w >= 465.;
    let h = if landscape {
        (w * 0.23).clamp(182., 258.)
    } else {
        168.
    };
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let url = uri(item);
    let tint = images.dominant_color(url).unwrap_or(p.accent);
    let motion = if options.still {
        1.
    } else {
        let now = ui.input(|i| i.time);
        let tracker = key.with("transition");
        let stamp = ui.data_mut(|d| {
            let (prev, stamp) = d
                .get_temp::<(usize, f64)>(tracker)
                .unwrap_or((index, now - 1.));
            let stamp = if index != prev { now } else { stamp };
            d.insert_temp(tracker, (index, stamp));
            stamp
        });
        let k = (((now - stamp) / 0.26) as f32).clamp(0., 1.);
        if k < 1. {
            ui.ctx().request_repaint();
        }
        1. - (1. - k).powi(3)
    };
    let bg = mix_color(C::from_rgb(19, 18, 29), tint, 0.24);
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    painter.rect_filled(rect, 18., bg);
    let t = if options.still {
        0.
    } else {
        ui.input(|i| i.time) as f32
    };
    let playing = active(item, state) && state.track_state == VideoState::Playing;
    let phase = if playing && !options.still {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(40));
        t * 0.64
    } else {
        0.
    };
    for i in 0..34 {
        let f = i as f32 / 34.;
        let points = (0..=55)
            .map(|j| {
                let u = j as f32 / 55.;
                let x = 0.32 + u * 0.68;
                let y = 0.5 + 0.24 * (u * 6.2 + f * 2.8 + phase).sin() + 0.39 * (f - 0.5);
                rect.min + vec2(x * w, y * h)
            })
            .collect();
        painter.add(egui::Shape::line(
            points,
            Stroke::new(1_f32, mix_color(bg, tint, 0.055 + 0.20 * f)),
        ));
    }
    let margin = if landscape {
        (w * 0.04).clamp(22., 48.)
    } else {
        16.
    };
    let offset = rect.left() + margin;
    let mut available = w - 2. * margin;
    if landscape {
        let side = h * 0.79;
        let art = Rect::from_center_size(
            pos2(
                rect.right() - margin - side * 0.77 + (1. - motion) * 16.,
                rect.center().y,
            ),
            Vec2::splat(side),
        );
        disc(
            ui,
            art.center() + vec2(side * 0.28 * motion, 0.),
            side * 0.49,
            tint,
        );
        painter.rect_filled(
            art.translate(vec2(0., 5.)).expand(2.),
            14.,
            C::from_black_alpha(58),
        );
        cover(ui, images, url, &item.title, art, true);
        available = art.left() - offset - 18.;
    }
    let line = |y: f32| Rect::from_min_size(pos2(offset, rect.top() + h * y), vec2(available, 1.));
    let label = match (home, options.english) {
        (true, true) => "PICKED FOR YOU",
        (false, true) => "DISCOVER",
        (true, false) => "PARA TI",
        (false, false) => "DESCUBRE",
    };
    let badge = if active(item, state) {
        if options.english {
            "NOW PLAYING"
        } else {
            "EN REPRODUCCIÓN"
        }
    } else {
        label
    };
    text(ui, line(0.16), badge, 11.5, mix_color(tint, C::WHITE, 0.65));
    text(
        ui,
        line(0.37),
        &item.title,
        (w * 0.048).clamp(23., 44.),
        C::WHITE,
    );
    text(
        ui,
        line(0.54),
        &item.subtitle,
        14.,
        C::from_white_alpha(220),
    );
    let center = pos2(offset, rect.top() + h * 0.79);
    let button = Rect::from_center_size(center + vec2(65., 0.), vec2(130., 38.));
    let r = ui
        .interact(button, key.with("open"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover = theme::hover(ui, &r);
    painter.rect_filled(button.expand(hover * 1.4), 20., C::WHITE);
    let symbol = Rect::from_center_size(center + vec2(22., 0.), Vec2::splat(24.));
    if playing {
        icons::draw_pause(&painter, symbol, bg);
    } else if item.video_id.is_some() {
        icons::draw_play(&painter, symbol, bg);
    } else {
        icons::draw_disc(&painter, symbol, bg);
    }
    let caption = match (playing, item.video_id.is_some(), options.english) {
        (true, _, true) => "Pause",
        (true, _, false) => "Pausar",
        (_, true, true) => "Play",
        (_, true, false) => "Reproducir",
        (_, _, true) => "Open",
        _ => "Abrir",
    };
    painter.text(
        center + vec2(76., 0.),
        Align2::CENTER_CENTER,
        caption,
        FontId::proportional(14.),
        bg,
    );
    if r.on_hover_text(&item.title).clicked() {
        open(item, state, tx, nav, browse);
    }
    if items.len() > 1 {
        for (i, _) in items.iter().enumerate() {
            let c = center + vec2(150. + i as f32 * 17., 0.);
            if c.x + 8. > offset + available {
                break;
            }
            let hit = ui
                .interact(
                    Rect::from_center_size(c, vec2(16., 30.)),
                    key.with(i),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            painter.rect_filled(
                Rect::from_center_size(c, vec2(if i == index { 14. } else { 6. }, 6.)),
                3.,
                C::from_white_alpha(if i == index || hit.hovered() {
                    255
                } else {
                    112
                }),
            );
            if hit.on_hover_text(&items[i].title).clicked() {
                index = i;
                ui.data_mut(|d| d.insert_temp(key, index));
            }
        }
    }
    ui.add_space(18.);
}

#[allow(clippy::too_many_arguments)]
pub fn render_shelves(
    ui: &mut Ui,
    title: &str,
    eyebrow: Option<&str>,
    home: bool,
    shelves: &[ShelfSection],
    recent: &[PlayerQueueItem],
    loading: bool,
    state: &PlayerState,
    p: &ThemePalette,
    images: &mut ImageCache,
    tx: &UnboundedSender<Cmd>,
    nav: &mut NavPage,
    refresh: &mut bool,
    browse: &mut Option<String>,
    mood: &mut Option<String>,
) {
    let opts = theme::display(ui.ctx());
    let library = matches!(nav, NavPage::Library);
    let page = if !opts.english {
        title
    } else if home {
        "Home"
    } else if library {
        "Your library"
    } else {
        "Explore"
    };
    ScrollArea::vertical()
        .id_salt(("shelves", title))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.);
            ui.horizontal(|ui| {
                ui.heading(RichText::new(page).color(p.text_primary).size(26.).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icons::icon_button(
                        ui,
                        30.,
                        p.text_secondary,
                        p.text_primary,
                        if opts.english {
                            "Refresh"
                        } else {
                            "Actualizar"
                        },
                        icons::draw_refresh,
                    )
                    .clicked()
                    {
                        *refresh = true;
                    }
                    if let Some(name) = eyebrow {
                        ui.add(
                            egui::Label::new(RichText::new(name).color(p.text_secondary))
                                .truncate(),
                        );
                    }
                });
            });
            ui.add_space(12.);
            if !library && !opts.hide_featured {
                let picks: Vec<_> = shelves
                    .iter()
                    .flat_map(|s| &s.items)
                    .filter(|i| i.video_id.is_some() || i.browse_id.is_some())
                    .take(5)
                    .collect();
                featured(ui, &picks, home, state, p, images, tx, nav, browse);
            }
            if home {
                if let Some(q) = views::render_mood_chips(ui, p) {
                    *mood = Some(q);
                }
                ui.add_space(16.);
            }
            let w = ui.available_width();
            let count = ((w + 16.) / 175.).round().clamp(1., 8.);
            let size = ((w + 16.) / count - 16.).clamp(126., 220.);
            if shelves.iter().all(|s| s.items.is_empty()) {
                if loading {
                    let a = if opts.still {
                        0.12
                    } else {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(40));
                        0.12 + 0.045 * (ui.input(|i| i.time) as f32 * 4.).sin()
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.;
                        for _ in 0..count as usize {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
                            ui.painter()
                                .rect_filled(r, 12., p.text_secondary.gamma_multiply(a));
                        }
                    });
                } else {
                    ui.label(if opts.english {
                        "No items available. Try refreshing."
                    } else {
                        "No hay elementos disponibles. Prueba a actualizar."
                    });
                }
            }
            let show_recent = |ui: &mut Ui, images: &mut ImageCache| {
                if home && !recent.is_empty() {
                    ui.label(
                        RichText::new(if opts.home_favorites {
                            if opts.english {
                                "Your favorites"
                            } else {
                                "Tus favoritos"
                            }
                        } else if opts.english {
                            "Recently played"
                        } else {
                            "Escuchado recientemente"
                        })
                        .color(p.text_primary)
                        .size(20.)
                        .strong(),
                    );
                    ui.add_space(6.);
                    let w = ui.available_width();
                    let cols = ((w / 230.).floor() as usize).clamp(1, 4);
                    let width = (w - 10. * (cols - 1) as f32) / cols as f32;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.;
                        for item in recent.iter().take(cols) {
                            let (r, hit) = ui.allocate_exact_size(vec2(width, 52.), Sense::click());
                            let t = theme::hover(ui, &hit);
                            ui.painter().rect_filled(
                                r,
                                10.,
                                mix_color(p.bg_surface, p.bg_hover, t),
                            );
                            let art = Rect::from_min_size(r.min + vec2(5., 5.), Vec2::splat(42.));
                            cover(
                                ui,
                                images,
                                item.thumbnails.first().map_or("", |x| x.url.as_str()),
                                &item.title,
                                art,
                                false,
                            );
                            let line = |y| {
                                Rect::from_min_size(r.min + vec2(57., y), vec2(width - 64., 0.))
                            };
                            text(ui, line(18.), &item.title, 13.5, p.text_primary);
                            text(ui, line(35.), &item.author, 12., p.text_secondary);
                            if hit.on_hover_text(&item.title).clicked() {
                                let _ = tx.send(
                                    if state
                                        .video_details
                                        .as_ref()
                                        .is_some_and(|v| v.id == item.video_id)
                                    {
                                        Cmd::PlayPause
                                    } else {
                                        Cmd::PlayVideo {
                                            video_id: item.video_id.clone(),
                                            playlist_id: None,
                                        }
                                    },
                                );
                            }
                        }
                    });
                    ui.add_space(12.);
                }
            };
            if shelves.iter().all(|s| s.items.is_empty()) {
                show_recent(ui, images);
            }
            let mut first = true;
            for (index, section) in shelves
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.items.is_empty())
            {
                ui.horizontal(|ui| {
                    let playable = section.items.iter().any(|item| item.video_id.is_some());
                    let format = if opts.english {
                        "Play all"
                    } else {
                        "Reproducir todo"
                    };
                    let width = if playable {
                        if w > 450. {
                            142.
                        } else {
                            42.
                        }
                    } else {
                        0.
                    };
                    let (heading, _) =
                        ui.allocate_exact_size(vec2((w - width).max(60.), 29.), Sense::hover());
                    text(ui, heading, &section.title, 21., p.text_primary);
                    if playable {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let play = if w > 450. {
                                ui.add(
                                    egui::Button::new(
                                        RichText::new(format).size(12.5).color(p.text_primary),
                                    )
                                    .fill(p.bg_pill)
                                    .corner_radius(15.)
                                    .min_size(vec2(121., 28.)),
                                )
                            } else {
                                icons::icon_button(
                                    ui,
                                    29.,
                                    p.text_primary,
                                    p.accent,
                                    format,
                                    icons::draw_play,
                                )
                            };
                            if play.clicked() {
                                let _ = tx.send(Cmd::PlaySelection(section_queue(section)));
                            }
                        });
                    }
                });
                ui.add_space(8.);
                ScrollArea::horizontal()
                    .id_salt((title, index))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 16.;
                            for item in &section.items {
                                let (rect, hit) =
                                    ui.allocate_exact_size(vec2(size, size + 52.), Sense::click());
                                if !ui.is_rect_visible(rect) {
                                    continue;
                                }
                                let t = theme::hover(ui, &hit);
                                let current = active(item, state);
                                let art = Rect::from_min_size(
                                    rect.min + vec2(0., 3. - t * 3.),
                                    Vec2::splat(size),
                                );
                                cover(ui, images, uri(item), &item.title, art, false);
                                if t > 0. || current {
                                    let c = art.right_bottom() - vec2(26., 26.);
                                    let bg = if current { p.accent } else { C::WHITE };
                                    ui.painter().circle_filled(c, 18. + 2. * t, bg);
                                    let glyph = Rect::from_center_size(c, Vec2::splat(26.));
                                    if current && state.track_state == VideoState::Playing {
                                        icons::draw_pause(ui.painter(), glyph, theme::ink(bg));
                                    } else if item.video_id.is_some() {
                                        icons::draw_play(ui.painter(), glyph, theme::ink(bg));
                                    } else {
                                        icons::draw_disc(ui.painter(), glyph, theme::ink(bg));
                                    }
                                }
                                let line = |y| {
                                    Rect::from_min_size(
                                        rect.min + vec2(0., size + y),
                                        vec2(size, 0.),
                                    )
                                };
                                text(
                                    ui,
                                    line(20.),
                                    &item.title,
                                    14.5,
                                    if current { p.accent } else { p.text_primary },
                                );
                                text(ui, line(39.), &item.subtitle, 12.5, p.text_secondary);
                                if hit
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(&item.title)
                                    .clicked()
                                {
                                    open(item, state, tx, nav, browse);
                                }
                            }
                        });
                    });
                ui.add_space(18.);
                if first {
                    show_recent(ui, images);
                    first = false;
                }
            }
        });
}

pub(super) fn section_queue(section: &ShelfSection) -> Vec<PlayerQueueItem> {
    section
        .items
        .iter()
        .filter_map(|item| {
            Some(PlayerQueueItem {
                video_id: item.video_id.clone()?,
                title: item.title.clone(),
                author: item.subtitle.clone(),
                thumbnails: item.thumbnails.clone(),
                duration: String::new(),
                duration_seconds: 0,
                selected: false,
                album: None,
                album_id: None,
                channel_id: None,
                counterparts: None,
            })
        })
        .collect()
}
