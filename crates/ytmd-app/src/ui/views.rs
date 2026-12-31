use crate::image_cache::ImageCache;
use crate::ui::icons;
use crate::ui::sidebar::NavPage;
use crate::ui::theme::{format_duration, ThemePalette};
use egui::{Color32, CornerRadius, Image, Rect, RichText, ScrollArea, Sense, Stroke, Ui, Vec2};
use tokio::sync::mpsc;
use ytmd_core::{
    AlbumOrPlaylistDetail, LibraryData, PlayerCommand, PlayerQueueItem, PlayerState, SearchFilter,
    SearchResultItem, ShelfSection, VideoState,
};

const MOOD_CHIPS: [&str; 12] = [
    "Todo",
    "Relajación",
    "Entrenamiento",
    "Actívate",
    "Concentración",
    "Fiesta",
    "Viaje diario",
    "Podcasts",
    "Romance",
    "Triste",
    "Para sentirte bien",
    "Sueño",
];

pub(super) fn stream_chip(
    ui: &mut Ui,
    label: &str,
    active: bool,
    palette: &ThemePalette,
) -> egui::Response {
    let fill = if active {
        palette.chip_active_bg
    } else {
        palette.bg_pill
    };
    let fg = if active {
        palette.chip_active_fg
    } else {
        palette.text_primary
    };
    let btn = egui::Button::new(RichText::new(label).color(fg).size(13.0).strong())
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(16))
        .min_size(Vec2::new(0.0, 32.0));
    ui.add(btn)
}

pub fn render_mood_chips(ui: &mut Ui, palette: &ThemePalette) -> Option<String> {
    let mut clicked_mood = None;
    ScrollArea::horizontal()
        .id_salt("home_mood_chips")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (idx, chip) in MOOD_CHIPS.iter().enumerate() {
                    let is_all = idx == 0;
                    if stream_chip(ui, chip, is_all, palette).clicked() && !is_all {
                        clicked_mood = Some((*chip).to_string());
                    }
                }
            });
        });
    clicked_mood
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibraryTab {
    #[default]
    Playlists,
    LikedSongs,
    History,
}

pub struct ViewsState {
    pub home_shelves: Vec<ShelfSection>,
    pub home_loaded: bool,
    pub home_loading: bool,

    pub explore_shelves: Vec<ShelfSection>,
    pub explore_loaded: bool,
    pub explore_loading: bool,

    pub library_data: LibraryData,
    pub library_tab: LibraryTab,
    pub library_loaded: bool,
    pub library_loading: bool,

    pub search_query: String,
    pub search_filter: SearchFilter,
    pub search_results: Vec<SearchResultItem>,
    pub search_loading: bool,

    pub browse_detail: Option<AlbumOrPlaylistDetail>,
    pub browse_loading: bool,

    pub lyrics: Option<String>,
    pub status_error: Option<String>,
}

impl Default for ViewsState {
    fn default() -> Self {
        Self {
            home_shelves: Vec::new(),
            home_loaded: false,
            home_loading: false,
            explore_shelves: Vec::new(),
            explore_loaded: false,
            explore_loading: false,
            library_data: LibraryData::default(),
            library_tab: LibraryTab::Playlists,
            library_loaded: false,
            library_loading: false,
            search_query: String::new(),
            search_filter: SearchFilter::All,
            search_results: Vec::new(),
            search_loading: false,
            browse_detail: None,
            browse_loading: false,
            lyrics: None,
            status_error: None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_thumb_with_play_overlay(
    ui: &mut Ui,
    images: &mut ImageCache,
    thumb_url: &str,
    size: f32,
    radius: u8,
    is_current: bool,
    state: &PlayerState,
    palette: &ThemePalette,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let tex_opt = if ui.is_rect_visible(rect) {
        images.get_or_request(thumb_url).cloned()
    } else {
        None
    };
    if let Some(ref tex) = tex_opt {
        ui.put(
            rect,
            Image::new(tex)
                .fit_to_exact_size(Vec2::splat(size))
                .corner_radius(CornerRadius::same(radius)),
        );
    } else {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius), palette.bg_elevated);
    }

    if resp.hovered() || is_current {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(radius),
            Color32::from_rgba_unmultiplied(0, 0, 0, if is_current { 135 } else { 105 }),
        );
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(size * 0.62));
        if is_current && state.track_state == VideoState::Playing {
            icons::draw_pause(ui.painter(), icon_rect, Color32::WHITE);
        } else {
            icons::draw_play(ui.painter(), icon_rect, Color32::WHITE);
        }
    }
    resp
}

