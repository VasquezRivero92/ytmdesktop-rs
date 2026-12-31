use crate::ui::icons;
use crate::ui::theme::ThemePalette;
use egui::{
    pos2, Align, Color32, CornerRadius, Layout, Painter, Rect, RichText, ScrollArea, Sense, Stroke,
    Ui, Vec2,
};
use ytmd_core::{LibraryData, UiStrings};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavPage {
    Home,
    Explore,
    Search,
    History,
    LikedSongs,
    Library,
    Downloads,
    NowPlaying,
    Queue,
    Lyrics,
    Equalizer,
    Browse(String),
    Settings,
}

pub enum SidebarAction {
    None,
    OpenAccountSettings,
    OpenBrowse(String),
    QuickMood(String),
}

fn draw_nav_row(
    ui: &mut Ui,
    label: &str,
    active: bool,
    collapsed: bool,
    palette: &ThemePalette,
    draw_icon: fn(&Painter, Rect, Color32),
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
    let hover = super::theme::hover(ui, &resp);
    let tint = super::theme::mix_color(palette.bg_sidebar, palette.accent, 0.15);
    if active || hover > 0. {
        let base = if active { tint } else { palette.bg_sidebar };
        let target = if active {
            super::theme::mix_color(tint, palette.accent, 0.08)
        } else {
            palette.bg_hover
        };
        ui.painter()
            .rect_filled(rect, 13., super::theme::mix_color(base, target, hover));
    }
    let center = if collapsed {
        rect.center()
    } else {
        rect.left_center() + Vec2::new(21., 0.)
    };
    let fg = if active {
        ui.painter().rect_filled(
            Rect::from_center_size(center, Vec2::splat(29.)),
            10.,
            palette.accent,
        );
        super::theme::ink(palette.accent)
    } else {
        super::theme::mix_color(palette.text_secondary, palette.text_primary, hover)
    };
    draw_icon(
        ui.painter(),
        Rect::from_center_size(center, Vec2::splat(22.)),
        fg,
    );

    if !collapsed {
        ui.painter().text(
            rect.min + Vec2::new(46.0, 19.0),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.5),
            if active || resp.hovered() {
                palette.text_primary
            } else {
                palette.text_secondary
            },
        );
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

fn draw_section_divider(ui: &mut Ui, palette: &ThemePalette) {
    ui.add_space(8.0);
    let r = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [
            pos2(r.left() + 6.0, r.top()),
            pos2(r.right() - 6.0, r.top()),
        ],
        Stroke::new(1.0_f32, palette.border_subtle),
    );
    ui.add_space(10.0);
}