fn render_play_or_pause_button(
    ui: &mut Ui,
    video_id: &str,
    playlist_id: Option<String>,
    state: &PlayerState,
    palette: &ThemePalette,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
) {
    let is_current = state
        .video_details
        .as_ref()
        .map(|v| v.id == video_id)
        .unwrap_or(false);

    if is_current {
        let resp = if state.track_state == VideoState::Playing {
            icons::icon_button(
                ui,
                32.0,
                palette.accent,
                palette.text_primary,
                "Pausar",
                icons::draw_pause,
            )
        } else {
            icons::icon_button(
                ui,
                32.0,
                palette.accent,
                palette.text_primary,
                "Reanudar",
                icons::draw_play,
            )
        };
        if resp.clicked() {
            let _ = cmd_tx.send(PlayerCommand::PlayPause);
        }
    } else if icons::icon_button(
        ui,
        32.0,
        palette.text_secondary,
        palette.text_primary,
        "Reproducir",
        icons::draw_play,
    )
    .clicked()
    {
        let _ = cmd_tx.send(PlayerCommand::PlayVideo {
            video_id: video_id.to_string(),
            playlist_id,
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_history(
    ui: &mut Ui,
    local_history: &[PlayerQueueItem],
    remote_history: &[PlayerQueueItem],
    has_cookie: bool,
    loading: bool,
    state: &PlayerState,
    palette: &ThemePalette,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
    on_refresh: &mut bool,
) {
    // Merge local playback history (newest first) with synced YTM history, deduplicating by video_id
    let mut merged: Vec<PlayerQueueItem> =
        Vec::with_capacity(local_history.len() + remote_history.len());
    let mut seen = std::collections::HashSet::new();
    for item in local_history.iter().chain(remote_history.iter()) {
        if !item.video_id.is_empty() && seen.insert(item.video_id.clone()) {
            merged.push(item.clone());
        }
    }

    ui.horizontal_wrapped(|ui| {
        ui.heading(
            RichText::new("Canciones recientes")
                .color(palette.text_primary)
                .size(22.0)
                .strong(),
        );
        ui.add_space(10.0);
        if has_cookie && stream_chip(ui, "Sincronizar", false, palette).clicked() {
            *on_refresh = true;
        }
        if loading {
            ui.spinner();
        }
    });
    ui.add_space(10.0);

    if merged.is_empty() {
        egui::Frame::new()
            .fill(palette.bg_surface)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(20.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Sin canciones en esta vista")
                        .color(palette.text_primary)
                        .size(16.0)
                        .strong(),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Puedes cambiar de fuente o sincronizar tu cuenta. El historial local solo guarda nuevas escuchas cuando está activo.",
                    )
                    .color(palette.text_secondary)
                    .size(13.0),
                );
            });
        return;
    }

    let filter_id = ui.make_persistent_id("history_quick_filter");
    let mut filter_text: String =
        ui.data_mut(|d| d.get_temp::<String>(filter_id).unwrap_or_default());
    ui.horizontal_wrapped(|ui| {
        egui::Frame::new()
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(egui::Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut filter_text)
                        .frame(false)
                        .hint_text("Filtrar historial por canción o artista...")
                        .desired_width(260.0),
                );
            });
        if !filter_text.is_empty() && ui.small_button("×").clicked() {
            filter_text.clear();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{} canciones", merged.len()))
                    .color(palette.text_secondary)
                    .size(12.0),
            );
        });
    });
    ui.data_mut(|d| d.insert_temp(filter_id, filter_text.clone()));
    ui.add_space(10.0);

    let q_lower = filter_text.trim().to_lowercase();
    let filtered: Vec<PlayerQueueItem> = if q_lower.is_empty() {
        merged
    } else {
        merged
            .into_iter()
            .filter(|t| {
                t.title.to_lowercase().contains(&q_lower)
                    || t.author.to_lowercase().contains(&q_lower)
            })
            .collect()
    };

    render_track_list(ui, &filtered, None, state, palette, images, cmd_tx);
}

#[allow(clippy::too_many_arguments)]
pub fn render_liked_songs(
    ui: &mut Ui,
    local_liked: &[PlayerQueueItem],
    remote_liked: &[PlayerQueueItem],
    has_cookie: bool,
    loading: bool,
    state: &PlayerState,
    palette: &ThemePalette,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
    on_refresh: &mut bool,
    on_open_login: &mut bool,
) {
    let mut merged: Vec<PlayerQueueItem> =
        Vec::with_capacity(local_liked.len() + remote_liked.len());
    let mut seen = std::collections::HashSet::new();
    for item in local_liked.iter().chain(remote_liked.iter()) {
        if !item.video_id.is_empty() && seen.insert(item.video_id.clone()) {
            merged.push(item.clone());
        }
    }

    ui.horizontal(|ui| {
        ui.heading(
            RichText::new("Canciones que te gustan")
                .color(palette.text_primary)
                .size(22.0)
                .strong(),
        );
        ui.add_space(10.0);
        if !merged.is_empty()
            && ui
                .add(
                    egui::Button::new(
                        RichText::new("▶  Reproducir todo")
                            .color(Color32::WHITE)
                            .size(12.5)
                            .strong(),
                    )
                    .fill(palette.accent)
                    .corner_radius(CornerRadius::same(16))
                    .min_size(Vec2::new(0.0, 30.0)),
                )
                .clicked()
        {
            let _ = cmd_tx.send(PlayerCommand::PlayTrackList {
                items: merged.clone(),
                start_index: 0,
                playlist_id: if has_cookie {
                    Some("LM".to_string())
                } else {
                    None
                },
            });
        }
        if has_cookie && stream_chip(ui, "Sincronizar", false, palette).clicked() {
            *on_refresh = true;
        }
        if loading {
            ui.spinner();
        }
    });
    ui.add_space(10.0);

    if merged.is_empty() {
        egui::Frame::new()
            .fill(palette.bg_surface)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(20.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Aún no tienes canciones en Me gusta")
                        .color(palette.text_primary)
                        .size(16.0)
                        .strong(),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(if has_cookie {
                        "Pulsa el botón Me gusta (👍) en cualquier canción o pulsa Sincronizar para cargar tus Me gusta de YouTube Music."
                    } else {
                        "Pulsa el botón Me gusta (👍) en el reproductor para guardar canciones aquí, o inicia sesión para importar tus Me gusta de YouTube Music."
                    })
                    .color(palette.text_secondary)
                    .size(13.0),
                );
                if !has_cookie {
                    ui.add_space(12.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Iniciar sesión con Google")
                                    .color(Color32::WHITE)
                                    .size(13.0)
                                    .strong(),
                            )
                            .fill(palette.accent)
                            .corner_radius(CornerRadius::same(18))
                            .min_size(Vec2::new(0.0, 34.0)),
                        )
                        .clicked()
                    {
                        *on_open_login = true;
                    }
                }
            });
        return;
    }

    let filter_id = ui.make_persistent_id("liked_quick_filter");
    let mut filter_text: String =
        ui.data_mut(|d| d.get_temp::<String>(filter_id).unwrap_or_default());
    ui.horizontal(|ui| {
        egui::Frame::new()
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(egui::Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut filter_text)
                        .frame(false)
                        .hint_text("Filtrar Me gusta por canción o artista...")
                        .desired_width(260.0),
                );
            });
        if !filter_text.is_empty() && ui.small_button("×").clicked() {
            filter_text.clear();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{} canciones", merged.len()))
                    .color(palette.text_secondary)
                    .size(12.0),
            );
        });
    });
    ui.data_mut(|d| d.insert_temp(filter_id, filter_text.clone()));
    ui.add_space(10.0);

    let q_lower = filter_text.trim().to_ascii_lowercase();
    let filtered: Vec<PlayerQueueItem> = if q_lower.is_empty() {
        merged
    } else {
        merged
            .into_iter()
            .filter(|t| {
                t.title.to_ascii_lowercase().contains(&q_lower)
                    || t.author.to_ascii_lowercase().contains(&q_lower)
            })
            .collect()
    };

    render_track_list(
        ui,
        &filtered,
        if has_cookie {
            Some("LM".to_string())
        } else {
            None
        },
        state,
        palette,
        images,
        cmd_tx,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn render_library(
    ui: &mut Ui,
    views: &mut ViewsState,
    has_cookie: bool,
    state: &PlayerState,
    palette: &ThemePalette,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
    nav: &mut NavPage,
    on_refresh: &mut bool,
    on_browse: &mut Option<String>,
    on_open_login: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.heading(
            RichText::new("Biblioteca")
                .color(palette.text_primary)
                .size(22.0)
                .strong(),
        );
        ui.add_space(10.0);
        if has_cookie && stream_chip(ui, "Sincronizar", false, palette).clicked() {
            *on_refresh = true;
        }
        if views.library_loading {
            ui.spinner();
        }
    });
    ui.add_space(10.0);

    if !has_cookie {
        egui::Frame::new()
            .fill(palette.bg_surface)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(20.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Inicia sesión para importar tu cuenta de YouTube Music")
                        .color(palette.text_primary)
                        .size(16.0)
                        .strong(),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Importa tus playlists, álbumes guardados, canciones que te gustan e historial reciente.",
                    )
                    .color(palette.text_secondary)
                    .size(13.0),
                );
                ui.add_space(12.0);
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Iniciar sesión e importar cuenta")
                                .color(Color32::WHITE)
                                .size(13.0)
                                .strong(),
                        )
                        .fill(palette.accent)
                        .corner_radius(CornerRadius::same(18))
                        .min_size(Vec2::new(0.0, 34.0)),
                    )
                    .clicked()
                {
                    *on_open_login = true;
                }
            });
        return;
    }

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let pl_label = format!(
            "Playlists y Álbumes ({})",
            views
                .library_data
                .playlists
                .iter()
                .map(|s| s.items.len())
                .sum::<usize>()
        );
        if stream_chip(
            ui,
            &pl_label,
            views.library_tab == LibraryTab::Playlists,
            palette,
        )
        .clicked()
        {
            views.library_tab = LibraryTab::Playlists;
        }
        let liked_label = format!("Me gusta ({})", views.library_data.liked_songs.len());
        if stream_chip(
            ui,
            &liked_label,
            views.library_tab == LibraryTab::LikedSongs,
            palette,
        )
        .clicked()
        {
            views.library_tab = LibraryTab::LikedSongs;
        }
        let hist_label = format!("Historial ({})", views.library_data.history.len());
        if stream_chip(
            ui,
            &hist_label,
            views.library_tab == LibraryTab::History,
            palette,
        )
        .clicked()
        {
            views.library_tab = LibraryTab::History;
        }
    });
    ui.add_space(12.0);

    match views.library_tab {
        LibraryTab::Playlists => {
            let mut dummy_mood = None;
            super::discover::render_shelves(
                ui,
                "Tus Playlists y Álbumes",
                None,
                false,
                &views.library_data.playlists,
                &[],
                views.library_loading,
                state,
                palette,
                images,
                cmd_tx,
                nav,
                on_refresh,
                on_browse,
                &mut dummy_mood,
            );
        }
        LibraryTab::LikedSongs => {
            render_track_list(
                ui,
                &views.library_data.liked_songs,
                Some("LM".to_string()),
                state,
                palette,
                images,
                cmd_tx,
            );
        }
        LibraryTab::History => {
            render_track_list(
                ui,
                &views.library_data.history,
                None,
                state,
                palette,
                images,
                cmd_tx,
            );
        }
    }
}