#[allow(clippy::too_many_arguments)]
pub fn render_sidebar(
    ui: &mut Ui,
    current: &mut NavPage,
    account_name: Option<&str>,
    has_cookie: bool,
    library_data: &LibraryData,
    _app_logo: Option<&egui::TextureHandle>,
    collapsed: bool,
    palette: &ThemePalette,
    strings: &UiStrings,
) -> SidebarAction {
    let mut action = SidebarAction::None;
    let width = if collapsed { 56.0 } else { 208.0 };

    egui::Frame::new()
        .fill(palette.bg_sidebar)
        .inner_margin(egui::Margin {
            left: if collapsed { 6 } else { 10 },
            right: if collapsed { 6 } else { 10 },
            top: 4,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(width);
            ui.set_min_height(ui.available_height());

            // Bottom pinned settings item height reserve
            let bottom_reserve = if has_cookie && !collapsed { 72.0 } else { 44.0 };
            let scroll_h = (ui.available_height() - bottom_reserve).max(120.0);

            ScrollArea::vertical()
                .id_salt("sidebar_nav_scroll")
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Section 1: Primary (mirrors Stream-Tube's Home / Shorts / Subscriptions)
                    type SidebarItem<'a> = (&'a str, NavPage, fn(&Painter, Rect, Color32));
                    let primary_items: [SidebarItem<'_>; 3] = [
                        (strings.nav_home, NavPage::Home, icons::draw_home),
                        (strings.nav_explore, NavPage::Explore, icons::draw_explore),
                        (
                            strings.nav_now_playing,
                            NavPage::NowPlaying,
                            icons::draw_disc,
                        ),
                    ];
                    for (label, page, draw_icon) in primary_items {
                        let active = *current == page;
                        if draw_nav_row(ui, label, active, collapsed, palette, draw_icon) {
                            *current = page;
                        }
                        ui.add_space(2.0);
                    }

                    draw_section_divider(ui, palette);

                    // Section 2: "Tú  ›" (mirrors Stream-Tube's "You >" section)
                    if !collapsed {
                        let (hdr_rect, hdr_resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 28.0),
                            Sense::click(),
                        );
                        if hdr_resp.hovered() {
                            ui.painter().rect_filled(
                                hdr_rect,
                                CornerRadius::same(8),
                                palette.bg_hover,
                            );
                        }
                        ui.painter().text(
                            hdr_rect.min + Vec2::new(12.0, 14.0),
                            egui::Align2::LEFT_CENTER,
                            if super::theme::display(ui.ctx()).english {
                                "YOUR MUSIC"
                            } else {
                                "TU MÚSICA"
                            },
                            egui::FontId::proportional(11.5),
                            palette.text_secondary,
                        );
                        if hdr_resp.clicked() {
                            *current = NavPage::Library;
                        }
                        ui.add_space(2.0);
                    }

                    if draw_nav_row(
                        ui,
                        strings.library_history,
                        *current == NavPage::History,
                        collapsed,
                        palette,
                        icons::draw_history,
                    ) {
                        *current = NavPage::History;
                    }
                    ui.add_space(2.0);

                    if draw_nav_row(
                        ui,
                        strings.nav_library,
                        *current == NavPage::Library,
                        collapsed,
                        palette,
                        icons::draw_library,
                    ) {
                        *current = NavPage::Library;
                    }
                    ui.add_space(2.0);

                    if draw_nav_row(
                        ui,
                        strings.library_liked,
                        *current == NavPage::LikedSongs,
                        collapsed,
                        palette,
                        icons::draw_thumbs_up,
                    ) {
                        *current = NavPage::LikedSongs;
                    }
                    ui.add_space(2.0);

                    let you_items: [SidebarItem<'_>; 4] = [
                        (strings.nav_queue, NavPage::Queue, icons::draw_queue),
                        (strings.nav_lyrics, NavPage::Lyrics, icons::draw_lyrics),
                        (
                            strings.nav_downloads,
                            NavPage::Downloads,
                            icons::draw_download,
                        ),
                        (
                            strings.nav_equalizer,
                            NavPage::Equalizer,
                            icons::draw_sliders,
                        ),
                    ];
                    for (label, page, draw_icon) in you_items {
                        let active = *current == page;
                        if draw_nav_row(ui, label, active, collapsed, palette, draw_icon) {
                            *current = page;
                        }
                        ui.add_space(2.0);
                    }

                    // Section 3: Playlists or Quick Music Moods (mirrors Stream-Tube's Explore section)
                    if !collapsed {
                        draw_section_divider(ui, palette);

                        let has_playlists = library_data
                            .playlists
                            .first()
                            .is_some_and(|s| !s.items.is_empty());

                        if has_playlists {
                            ui.label(
                                RichText::new("Playlists")
                                    .color(palette.text_primary)
                                    .size(13.0)
                                    .strong(),
                            );
                            ui.add_space(4.0);
                            if let Some(first_section) = library_data.playlists.first() {
                                for item in first_section.items.iter().take(6) {
                                    if let Some(ref bid) = item.browse_id {
                                        let active =
                                            matches!(current, NavPage::Browse(b) if b == bid);
                                        let mut title = item.title.clone();
                                        if title.chars().count() > 22 {
                                            title = format!(
                                                "{}…",
                                                title.chars().take(21).collect::<String>()
                                            );
                                        }
                                        if draw_nav_row(
                                            ui,
                                            &title,
                                            active,
                                            false,
                                            palette,
                                            icons::draw_queue,
                                        ) {
                                            *current = NavPage::Browse(bid.clone());
                                            action = SidebarAction::OpenBrowse(bid.clone());
                                        }
                                        ui.add_space(1.0);
                                    }
                                }
                            }
                        } else {
                            ui.horizontal(|ui| {
                                ui.add_space(12.0);
                                ui.label(
                                    RichText::new("Explorar música")
                                        .color(palette.text_primary)
                                        .size(13.0)
                                        .strong(),
                                );
                            });
                            ui.add_space(4.0);
                            for (mood, icon_fn) in [
                                (
                                    "Relajación",
                                    icons::draw_waves as fn(&Painter, Rect, Color32),
                                ),
                                ("Entrenamiento", icons::draw_disc),
                                ("Concentración", icons::draw_sliders),
                                ("Podcasts", icons::draw_explore),
                            ] {
                                if draw_nav_row(ui, mood, false, false, palette, icon_fn) {
                                    action = SidebarAction::QuickMood(mood.to_string());
                                }
                                ui.add_space(1.0);
                            }
                        }
                    }
                });

            // Bottom pinned: Settings & Account indicator
            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                let active = *current == NavPage::Settings;
                if draw_nav_row(
                    ui,
                    strings.nav_settings,
                    active,
                    collapsed,
                    palette,
                    icons::draw_settings,
                ) {
                    *current = NavPage::Settings;
                }

                if has_cookie && !collapsed {
                    ui.add_space(4.0);
                    let label = account_name
                        .map(|n| format!("● {n}"))
                        .unwrap_or_else(|| "● Cuenta conectada".to_string());
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(label)
                                    .color(Color32::from_rgb(43, 166, 64))
                                    .size(11.5),
                            )
                            .fill(Color32::TRANSPARENT),
                        )
                        .clicked()
                    {
                        *current = NavPage::Settings;
                        action = SidebarAction::OpenAccountSettings;
                    }
                }
            });
        });

    action
}