fn render_track_list(
    ui: &mut Ui,
    tracks: &[PlayerQueueItem],
    playlist_id: Option<String>,
    state: &PlayerState,
    palette: &ThemePalette,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
) {
    if tracks.is_empty() {
        ui.label(RichText::new("No hay canciones en esta sección.").color(palette.text_secondary));
        return;
    }

    ScrollArea::vertical().show_rows(ui, 58., tracks.len(), |ui, rows| {
        for idx in rows {
            let track = &tracks[idx];
            let is_current = state
                .video_details
                .as_ref()
                .map(|v| v.id == track.video_id)
                .unwrap_or(false);

            egui::Frame::new()
                .fill(if is_current {
                    palette.accent_soft
                } else {
                    Color32::TRANSPARENT
                })
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if is_current {
                                "▶".to_string()
                            } else {
                                format!("{:>2}", idx + 1)
                            })
                            .color(if is_current {
                                palette.accent
                            } else {
                                palette.text_tertiary
                            })
                            .size(12.5),
                        );
                        ui.add_space(6.0);
                        let thumb = track
                            .thumbnails
                            .first()
                            .map(|t| t.url.as_str())
                            .unwrap_or("");
                        if render_thumb_with_play_overlay(
                            ui, images, thumb, 44.0, 7, is_current, state, palette,
                        )
                        .clicked()
                        {
                            if is_current {
                                let _ = cmd_tx.send(PlayerCommand::PlayPause);
                            } else {
                                let _ = cmd_tx.send(PlayerCommand::PlayTrackList {
                                    items: tracks.to_vec(),
                                    start_index: idx,
                                    playlist_id: playlist_id.clone(),
                                });
                            }
                        }
                        ui.add_space(8.0);
                        let width = (ui.available_width() - 170.).max(48.);
                        ui.vertical(|ui| {
                            ui.set_width(width);
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                            ui.label(
                                RichText::new(&track.title)
                                    .color(if is_current {
                                        palette.accent
                                    } else {
                                        palette.text_primary
                                    })
                                    .size(13.5)
                                    .strong(),
                            );
                            ui.label(
                                RichText::new(&track.author)
                                    .color(palette.text_secondary)
                                    .size(12.0),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if is_current {
                                let resp = if state.track_state == VideoState::Playing {
                                    icons::icon_button(
                                        ui,
                                        32.0,
                                        palette.accent,
                                        palette.text_primary,
                                        "Pausar",
                                        icons::draw_pause,
                                    )
                                } else {
                                    icons::icon_button(
                                        ui,
                                        32.0,
                                        palette.accent,
                                        palette.text_primary,
                                        "Reanudar",
                                        icons::draw_play,
                                    )
                                };
                                if resp.clicked() {
                                    let _ = cmd_tx.send(PlayerCommand::PlayPause);
                                }
                            } else if icons::icon_button(
                                ui,
                                32.0,
                                palette.text_secondary,
                                palette.text_primary,
                                "Reproducir",
                                icons::draw_play,
                            )
                            .clicked()
                            {
                                let _ = cmd_tx.send(PlayerCommand::PlayTrackList {
                                    items: tracks.to_vec(),
                                    start_index: idx,
                                    playlist_id: playlist_id.clone(),
                                });
                            }
                            if track.duration_seconds > 0 {
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(format_duration(track.duration_seconds))
                                        .color(palette.text_secondary)
                                        .size(12.0),
                                );
                            }
                        });
                    });
                });
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub fn render_search(
    ui: &mut Ui,
    views: &mut ViewsState,
    state: &PlayerState,
    palette: &ThemePalette,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
    nav: &mut NavPage,
    trigger_search: &mut bool,
    on_browse: &mut Option<String>,
) {
    // Stream-Tube style top filter chips row (search input lives in the top bar)
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for filter in [
            SearchFilter::All,
            SearchFilter::Songs,
            SearchFilter::Videos,
            SearchFilter::Albums,
            SearchFilter::Artists,
            SearchFilter::Playlists,
        ] {
            let selected = views.search_filter == filter;
            if stream_chip(ui, filter.label(), selected, palette).clicked() {
                views.search_filter = filter;
                if !views.search_query.trim().is_empty() {
                    *trigger_search = true;
                }
            }
        }
        if views.search_loading {
            ui.add_space(8.0);
            ui.spinner();
        }
    });

    ui.add_space(14.0);

    if views.search_results.is_empty() && !views.search_loading {
        let msg = if views.search_query.trim().is_empty() {
            "Usa la barra de búsqueda superior para encontrar canciones, álbumes o artistas."
        } else {
            "No se encontraron resultados para esta búsqueda."
        };
        ui.label(RichText::new(msg).color(palette.text_secondary).size(13.5));
        return;
    }

    ScrollArea::vertical().show(ui, |ui| {
        for item in &views.search_results {
            let is_current = item
                .video_id
                .as_deref()
                .map(|id| {
                    state
                        .video_details
                        .as_ref()
                        .map(|v| v.id == id)
                        .unwrap_or(false)
                })
                .unwrap_or(false);

            egui::Frame::new()
                .fill(if is_current {
                    palette.accent_soft
                } else {
                    Color32::TRANSPARENT
                })
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let thumb = item
                            .thumbnails
                            .first()
                            .map(|t| t.url.as_str())
                            .unwrap_or("");
                        if let Some(ref vid) = item.video_id {
                            if render_thumb_with_play_overlay(
                                ui, images, thumb, 56.0, 8, is_current, state, palette,
                            )
                            .clicked()
                            {
                                if is_current {
                                    let _ = cmd_tx.send(PlayerCommand::PlayPause);
                                } else {
                                    let _ = cmd_tx.send(PlayerCommand::PlayVideo {
                                        video_id: vid.clone(),
                                        playlist_id: item.playlist_id.clone(),
                                    });
                                }
                            }
                        } else if let Some(tex) = images.get_or_request(thumb).cloned() {
                            ui.add(
                                Image::new(&tex)
                                    .fit_to_exact_size(Vec2::splat(56.0))
                                    .corner_radius(CornerRadius::same(8)),
                            );
                        } else {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(8),
                                palette.bg_elevated,
                            );
                        }

                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(&item.title)
                                    .color(if is_current {
                                        palette.accent
                                    } else {
                                        palette.text_primary
                                    })
                                    .size(14.5)
                                    .strong(),
                            );
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(&item.subtitle)
                                    .color(palette.text_secondary)
                                    .size(12.5),
                            );
                        });

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(ref vid) = item.video_id {
                                render_play_or_pause_button(
                                    ui,
                                    vid,
                                    item.playlist_id.clone(),
                                    state,
                                    palette,
                                    cmd_tx,
                                );
                                ui.add_space(4.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("+ Cola")
                                                .color(palette.text_primary)
                                                .size(12.0),
                                        )
                                        .fill(palette.bg_pill)
                                        .stroke(Stroke::NONE)
                                        .corner_radius(CornerRadius::same(14))
                                        .min_size(Vec2::new(0.0, 28.0)),
                                    )
                                    .clicked()
                                {
                                    let _ = cmd_tx.send(PlayerCommand::QueueAdd {
                                        video_id: Some(vid.clone()),
                                        playlist_id: None,
                                        index: usize::MAX,
                                    });
                                }
                            } else if let Some(ref bid) = item.browse_id {
                                if stream_chip(ui, "Ver colección", false, palette).clicked() {
                                    *on_browse = Some(bid.clone());
                                    *nav = NavPage::Browse(bid.clone());
                                }
                            }
                        });
                    });
                });
            ui.add_space(4.0);
        }
    });
}

pub fn render_browse(
    ui: &mut Ui,
    views: &ViewsState,
    state: &PlayerState,
    palette: &ThemePalette,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
) {
    if views.browse_loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Cargando colección...").color(palette.text_secondary));
        });
        return;
    }

    let Some(ref detail) = views.browse_detail else {
        ui.label(RichText::new("Selecciona un álbum o playlist.").color(palette.text_secondary));
        return;
    };

    ui.horizontal(|ui| {
        let thumb = detail
            .thumbnails
            .last()
            .map(|t| t.url.as_str())
            .unwrap_or("");
        if let Some(tex) = images.get_or_request(thumb).cloned() {
            ui.add(
                Image::new(&tex)
                    .fit_to_exact_size(Vec2::splat(124.0))
                    .corner_radius(CornerRadius::same(12)),
            );
        }
        ui.add_space(16.0);
        ui.vertical(|ui| {
            ui.heading(
                RichText::new(&detail.title)
                    .color(palette.text_primary)
                    .size(24.0)
                    .strong(),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(&detail.subtitle)
                    .color(palette.text_secondary)
                    .size(13.0),
            );
            ui.add_space(10.0);
            if !detail.tracks.is_empty()
                && ui
                    .add(
                        egui::Button::new(
                            RichText::new("▶  Reproducir todo")
                                .color(Color32::WHITE)
                                .size(13.0)
                                .strong(),
                        )
                        .fill(palette.accent)
                        .corner_radius(CornerRadius::same(18))
                        .min_size(Vec2::new(0.0, 34.0)),
                    )
                    .clicked()
            {
                let _ = cmd_tx.send(PlayerCommand::PlayTrackList {
                    items: detail.tracks.clone(),
                    start_index: 0,
                    playlist_id: detail.playlist_id.clone(),
                });
            }
        });
    });

    ui.add_space(16.0);
    render_track_list(
        ui,
        &detail.tracks,
        detail.playlist_id.clone(),
        state,
        palette,
        images,
        cmd_tx,
    );
}

pub fn render_queue(
    ui: &mut Ui,
    state: &PlayerState,
    palette: &ThemePalette,
    images: &mut ImageCache,
    cmd_tx: &mpsc::UnboundedSender<PlayerCommand>,
) {
    ui.heading(
        RichText::new("Cola de reproducción")
            .color(palette.text_primary)
            .size(22.0)
            .strong(),
    );
    ui.add_space(10.0);

    // Active "Reproduciendo ahora" card
    if let Some(ref video) = state.video_details {
        egui::Frame::new()
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let thumb = video.best_thumbnail_url().unwrap_or("");
                    if let Some(tex) = images.get_or_request(thumb).cloned() {
                        ui.add(
                            Image::new(&tex)
                                .fit_to_exact_size(Vec2::splat(72.0))
                                .corner_radius(CornerRadius::same(8)),
                        );
                    } else {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(8), palette.bg_elevated);
                    }
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        let (badge_text, badge_color) = match state.track_state {
                            VideoState::Playing => ("REPRODUCIENDO AHORA", palette.accent),
                            VideoState::Buffering => {
                                ("CARGANDO...", Color32::from_rgb(230, 170, 50))
                            }
                            _ => ("EN PAUSA", palette.text_secondary),
                        };
                        ui.label(
                            RichText::new(badge_text)
                                .color(badge_color)
                                .size(11.0)
                                .strong(),
                        );
                        ui.label(
                            RichText::new(&video.title)
                                .color(palette.text_primary)
                                .size(16.0)
                                .strong(),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{}  •  {} / {}",
                                video.author,
                                format_duration(state.video_progress as u64),
                                format_duration(video.duration_seconds)
                            ))
                            .color(palette.text_secondary)
                            .size(12.5),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let resp = if state.track_state == VideoState::Playing {
                            icons::icon_button(
                                ui,
                                40.0,
                                palette.text_primary,
                                palette.text_primary,
                                "Pausar",
                                icons::draw_pause,
                            )
                        } else {
                            icons::icon_button(
                                ui,
                                40.0,
                                palette.text_primary,
                                palette.text_primary,
                                "Reanudar",
                                icons::draw_play,
                            )
                        };
                        if resp.clicked() {
                            let _ = cmd_tx.send(PlayerCommand::PlayPause);
                        }
                    });
                });
            });
        ui.add_space(12.0);
    }

    let Some(ref queue) = state.queue else {
        ui.label(RichText::new("La cola está vacía.").color(palette.text_secondary));
        return;
    };

    if queue.items.is_empty() {
        ui.label(RichText::new("La cola está vacía.").color(palette.text_secondary));
        return;
    }

    let len = queue.items.len();
    let filter_id = ui.make_persistent_id("queue_quick_filter");
    let mut filter_text: String =
        ui.data_mut(|d| d.get_temp::<String>(filter_id).unwrap_or_default());
    ui.horizontal(|ui| {
        egui::Frame::new()
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(egui::Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut filter_text)
                        .frame(false)
                        .hint_text("Filtrar cola por título o artista...")
                        .desired_width(240.0),
                );
            });
        if !filter_text.is_empty() && ui.small_button("×").clicked() {
            filter_text.clear();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if stream_chip(ui, "Exportar M3U", false, palette).clicked() {
                let path = ytmd_core::AppConfig::data_dir().join("queue_export.m3u");
                let _ = cmd_tx.send(PlayerCommand::ExportPlaylistM3u {
                    title: "Cola Stream Music".to_string(),
                    tracks: queue.items.clone(),
                    path,
                });
            }
        });
    });
    ui.data_mut(|d| d.insert_temp(filter_id, filter_text.clone()));
    ui.add_space(8.0);
    let q_lower = filter_text.trim().to_ascii_lowercase();

    let indices = (!q_lower.is_empty()).then(|| {
        queue
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.title.to_ascii_lowercase().contains(&q_lower)
                    || item.author.to_ascii_lowercase().contains(&q_lower)
            })
            .map(|(idx, _)| idx)
            .collect::<Vec<_>>()
    });
    let count = indices.as_ref().map_or(len, Vec::len);
    ScrollArea::vertical()
        .id_salt(("queue", q_lower))
        .show_rows(ui, 56.0, count, |ui, rows| {
            for row in rows {
                let idx = indices.as_ref().map_or(row, |ids| ids[row]);
                let item = &queue.items[idx];
                let is_current = idx == queue.selected_item_index;
                egui::Frame::new()
                    .fill(if is_current {
                        palette.accent_soft
                    } else {
                        Color32::TRANSPARENT
                    })
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let thumb = item
                                .thumbnails
                                .first()
                                .map(|t| t.url.as_str())
                                .unwrap_or("");
                            if render_thumb_with_play_overlay(
                                ui, images, thumb, 42.0, 7, is_current, state, palette,
                            )
                            .clicked()
                            {
                                if is_current {
                                    let _ = cmd_tx.send(PlayerCommand::PlayPause);
                                } else {
                                    let _ = cmd_tx.send(PlayerCommand::PlayQueueIndex(idx));
                                }
                            }
                            ui.add_space(8.0);
                            let width = (ui.available_width() - 170.).max(48.);
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                ui.label(
                                    RichText::new(&item.title)
                                        .color(if is_current {
                                            palette.accent
                                        } else {
                                            palette.text_primary
                                        })
                                        .size(13.5)
                                        .strong(),
                                );
                                ui.label(
                                    RichText::new(&item.author)
                                        .color(palette.text_secondary)
                                        .size(12.0),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("×")
                                                    .color(palette.text_secondary)
                                                    .size(14.0),
                                            )
                                            .fill(Color32::TRANSPARENT),
                                        )
                                        .on_hover_text("Quitar de la cola")
                                        .clicked()
                                    {
                                        let _ = cmd_tx.send(PlayerCommand::QueueRemove(idx));
                                    }
                                    if idx + 1 < len
                                        && ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("↓")
                                                        .color(palette.text_secondary)
                                                        .size(12.5),
                                                )
                                                .fill(Color32::TRANSPARENT),
                                            )
                                            .clicked()
                                    {
                                        let _ = cmd_tx.send(PlayerCommand::QueueMove {
                                            from_index: idx,
                                            to_index: idx + 1,
                                        });
                                    }
                                    if idx > 0
                                        && ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("↑")
                                                        .color(palette.text_secondary)
                                                        .size(12.5),
                                                )
                                                .fill(Color32::TRANSPARENT),
                                            )
                                            .clicked()
                                    {
                                        let _ = cmd_tx.send(PlayerCommand::QueueMove {
                                            from_index: idx,
                                            to_index: idx - 1,
                                        });
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("⬇")
                                                    .color(palette.text_secondary)
                                                    .size(11.5),
                                            )
                                            .fill(Color32::TRANSPARENT),
                                        )
                                        .on_hover_text("Descargar offline")
                                        .clicked()
                                    {
                                        let _ = cmd_tx.send(PlayerCommand::DownloadTrack {
                                            video_id: item.video_id.clone(),
                                            title: item.title.clone(),
                                            author: item.author.clone(),
                                            album: item.album.clone(),
                                            duration_seconds: item.duration_seconds,
                                            thumbnail_url: item
                                                .thumbnails
                                                .first()
                                                .map(|t| t.url.clone()),
                                        });
                                    }
                                    if item.duration_seconds > 0 {
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(format_duration(item.duration_seconds))
                                                .color(palette.text_secondary)
                                                .size(12.0),
                                        );
                                    }
                                },
                            );
                        });
                    });
            }
        });
}
